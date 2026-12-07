//! A Commons shared over HTTP: the Taskmaster Commons service, or any daemon acting as
//! a hub (`GET` and `POST /api/commons/entries` on either).
//!
//! Pulling needs no account. Sharing does: the token is one made on the service's account
//! page (or one the hub daemon issued when this machine paired with it). Sharing is off
//! unless `share` is set, because an entry is code from this project. Reports of how
//! Commons entries did are on unless `report` is turned off; they say which entry was
//! used and whether the page passed, nothing else.

use std::time::Duration;

use anyhow::Context;
use serde::Deserialize;
use serde_json::json;
use tm_core::DictionaryEntry;
use tm_dictionary::{CommonsRemote, LocalStore, matches_hash};

pub struct HttpCommons {
    base: String,
    token: String,
    share: bool,
    report: bool,
    agent: ureq::Agent,
}

#[derive(Deserialize)]
struct Listing {
    entries: Vec<DictionaryEntry>,
    /// Entries the Commons no longer serves. A hub daemon does not send this.
    #[serde(default)]
    withdrawn: Vec<Withdrawn>,
}

#[derive(Deserialize)]
struct Withdrawn {
    key: String,
    hash: String,
}

impl HttpCommons {
    pub fn new(base: &str, token: &str) -> Self {
        let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(15)).build();
        HttpCommons { base: base.trim_end_matches('/').to_string(), token: token.to_string(), share: true, report: true, agent }
    }

    /// Whether promoted entries are offered to the Commons.
    pub fn sharing(mut self, share: bool) -> Self {
        self.share = share;
        self
    }

    /// Whether to say how Commons entries did in this machine's runs.
    pub fn reporting(mut self, report: bool) -> Self {
        self.report = report;
        self
    }

    fn url(&self, path: &str) -> String {
        format!("{}/api/commons/{path}", self.base)
    }

    fn post(&self, path: &str) -> ureq::Request {
        self.agent.post(&self.url(path)).set("authorization", &format!("Bearer {}", self.token))
    }
}

impl CommonsRemote for HttpCommons {
    fn pull(&self, commons: &LocalStore) -> anyhow::Result<usize> {
        let listing: Listing = self
            .agent
            .get(&self.url("entries"))
            .set("authorization", &format!("Bearer {}", self.token))
            .call()
            .with_context(|| format!("cannot reach the Commons at {}", self.base))?
            .into_json()
            .context("the Commons sent something that is not a list of entries")?;
        for gone in &listing.withdrawn {
            if tm_core::valid_key(&gone.key) && commons.withdraw(&gone.key, &gone.hash)? {
                eprintln!("taskmaster: the Commons withdrew `{}`, so it was deleted here", gone.key);
            }
        }
        let mut arrived = 0;
        for entry in listing.entries {
            if !matches_hash(&entry) {
                anyhow::bail!("the Commons at {} sent `{}` with content that does not match its hash", self.base, entry.key);
            }
            // Same content already here: keep it, with the pass and fail counts made here.
            if commons.get(&entry.key)?.is_some_and(|have| have.hash == entry.hash) {
                continue;
            }
            commons.put(&entry)?;
            arrived += 1;
        }
        Ok(arrived)
    }

    fn push(&self, entry: &DictionaryEntry) -> anyhow::Result<()> {
        if !self.share {
            return Ok(());
        }
        self.post("entries")
            .send_json(entry)
            .with_context(|| format!("cannot send `{}` to the Commons at {}", entry.key, self.base))?;
        Ok(())
    }

    fn report(&self, entry: &DictionaryEntry, passed: bool) -> anyhow::Result<()> {
        if !self.report || self.token.is_empty() {
            return Ok(());
        }
        match self.post("usage").send_json(json!({ "key": entry.key, "hash": entry.hash, "passed": passed })) {
            Ok(_) => Ok(()),
            // An entry this Commons does not serve, such as one from a hub daemon.
            Err(ureq::Error::Status(404, _)) => Ok(()),
            Err(err) => Err(err).with_context(|| format!("cannot report `{}` to the Commons at {}", entry.key, self.base)),
        }
    }
}

#[derive(Debug, Clone, serde::Serialize, Deserialize)]
pub struct OpenErrorographyLesson {
    pub model: String,
    pub signature: String,
    #[serde(default)]
    pub sample: String,
    pub fix: String,
    #[serde(default)]
    pub upvotes: u64,
    #[serde(default)]
    pub updated_at: String,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct ErrorographySyncReport {
    pub pulled: usize,
    pub pushed: usize,
    pub shared_enabled: bool,
    pub remote: Option<String>,
}

/// Opt-in Open Errorography network sync against `base` (`/api/commons/errorography`).
/// Pulling is read-only; pushing only runs when `share_enabled == true` and `token` is non-empty,
/// and only pushes locally promoted (`count >= PROMOTE_AT`) redacted lessons.
pub fn sync_open_errorography(
    base: &str,
    token: &str,
    share_enabled: bool,
    book: &mut tm_core::Book,
) -> anyhow::Result<ErrorographySyncReport> {
    let base = base.trim().trim_end_matches('/');
    if base.is_empty() || crate::settings::is_placeholder(base) {
        return Ok(ErrorographySyncReport {
            pulled: 0,
            pushed: 0,
            shared_enabled: share_enabled,
            remote: None,
        });
    }
    let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(12)).build();
    let url = format!("{base}/api/commons/errorography");
    let mut pulled = 0usize;
    let mut req = agent.get(&url);
    if !token.trim().is_empty() {
        req = req.set("authorization", &format!("Bearer {}", token.trim()));
    }
    if let Ok(resp) = req.call()
        && let Ok(val) = resp.into_json::<serde_json::Value>()
        && let Some(arr) = val["lessons"].as_array()
    {
        for item in arr {
            if let Ok(lesson) = serde_json::from_value::<OpenErrorographyLesson>(item.clone())
                && !lesson.fix.trim().is_empty()
                && book.fix_for(&lesson.model, &lesson.signature).is_none()
            {
                book.record(&lesson.model, &lesson.sample);
                book.learn_fix(&lesson.model, &lesson.signature, &lesson.fix);
                pulled += 1;
            }
        }
    }

    let mut pushed = 0usize;
    if share_enabled && !token.trim().is_empty() {
        for (model, mistakes) in &book.models {
            for m in mistakes {
                if m.count < tm_core::PROMOTE_AT {
                    continue;
                }
                let Some(fix) = m.fix.as_deref().map(str::trim).filter(|f| !f.is_empty()) else {
                    continue;
                };
                let sample = crate::policy::redact_text(&m.sample, &[]);
                let fix_clean = crate::policy::redact_text(fix, &[]);
                let res = agent
                    .post(&url)
                    .set("authorization", &format!("Bearer {}", token.trim()))
                    .send_json(json!({
                        "model": model,
                        "signature": m.signature,
                        "sample": sample,
                        "fix": fix_clean,
                    }));
                if res.is_ok() {
                    pushed += 1;
                }
            }
        }
    }

    Ok(ErrorographySyncReport {
        pulled,
        pushed,
        shared_enabled: share_enabled,
        remote: Some(base.to_string()),
    })
}
