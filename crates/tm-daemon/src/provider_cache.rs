//! The provider list, kept for a while.
//!
//! Listing a harness's models starts its CLI, and asking all five takes seconds. Every page
//! that offers a model, and every new run that checks the models it was given, used to pay
//! that. A report younger than [`FRESH`] is used as is. An older one, up to [`KEEP`], is
//! used at once and refreshed behind the answer. An install, update or sign-in forgets the
//! provider's report, and `fresh` asks again whatever the age.
//!
//! A previously chosen model is not accepted from a list older than [`FRESH`]. That list can
//! still name a model the CLI has dropped. [`ProviderCache::report_for_chosen`] asks again.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tm_harness::{HARNESSES, LOCAL_PROVIDERS, ProviderReport, provider_report};

/// A report this young is used without asking again.
pub const FRESH: Duration = Duration::from_secs(60);
/// A failed listing (such as a slow or unauthenticated CLI) stays cached briefly so UI
/// navigations never repeatedly block on a failing subprocess, while still recovering fast.
pub const FAIL_FRESH: Duration = Duration::from_secs(20);
/// A report this old is not used at all.
pub const KEEP: Duration = Duration::from_secs(30 * 60);

/// How long the whole list waits for one slow CLI. The slow one keeps being asked behind the
/// answer, so the next list has it.
pub const LIST_WAIT: Duration = Duration::from_secs(8);

/// Provider-list id for a harness. Grok's adapter calls itself `grok-build` and Antigravity
/// `antigravity`; the model list is asked under `grok` and `agy`.
pub fn provider_id_for(harness: &str) -> &str {
    match harness {
        "grok-build" => "grok",
        "antigravity" => "agy",
        other => other,
    }
}

/// Same provider, including the adapter id and the list id.
pub fn same_provider(a: &str, b: &str) -> bool {
    !a.is_empty() && !b.is_empty() && provider_id_for(a) == provider_id_for(b)
}

struct Slot {
    at: Instant,
    report: ProviderReport,
    refreshing: bool,
    failed: bool,
}

struct InflightGuard {
    inflight: Arc<Mutex<HashMap<String, Arc<tokio::sync::Notify>>>>,
    id: String,
    notify: Arc<tokio::sync::Notify>,
}

impl Drop for InflightGuard {
    fn drop(&mut self) {
        self.inflight.lock().unwrap().remove(&self.id);
        self.notify.notify_waiters();
    }
}

#[derive(Clone, Default)]
pub struct ProviderCache {
    slots: Arc<Mutex<HashMap<String, Slot>>>,
    inflight: Arc<Mutex<HashMap<String, Arc<tokio::sync::Notify>>>>,
}

impl ProviderCache {
    /// One harness's report, from the cache when it can be.
    pub async fn report(&self, id: &str) -> ProviderReport {
        let cached = {
            let mut slots = self.slots.lock().unwrap();
            match slots.get_mut(id) {
                Some(slot) if slot.at.elapsed() < if slot.failed { FAIL_FRESH } else { FRESH } => return slot.report.clone(),
                Some(slot) if slot.at.elapsed() < KEEP => {
                    let start = !slot.refreshing;
                    slot.refreshing = true;
                    Some((slot.report.clone(), start))
                }
                _ => None,
            }
        };
        match cached {
            Some((report, start)) => {
                if start {
                    let me = self.clone();
                    let id = id.to_string();
                    tokio::spawn(async move {
                        let _ = me.fetch_coalesced(&id).await;
                    });
                }
                report
            }
            None => self.fetch_coalesced(id).await,
        }
    }

    /// Fetch a cold/stale harness probe while coalescing concurrent callers for the same id.
    async fn fetch_coalesced(&self, id: &str) -> ProviderReport {
        loop {
            let guard_or_waiter = {
                if let Some(slot) = self.slots.lock().unwrap().get(id)
                    && slot.at.elapsed() < if slot.failed { FAIL_FRESH } else { FRESH }
                {
                    return slot.report.clone();
                }
                let mut map = self.inflight.lock().unwrap();
                if let Some(existing) = map.get(id) {
                    // Register before dropping the lock. The leader may finish before the next poll.
                    Err(existing.clone().notified_owned())
                } else {
                    let notify = Arc::new(tokio::sync::Notify::new());
                    map.insert(id.to_string(), notify.clone());
                    Ok(InflightGuard {
                        inflight: self.inflight.clone(),
                        id: id.to_string(),
                        notify,
                    })
                }
            };
            match guard_or_waiter {
                Ok(_guard) => return self.fetch(id).await,
                Err(waiter) => {
                    waiter.await;
                    if let Some(slot) = self.slots.lock().unwrap().get(id)
                        && slot.at.elapsed() < KEEP
                    {
                        return slot.report.clone();
                    }
                }
            }
        }
    }

    /// True when this harness has a non-empty list younger than [`FRESH`].
    /// A failed or empty listing is not fresh: it must not be used to accept a chosen model.
    pub fn is_fresh(&self, id: &str) -> bool {
        let slots = self.slots.lock().unwrap();
        matches!(
            slots.get(id),
            Some(slot) if !slot.failed && !slot.report.models.is_empty() && slot.at.elapsed() < FRESH
        )
    }

    /// The list to check a previously chosen model against.
    /// A slot younger than [`FRESH`] is used as is. Anything older is asked again.
    pub async fn report_for_chosen(&self, id: &str) -> ProviderReport {
        if self.is_fresh(id) {
            self.report(id).await
        } else {
            self.fetch(id).await
        }
    }

    /// Return a cached report immediately without ever blocking on a live CLI/server probe.
    /// If the slot is stale or absent, triggers a coalesced background refresh and returns
    /// the cached report (if still within [`KEEP`]) or `None`.
    pub fn cached_or_refresh(&self, id: &str) -> Option<ProviderReport> {
        let (out, should_refresh) = {
            let mut slots = self.slots.lock().unwrap();
            match slots.get_mut(id) {
                Some(slot) if slot.at.elapsed() < if slot.failed { FAIL_FRESH } else { FRESH } => {
                    (Some(slot.report.clone()), false)
                }
                Some(slot) if slot.at.elapsed() < KEEP => {
                    let start = !slot.refreshing;
                    slot.refreshing = true;
                    (Some(slot.report.clone()), start)
                }
                _ => (None, true),
            }
        };
        if should_refresh {
            let me = self.clone();
            let id = id.to_string();
            tokio::spawn(async move {
                let _ = me.fetch_coalesced(&id).await;
            });
        }
        out
    }

    /// Ask the harness now, and keep the answer (using a short freshness window if listing failed).
    pub async fn fetch(&self, id: &str) -> ProviderReport {
        let report = provider_report(id).await;
        let failed = report.installed && report.models.is_empty() && report.error.is_some();
        let mut slots = self.slots.lock().unwrap();
        slots.insert(id.to_string(), Slot { at: Instant::now(), report: report.clone(), refreshing: false, failed });
        report
    }

    /// Every harness's (and local server's) report, asked at the same time.
    pub async fn reports(&self, fresh: bool) -> Vec<ProviderReport> {
        let asks = HARNESSES
            .iter()
            .chain(LOCAL_PROVIDERS.iter())
            .map(|id| async move { if fresh { self.fetch(id).await } else { self.report_within(id, LIST_WAIT).await } });
        futures_util::future::join_all(asks).await
    }

    /// [`Self::report`], but a CLI that hangs answers with that instead of holding up the others.
    async fn report_within(&self, id: &str, wait: Duration) -> ProviderReport {
        let (me, name) = (self.clone(), id.to_string());
        let asked = tokio::spawn(async move { me.report(&name).await });
        match tokio::time::timeout(wait, asked).await {
            Ok(Ok(report)) => report,
            _ => tm_harness::slow_report(id),
        }
    }

    /// Forget one harness's report: it was installed, updated or signed in to.
    pub fn forget(&self, id: &str) {
        self.slots.lock().unwrap().remove(id);
    }

    #[cfg(test)]
    fn put(&self, report: ProviderReport, age: Duration) {
        let at = Instant::now().checked_sub(age).unwrap_or_else(Instant::now);
        self.slots.lock().unwrap().insert(report.id.clone(), Slot { at, report, refreshing: false, failed: false });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake(id: &str, model: &str) -> ProviderReport {
        ProviderReport {
            id: id.into(),
            name: id.into(),
            installed: true,
            install: String::new(),
            login: String::new(),
            models: vec![serde_json::from_value(serde_json::json!({ "id": model, "name": model })).unwrap()],
            error: None,
        }
    }

    #[tokio::test]
    async fn concurrent_lookups_settle_when_the_leader_exits() {
        let cache = ProviderCache::default();
        let notify = Arc::new(tokio::sync::Notify::new());
        let id = "test-provider";
        cache.inflight.lock().unwrap().insert(id.into(), notify.clone());
        let guard = InflightGuard { inflight: cache.inflight.clone(), id: id.into(), notify };
        let waiting = cache.report(id);
        tokio::pin!(waiting);
        tokio::select! {
            biased;
            _ = &mut waiting => panic!("a second probe bypassed its leader"),
            _ = std::future::ready(()) => {}
        }
        cache.put(fake(id, "ready"), Duration::ZERO);
        drop(guard);
        let report = tokio::time::timeout(Duration::from_secs(1), waiting).await.unwrap();
        assert_eq!(report.models[0].id, "ready");
    }

    #[tokio::test]
    async fn a_hanging_cli_does_not_hold_up_the_list() {
        let cache = ProviderCache::default();
        cache.inflight.lock().unwrap().insert("opencode".into(), Arc::new(tokio::sync::Notify::new()));
        let started = Instant::now();
        let report = cache.report_within("opencode", Duration::from_millis(30)).await;
        assert!(started.elapsed() < Duration::from_secs(2));
        assert!(report.models.is_empty());
        assert_eq!(report.name, "OpenCode");
        assert!(report.error.unwrap().contains("slow"));
    }

    #[tokio::test]
    async fn a_young_report_is_used_and_a_forgotten_one_is_asked_again() {
        let cache = ProviderCache::default();
        cache.put(fake("nope-harness", "m1"), Duration::from_secs(1));
        assert_eq!(cache.report("nope-harness").await.models.len(), 1, "a report under a minute old is used as is");
        cache.put(fake("nope-harness", "m2"), FRESH + Duration::from_secs(1));
        let stale = cache.report("nope-harness").await;
        assert_eq!(stale.models.len(), 1, "an older one is still answered at once, and refreshed behind it");
        cache.forget("nope-harness");
        let asked = cache.report("nope-harness").await;
        assert!(asked.error.is_some(), "a forgotten report is asked for again: {asked:?}");
    }

    #[tokio::test]
    async fn a_chosen_model_is_not_taken_from_a_stale_list() {
        let cache = ProviderCache::default();
        cache.put(fake("nope-harness", "old-model"), FRESH + Duration::from_secs(5));
        assert!(!cache.is_fresh("nope-harness"), "a list older than a minute is not fresh");
        let asked = cache.report_for_chosen("nope-harness").await;
        assert!(
            asked.models.is_empty(),
            "a stale list must not be used to accept a previously chosen model: {asked:?}"
        );
        assert!(asked.error.is_some());

        cache.put(fake("nope-harness", "still-here"), Duration::from_secs(1));
        assert!(cache.is_fresh("nope-harness"));
        let young = cache.report_for_chosen("nope-harness").await;
        assert_eq!(young.models.len(), 1);
        assert_eq!(young.models[0].id, "still-here");
    }

    #[test]
    fn adapter_ids_share_a_provider_list() {
        assert_eq!(provider_id_for("grok-build"), "grok");
        assert_eq!(provider_id_for("antigravity"), "agy");
        assert!(same_provider("grok-build", "grok"));
        assert!(!same_provider("grok", "agy"));
    }

    #[tokio::test]
    async fn concurrent_cold_reports_join_inflight_slot() {
        let cache = ProviderCache::default();
        let notify = Arc::new(tokio::sync::Notify::new());
        cache.inflight.lock().unwrap().insert("nope-harness".into(), notify.clone());
        let waiter = {
            let cache = cache.clone();
            tokio::spawn(async move { cache.report("nope-harness").await })
        };
        tokio::task::yield_now().await;
        cache.put(fake("nope-harness", "warm-m1"), Duration::from_secs(0));
        cache.inflight.lock().unwrap().remove("nope-harness");
        notify.notify_waiters();
        let report = waiter.await.unwrap();
        assert_eq!(report.models.len(), 1);
        assert_eq!(report.models[0].id, "warm-m1");
    }

    #[tokio::test]
    async fn cached_or_refresh_never_blocks_on_cold_or_stale_provider() {
        let cache = ProviderCache::default();
        // Hold an inflight lock simulating a slow probe.
        cache.inflight.lock().unwrap().insert("slow-prov".into(), Arc::new(tokio::sync::Notify::new()));
        let started = Instant::now();
        assert!(cache.cached_or_refresh("slow-prov").is_none());
        assert!(started.elapsed() < Duration::from_millis(50));

        // Stale entry returns immediately without blocking.
        cache.put(fake("slow-prov", "cached-m1"), FRESH + Duration::from_secs(10));
        let started = Instant::now();
        let got = cache.cached_or_refresh("slow-prov").unwrap();
        assert!(started.elapsed() < Duration::from_millis(50));
        assert_eq!(got.models[0].id, "cached-m1");
    }
}
