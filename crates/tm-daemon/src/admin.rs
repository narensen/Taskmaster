//! One-command admin elevation and one-use secret execution with explicit consent.
//!
//! An agent never sees a password or secret value. Every elevated command or secret use
//! waits for a person's explicit yes (no timeout), runs the exact command shown, caps and
//! redacts all output, and appends a mode-0600 audit line to `<state_dir>/admin.log`.

use std::collections::{BTreeMap, VecDeque};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Deserializer, Serialize};
use tokio::sync::{broadcast, oneshot, watch};
use tokio::task::JoinHandle;

use crate::computer_access::{TerminalRisk, classify_terminal_command};
use crate::secret::random_hex;
use crate::time::rfc3339_now;

const MAX_COMMAND_BYTES: usize = 8 * 1024;
const OUTPUT_HEAD_CAP: usize = 4 * 1024;
const OUTPUT_TAIL_CAP: usize = 60 * 1024;
const MAX_PASSWORD_TRIES: u8 = 3;
const DEFAULT_KEEP_DURATION: Duration = Duration::from_secs(10 * 60);
const DEFAULT_HANDLE_TTL: Duration = Duration::from_secs(24 * 60 * 60);
const CANCEL_GRACE: Duration = Duration::from_millis(1500);
const SUDO_PROBE_TIMEOUT: Duration = Duration::from_secs(5);
const SUDO_PROMPT_MARKER: &str = "__TM_ADMIN_PW_PROMPT__:";

/// A password or secret value held in memory and zeroed on drop.
///
/// Intentionally does not implement `Clone`, `Serialize`, or `Display`.
pub struct Secret {
    value: String,
}

impl Secret {
    pub fn new(value: impl Into<String>) -> Self {
        Self { value: value.into() }
    }

    pub fn expose(&self) -> &str {
        &self.value
    }

    pub fn len(&self) -> usize {
        self.value.len()
    }

    pub fn is_empty(&self) -> bool {
        self.value.is_empty()
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("•••")
    }
}

impl Drop for Secret {
    fn drop(&mut self) {
        zero_string(&mut self.value);
    }
}

fn zero_string(s: &mut String) {
    // SAFETY: writing 0x00 to initialized UTF-8 bytes keeps the buffer valid UTF-8.
    let bytes = unsafe { s.as_bytes_mut() };
    for b in bytes {
        unsafe { std::ptr::write_volatile(b, 0) };
    }
    std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
    s.clear();
}

impl<'de> Deserialize<'de> for Secret {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer).map(Secret::new)
    }
}

/// Errors from [`Admin`]. Never contains a password or secret value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdminError {
    Unavailable(&'static str),
    Refused(String),
    Denied,
    Cancelled,
    WrongPassword,
    NotFound,
    InvalidHandle,
    Invalid(String),
    Io(String),
}

impl fmt::Display for AdminError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AdminError::Unavailable(msg) => f.write_str(msg),
            AdminError::Refused(msg) => f.write_str(msg),
            AdminError::Denied => f.write_str("The person said no."),
            AdminError::Cancelled => f.write_str("Stopped."),
            AdminError::WrongPassword => f.write_str("Wrong password three times."),
            AdminError::NotFound => f.write_str("No pending request with that id."),
            AdminError::InvalidHandle => f.write_str("That secret handle is missing, used, or expired."),
            AdminError::Invalid(msg) => f.write_str(msg),
            AdminError::Io(msg) => f.write_str(msg),
        }
    }
}

impl std::error::Error for AdminError {}

#[derive(Debug, Clone)]
pub struct Request {
    pub owner: String,
    pub command: String,
    pub cwd: PathBuf,
    pub reason: String,
    pub asked_by: String,
}

#[derive(Debug, Deserialize)]
pub struct Answer {
    pub yes: bool,
    #[serde(default)]
    pub password: Option<Secret>,
    #[serde(default)]
    pub keep_minutes: u8,
    /// Also this command later on. Only for one outside the sandbox; whoever asked keeps it in mind.
    #[serde(default)]
    pub always: bool,
}

#[derive(Debug, Clone)]
pub struct SecretRequest {
    pub owner: String,
    pub name: String,
    pub label: String,
    pub reason: String,
    pub url: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct SecretAnswer {
    pub yes: bool,
    #[serde(default)]
    pub value: Option<Secret>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PendingKind {
    Admin,
    Secret,
    SecretUse,
    /// As the person themselves, outside the sandbox, with their sign-ins.
    Outside,
}

/// What a screen shows while waiting for the person's decision. Never holds a password.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PendingView {
    pub id: String,
    pub kind: PendingKind,
    pub owner: String,
    pub command: String,
    pub cwd: PathBuf,
    pub reason: String,
    pub asked_by: String,
    pub needs_password: bool,
    pub tries_left: u8,
    pub warning: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub secret_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub secret_label: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub secret_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub env_name: Option<String>,
    pub at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum AdminEvent {
    Waiting { view: Box<PendingView> },
    /// The person answered. What they allowed runs now, and a wrong password asks again under the same id.
    Taken { id: String, owner: String },
    Resolved { id: String, owner: String, outcome: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RunOutput {
    pub exit_code: i32,
    pub output: String,
}

enum PendingSlot {
    Admin {
        view: PendingView,
        tx: oneshot::Sender<Answer>,
    },
    Secret {
        view: PendingView,
        tx: oneshot::Sender<SecretAnswer>,
    },
}

impl PendingSlot {
    fn view(&self) -> &PendingView {
        match self {
            PendingSlot::Admin { view, .. } | PendingSlot::Secret { view, .. } => view,
        }
    }
}

struct KeptPassword {
    secret: Arc<Secret>,
    timer: JoinHandle<()>,
}

impl Drop for KeptPassword {
    fn drop(&mut self) {
        self.timer.abort();
    }
}

struct StoredSecret {
    owner: String,
    name: String,
    secret: Arc<Secret>,
    timer: JoinHandle<()>,
}

impl Drop for StoredSecret {
    fn drop(&mut self) {
        self.timer.abort();
    }
}

#[derive(Default)]
struct State {
    pending: BTreeMap<String, PendingSlot>,
    kept: BTreeMap<String, KeptPassword>,
    handles: BTreeMap<String, StoredSecret>,
    /// Active running commands by `(owner, run_key)` -> cancel sender.
    running: BTreeMap<(String, String), watch::Sender<bool>>,
}

/// Process-wide admin command and one-use secret gate.
pub struct Admin {
    state_dir: PathBuf,
    sudo_path: PathBuf,
    keep_duration: Duration,
    handle_ttl: Duration,
    state: Mutex<State>,
    audit_lock: Mutex<()>,
    events: broadcast::Sender<AdminEvent>,
}

impl fmt::Debug for Admin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let state = self.state.lock().unwrap();
        f.debug_struct("Admin")
            .field("state_dir", &self.state_dir)
            .field("pending", &state.pending.len())
            .field("kept_owners", &state.kept.len())
            .field("handles", &state.handles.len())
            .field("running", &state.running.len())
            .finish()
    }
}

impl Admin {
    pub fn new(state_dir: PathBuf) -> Arc<Self> {
        Self::with_durations(state_dir, PathBuf::from("sudo"), DEFAULT_KEEP_DURATION, DEFAULT_HANDLE_TTL)
    }

    pub fn with_sudo(state_dir: PathBuf, sudo_path: PathBuf) -> Arc<Self> {
        Self::with_durations(state_dir, sudo_path, DEFAULT_KEEP_DURATION, DEFAULT_HANDLE_TTL)
    }

    pub fn with_durations(
        state_dir: PathBuf,
        sudo_path: PathBuf,
        keep_duration: Duration,
        handle_ttl: Duration,
    ) -> Arc<Self> {
        let (events, _) = broadcast::channel(256);
        Arc::new(Self {
            state_dir,
            sudo_path,
            keep_duration,
            handle_ttl,
            state: Mutex::new(State::default()),
            audit_lock: Mutex::new(()),
            events,
        })
    }

    pub fn subscribe(&self) -> broadcast::Receiver<AdminEvent> {
        self.events.subscribe()
    }

    pub fn pending(&self) -> Vec<PendingView> {
        self.state.lock().unwrap().pending.values().map(PendingSlot::view).cloned().collect()
    }

    pub fn pending_for(&self, owner: &str) -> Vec<PendingView> {
        self.state
            .lock()
            .unwrap()
            .pending
            .values()
            .map(PendingSlot::view)
            .filter(|v| v.owner == owner)
            .cloned()
            .collect()
    }

    pub fn has_kept_password(&self, owner: &str) -> bool {
        self.state.lock().unwrap().kept.contains_key(owner)
    }

    /// Ask the person to approve one administrator command.
    ///
    /// Validates the command before asking and checks non-interactively whether a password
    /// is needed. Waiting has no time limit; call [`Pending::run`] or [`Pending::wait`].
    pub async fn ask(self: &Arc<Self>, req: Request) -> Result<Pending, AdminError> {
        ensure_unix()?;
        if req.owner.trim().is_empty() {
            return Err(AdminError::Invalid("Owner is required.".into()));
        }
        validate_command(&req.command)?;
        let warning = command_warning(&req.command);

        let has_kept = self.has_kept_password(&req.owner);
        let passwordless = if has_kept { false } else { self.probe_passwordless().await };
        let needs_password = !has_kept && !passwordless;

        let id = new_id("adm")?;
        let view = PendingView {
            id: id.clone(),
            kind: PendingKind::Admin,
            owner: req.owner.clone(),
            command: req.command.clone(),
            cwd: req.cwd.clone(),
            reason: req.reason.clone(),
            asked_by: req.asked_by.clone(),
            needs_password,
            tries_left: MAX_PASSWORD_TRIES,
            warning,
            secret_name: None,
            secret_label: None,
            secret_url: None,
            env_name: None,
            at: rfc3339_now(),
        };

        let rx = self.register_admin_slot(view.clone());
        Ok(Pending {
            admin: Arc::clone(self),
            view,
            rx: Some(rx),
            passwordless,
            finished: false,
        })
    }

    /// Answer a pending admin command or secret-use confirmation.
    pub fn answer(&self, id: &str, answer: Answer) -> Result<(), AdminError> {
        if answer.keep_minutes != 0 && answer.keep_minutes != 10 {
            return Err(AdminError::Invalid("keep_minutes must be 0 or 10.".into()));
        }
        let slot = {
            let mut state = self.state.lock().unwrap();
            match state.pending.get(id) {
                Some(PendingSlot::Admin { .. }) => state.pending.remove(id),
                Some(PendingSlot::Secret { .. }) => {
                    return Err(AdminError::Invalid("Use answer_secret for secret requests.".into()));
                }
                None => return Err(AdminError::NotFound),
            }
        };
        if let Some(PendingSlot::Admin { tx, view }) = slot {
            let _ = self.events.send(AdminEvent::Taken { id: view.id, owner: view.owner });
            tx.send(answer).map_err(|_| AdminError::NotFound)
        } else {
            Err(AdminError::NotFound)
        }
    }

    /// Ask the person for one secret value, returning a pending waiter that resolves to a one-use handle.
    pub fn ask_secret(self: &Arc<Self>, req: SecretRequest) -> Result<PendingSecret, AdminError> {
        ensure_unix()?;
        if req.owner.trim().is_empty() {
            return Err(AdminError::Invalid("Owner is required.".into()));
        }
        if req.name.trim().is_empty() || req.label.trim().is_empty() {
            return Err(AdminError::Invalid("Secret name and label are required.".into()));
        }
        if let Some(url) = req.url.as_deref() {
            validate_https_url(url)?;
        }

        let id = new_id("sec")?;
        let view = PendingView {
            id: id.clone(),
            kind: PendingKind::Secret,
            owner: req.owner.clone(),
            command: String::new(),
            cwd: PathBuf::new(),
            reason: req.reason.clone(),
            asked_by: String::new(),
            needs_password: false,
            tries_left: 1,
            warning: None,
            secret_name: Some(req.name.clone()),
            secret_label: Some(req.label.clone()),
            secret_url: req.url.clone(),
            env_name: None,
            at: rfc3339_now(),
        };

        let (tx, rx) = oneshot::channel();
        self.state.lock().unwrap().pending.insert(id, PendingSlot::Secret { view: view.clone(), tx });
        let _ = self.events.send(AdminEvent::Waiting { view: Box::new(view.clone()) });

        Ok(PendingSecret {
            admin: Arc::clone(self),
            view,
            name: req.name,
            rx: Some(rx),
            finished: false,
        })
    }

    /// Answer a pending [`Admin::ask_secret`] request.
    pub fn answer_secret(&self, id: &str, answer: SecretAnswer) -> Result<(), AdminError> {
        let slot = {
            let mut state = self.state.lock().unwrap();
            match state.pending.get(id) {
                Some(PendingSlot::Secret { .. }) => state.pending.remove(id),
                Some(PendingSlot::Admin { .. }) => {
                    return Err(AdminError::Invalid("Use answer for command requests.".into()));
                }
                None => return Err(AdminError::NotFound),
            }
        };
        if let Some(PendingSlot::Secret { tx, .. }) = slot {
            tx.send(answer).map_err(|_| AdminError::NotFound)
        } else {
            Err(AdminError::NotFound)
        }
    }

    /// Prepare to run one normal-user command with a one-use secret in a single environment variable.
    ///
    /// Consumes the handle immediately so it can never be used twice, then asks for a yes showing
    /// the exact command and the name of the secret.
    pub fn use_secret(
        self: &Arc<Self>,
        owner: impl Into<String>,
        handle: &str,
        command: impl Into<String>,
        cwd: PathBuf,
        env_name: impl Into<String>,
    ) -> Result<PendingUse, AdminError> {
        ensure_unix()?;
        let owner = owner.into();
        let command = command.into();
        let env_name = env_name.into();
        if owner.trim().is_empty() {
            return Err(AdminError::Invalid("Owner is required.".into()));
        }
        validate_command(&command)?;
        validate_env_name(&env_name)?;

        // Check ownership before removing so another owner cannot burn someone else's handle.
        let stored = {
            let mut state = self.state.lock().unwrap();
            match state.handles.get(handle) {
                Some(entry) if entry.owner == owner => state.handles.remove(handle),
                _ => None,
            }
        }
        .ok_or(AdminError::InvalidHandle)?;

        let warning = command_warning(&command);
        let id = new_id("use")?;
        let view = PendingView {
            id,
            kind: PendingKind::SecretUse,
            owner,
            command,
            cwd,
            reason: format!("Run command with secret {}", stored.name),
            asked_by: String::new(),
            needs_password: false,
            tries_left: 1,
            warning,
            secret_name: Some(stored.name.clone()),
            secret_label: None,
            secret_url: None,
            env_name: Some(env_name.clone()),
            at: rfc3339_now(),
        };

        let rx = self.register_admin_slot(view.clone());
        Ok(PendingUse {
            admin: Arc::clone(self),
            view,
            secret: Some((env_name, Arc::clone(&stored.secret))),
            rx: Some(rx),
            finished: false,
        })
    }

    /// Prepare to run one command as the person themselves, outside the sandbox of the agent that wants it.
    /// With `known` they said yes to it before, so it is only written down and run.
    pub fn ask_outside(self: &Arc<Self>, req: Request, known: bool) -> Result<PendingUse, AdminError> {
        ensure_unix()?;
        if req.owner.trim().is_empty() {
            return Err(AdminError::Invalid("Owner is required.".into()));
        }
        validate_command(&req.command)?;
        let view = PendingView {
            id: new_id("out")?,
            kind: PendingKind::Outside,
            owner: req.owner,
            warning: command_warning(&req.command),
            command: req.command,
            cwd: req.cwd,
            reason: req.reason,
            asked_by: req.asked_by,
            needs_password: false,
            tries_left: 1,
            secret_name: None,
            secret_label: None,
            secret_url: None,
            env_name: None,
            at: rfc3339_now(),
        };
        let rx = if known {
            let (tx, rx) = oneshot::channel();
            let _ = tx.send(Answer { yes: true, password: None, keep_minutes: 0, always: false });
            rx
        } else {
            self.register_admin_slot(view.clone())
        };
        Ok(PendingUse { admin: Arc::clone(self), view, secret: None, rx: Some(rx), finished: false })
    }

    /// Forget any kept admin password for `owner` immediately.
    pub fn forget(&self, owner: &str) {
        let removed = self.state.lock().unwrap().kept.remove(owner);
        drop(removed);
    }

    /// Stop everything for `owner`: cancel waiting prompts, kill running commands,
    /// forget kept passwords, and drop all unused secret handles.
    pub fn cancel(&self, owner: &str) {
        let mut removed_views = Vec::new();
        let mut running_txs = Vec::new();
        let dropped_kept;
        let mut dropped_handles = Vec::new();
        {
            let mut state = self.state.lock().unwrap();
            dropped_kept = state.kept.remove(owner);

            let handle_keys: Vec<String> = state
                .handles
                .iter()
                .filter(|(_, v)| v.owner == owner)
                .map(|(k, _)| k.clone())
                .collect();
            for key in handle_keys {
                if let Some(h) = state.handles.remove(&key) {
                    dropped_handles.push(h);
                }
            }

            let pending_ids: Vec<String> = state
                .pending
                .iter()
                .filter(|(_, slot)| slot.view().owner == owner)
                .map(|(id, _)| id.clone())
                .collect();
            for id in pending_ids {
                if let Some(slot) = state.pending.remove(&id) {
                    removed_views.push(slot.view().clone());
                }
            }

            let run_keys: Vec<(String, String)> = state
                .running
                .keys()
                .filter(|(o, _)| o == owner)
                .cloned()
                .collect();
            for key in run_keys {
                if let Some(tx) = state.running.remove(&key) {
                    running_txs.push(tx);
                }
            }
        }
        drop(dropped_kept);
        drop(dropped_handles);
        for tx in running_txs {
            let _ = tx.send(true);
        }
        for view in removed_views {
            let _ = self.events.send(AdminEvent::Resolved {
                id: view.id,
                owner: view.owner,
                outcome: "cancelled".into(),
            });
        }
    }

    fn register_admin_slot(&self, view: PendingView) -> oneshot::Receiver<Answer> {
        let (tx, rx) = oneshot::channel();
        self.state.lock().unwrap().pending.insert(view.id.clone(), PendingSlot::Admin { view: view.clone(), tx });
        let _ = self.events.send(AdminEvent::Waiting { view: Box::new(view) });
        rx
    }

    fn get_kept(&self, owner: &str) -> Option<Arc<Secret>> {
        self.state.lock().unwrap().kept.get(owner).map(|k| Arc::clone(&k.secret))
    }

    fn store_kept(self: &Arc<Self>, owner: &str, secret: Arc<Secret>) {
        let admin_weak = Arc::downgrade(self);
        let owner_owned = owner.to_string();
        let ttl = self.keep_duration;
        let expected_ptr = Arc::as_ptr(&secret) as usize;
        let timer = tokio::spawn(async move {
            tokio::time::sleep(ttl).await;
            if let Some(admin) = admin_weak.upgrade() {
                let mut state = admin.state.lock().unwrap();
                if state
                    .kept
                    .get(&owner_owned)
                    .is_some_and(|k| Arc::as_ptr(&k.secret) as usize == expected_ptr)
                {
                    state.kept.remove(&owner_owned);
                }
            }
        });
        let old = self.state.lock().unwrap().kept.insert(owner.to_string(), KeptPassword { secret, timer });
        drop(old);
    }

    fn store_handle(self: &Arc<Self>, owner: String, name: String, secret: Arc<Secret>) -> Result<String, AdminError> {
        let handle = format!("secret:{}", random_hex(12).map_err(|e| AdminError::Io(e.to_string()))?);
        let admin_weak = Arc::downgrade(self);
        let handle_key = handle.clone();
        let ttl = self.handle_ttl;
        let timer = tokio::spawn(async move {
            tokio::time::sleep(ttl).await;
            if let Some(admin) = admin_weak.upgrade() {
                admin.state.lock().unwrap().handles.remove(&handle_key);
            }
        });
        self.state.lock().unwrap().handles.insert(
            handle.clone(),
            StoredSecret { owner, name, secret, timer },
        );
        Ok(handle)
    }

    fn register_running(&self, owner: &str, run_key: &str) -> watch::Receiver<bool> {
        let (tx, rx) = watch::channel(false);
        self.state.lock().unwrap().running.insert((owner.to_string(), run_key.to_string()), tx);
        rx
    }

    fn unregister_running(&self, owner: &str, run_key: &str) {
        self.state.lock().unwrap().running.remove(&(owner.to_string(), run_key.to_string()));
    }

    fn remove_pending_on_drop(&self, id: &str, owner: &str) {
        let removed = self.state.lock().unwrap().pending.remove(id).is_some();
        if removed {
            let _ = self.events.send(AdminEvent::Resolved {
                id: id.to_string(),
                owner: owner.to_string(),
                outcome: "cancelled".into(),
            });
        }
    }

    fn emit_resolved(&self, id: &str, owner: &str, outcome: &str) {
        let _ = self.events.send(AdminEvent::Resolved {
            id: id.to_string(),
            owner: owner.to_string(),
            outcome: outcome.to_string(),
        });
    }

    fn append_audit(&self, kind: &str, owner: &str, command: &str, decision: &str, exit_code: Option<i32>) {
        let _guard = self.audit_lock.lock().unwrap();
        let safe_cmd = crate::redact::redact(command);
        let line = serde_json::json!({
            "at": rfc3339_now(),
            "kind": kind,
            "owner": owner,
            "command": safe_cmd.as_ref(),
            "decision": decision,
            "exit_code": exit_code,
        });
        let _ = append_private_line(&self.state_dir.join("admin.log"), &line.to_string());
    }

    /// Non-interactive check whether `sudo` can run without a password and without using a cached ticket.
    async fn probe_passwordless(&self) -> bool {
        #[cfg(unix)]
        {
            use std::process::Stdio;
            let mut cmd = tokio::process::Command::new(&self.sudo_path);
            cmd.args(["-k", "-n", "--", "true"])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .kill_on_drop(true);
            let Ok(mut child) = cmd.spawn() else {
                return false;
            };
            match tokio::time::timeout(SUDO_PROBE_TIMEOUT, child.wait()).await {
                Ok(Ok(status)) => status.success(),
                _ => {
                    let _ = child.start_kill();
                    let _ = child.wait().await;
                    false
                }
            }
        }
        #[cfg(not(unix))]
        {
            false
        }
    }
}

/// A waiting admin command request returned by [`Admin::ask`].
pub struct Pending {
    admin: Arc<Admin>,
    view: PendingView,
    rx: Option<oneshot::Receiver<Answer>>,
    passwordless: bool,
    finished: bool,
}

impl Pending {
    pub fn id(&self) -> &str {
        &self.view.id
    }

    pub fn view(&self) -> &PendingView {
        &self.view
    }

    pub async fn wait(self) -> Result<RunOutput, AdminError> {
        self.run(|_| {}).await
    }

    pub async fn run<F>(mut self, mut on_chunk: F) -> Result<RunOutput, AdminError>
    where
        F: FnMut(&str) + Send,
    {
        let mut rx = self.rx.take().ok_or(AdminError::NotFound)?;
        let mut tries_left = self.view.tries_left;
        let mut passwordless = self.passwordless;

        loop {
            let answer = match rx.await {
                Ok(ans) => ans,
                Err(_) => {
                    self.finished = true;
                    self.admin.append_audit("admin", &self.view.owner, &self.view.command, "cancelled", None);
                    return Err(AdminError::Cancelled);
                }
            };

            if !answer.yes {
                self.finished = true;
                self.admin.append_audit("admin", &self.view.owner, &self.view.command, "no", None);
                self.admin.emit_resolved(&self.view.id, &self.view.owner, "denied");
                return Err(AdminError::Denied);
            }

            let provided_pw = answer.password.map(Arc::new);
            let kept_pw = if provided_pw.is_none() {
                self.admin.get_kept(&self.view.owner)
            } else {
                None
            };
            let active_pw = provided_pw.clone().or(kept_pw);

            if !passwordless && active_pw.is_none() {
                tries_left = tries_left.saturating_sub(1);
                self.admin.forget(&self.view.owner);
                if tries_left == 0 {
                    self.finished = true;
                    self.admin.append_audit("admin", &self.view.owner, &self.view.command, "wrong_password", None);
                    self.admin.emit_resolved(&self.view.id, &self.view.owner, "wrong_password");
                    return Err(AdminError::WrongPassword);
                }
                self.view.needs_password = true;
                self.view.tries_left = tries_left;
                self.view.at = rfc3339_now();
                rx = self.admin.register_admin_slot(self.view.clone());
                continue;
            }

            let run_key = format!("{}-{}", self.view.id, tries_left);
            let cancel_rx = self.admin.register_running(&self.view.owner, &run_key);
            let exec_res = run_sudo_command(
                &self.admin.sudo_path,
                &self.view.command,
                &self.view.cwd,
                active_pw.as_deref(),
                cancel_rx,
                &mut on_chunk,
            )
            .await;
            self.admin.unregister_running(&self.view.owner, &run_key);

            match exec_res {
                Ok(SudoOutcome::Completed(out)) => {
                    if answer.keep_minutes == 10
                        && let Some(pw) = provided_pw
                    {
                        self.admin.store_kept(&self.view.owner, pw);
                    }
                    self.finished = true;
                    self.admin.append_audit(
                        "admin",
                        &self.view.owner,
                        &self.view.command,
                        "yes",
                        Some(out.exit_code),
                    );
                    self.admin.emit_resolved(&self.view.id, &self.view.owner, "completed");
                    return Ok(out);
                }
                Ok(SudoOutcome::WrongPassword) => {
                    self.admin.forget(&self.view.owner);
                    passwordless = false;
                    tries_left = tries_left.saturating_sub(1);
                    if tries_left == 0 {
                        self.finished = true;
                        self.admin.append_audit("admin", &self.view.owner, &self.view.command, "wrong_password", None);
                        self.admin.emit_resolved(&self.view.id, &self.view.owner, "wrong_password");
                        return Err(AdminError::WrongPassword);
                    }
                    self.view.needs_password = true;
                    self.view.tries_left = tries_left;
                    self.view.at = rfc3339_now();
                    rx = self.admin.register_admin_slot(self.view.clone());
                }
                Err(AdminError::Cancelled) => {
                    self.finished = true;
                    self.admin.append_audit("admin", &self.view.owner, &self.view.command, "cancelled", None);
                    self.admin.emit_resolved(&self.view.id, &self.view.owner, "cancelled");
                    return Err(AdminError::Cancelled);
                }
                Err(err) => {
                    self.finished = true;
                    self.admin.append_audit("admin", &self.view.owner, &self.view.command, "error", None);
                    self.admin.emit_resolved(&self.view.id, &self.view.owner, "error");
                    return Err(err);
                }
            }
        }
    }
}

impl Drop for Pending {
    fn drop(&mut self) {
        if !self.finished {
            self.admin.remove_pending_on_drop(&self.view.id, &self.view.owner);
        }
    }
}

/// A waiting secret request returned by [`Admin::ask_secret`].
pub struct PendingSecret {
    admin: Arc<Admin>,
    view: PendingView,
    name: String,
    rx: Option<oneshot::Receiver<SecretAnswer>>,
    finished: bool,
}

impl PendingSecret {
    pub fn id(&self) -> &str {
        &self.view.id
    }

    pub fn view(&self) -> &PendingView {
        &self.view
    }

    pub async fn wait(mut self) -> Result<String, AdminError> {
        let rx = self.rx.take().ok_or(AdminError::NotFound)?;
        let answer = match rx.await {
            Ok(ans) => ans,
            Err(_) => {
                self.finished = true;
                self.admin.append_audit("secret_ask", &self.view.owner, &self.name, "cancelled", None);
                return Err(AdminError::Cancelled);
            }
        };
        self.finished = true;
        if !answer.yes {
            self.admin.append_audit("secret_ask", &self.view.owner, &self.name, "no", None);
            self.admin.emit_resolved(&self.view.id, &self.view.owner, "denied");
            return Err(AdminError::Denied);
        }
        let Some(secret) = answer.value.filter(|s| !s.is_empty()) else {
            self.admin.append_audit("secret_ask", &self.view.owner, &self.name, "no", None);
            self.admin.emit_resolved(&self.view.id, &self.view.owner, "denied");
            return Err(AdminError::Invalid("Secret value is empty.".into()));
        };
        let handle = self.admin.store_handle(self.view.owner.clone(), self.name.clone(), Arc::new(secret))?;
        self.admin.append_audit("secret_ask", &self.view.owner, &self.name, "yes", None);
        self.admin.emit_resolved(&self.view.id, &self.view.owner, "granted");
        Ok(handle)
    }
}

impl Drop for PendingSecret {
    fn drop(&mut self) {
        if !self.finished {
            self.admin.remove_pending_on_drop(&self.view.id, &self.view.owner);
        }
    }
}

/// A waiting confirmation to run one command as the person, with a one-use secret in one environment variable or without.
pub struct PendingUse {
    admin: Arc<Admin>,
    view: PendingView,
    secret: Option<(String, Arc<Secret>)>,
    rx: Option<oneshot::Receiver<Answer>>,
    finished: bool,
}

impl PendingUse {
    pub fn id(&self) -> &str {
        &self.view.id
    }

    pub fn view(&self) -> &PendingView {
        &self.view
    }

    pub async fn wait(self) -> Result<RunOutput, AdminError> {
        self.run(|_| {}, |_| {}).await
    }

    /// `on_yes` hears the yes before the command begins.
    pub async fn run<F>(mut self, mut on_chunk: F, on_yes: impl FnOnce(&Answer) + Send) -> Result<RunOutput, AdminError>
    where
        F: FnMut(&str) + Send,
    {
        let what = if self.view.kind == PendingKind::Outside { "outside" } else { "secret_use" };
        let rx = self.rx.take().ok_or(AdminError::NotFound)?;
        let secret = self.secret.take();

        let answer = match rx.await {
            Ok(ans) => ans,
            Err(_) => {
                self.finished = true;
                self.admin.append_audit(what, &self.view.owner, &self.view.command, "cancelled", None);
                return Err(AdminError::Cancelled);
            }
        };

        if !answer.yes {
            self.finished = true;
            self.admin.append_audit(what, &self.view.owner, &self.view.command, "no", None);
            self.admin.emit_resolved(&self.view.id, &self.view.owner, "denied");
            return Err(AdminError::Denied);
        }

        on_yes(&answer);

        let cancel_rx = self.admin.register_running(&self.view.owner, &self.view.id);
        let res = run_as_person(
            &self.view.command,
            &self.view.cwd,
            secret.as_ref().map(|(name, value)| (name.as_str(), &**value)),
            cancel_rx,
            &mut on_chunk,
        )
        .await;
        self.admin.unregister_running(&self.view.owner, &self.view.id);
        drop(secret);
        self.finished = true;

        match res {
            Ok(out) => {
                self.admin.append_audit(
                    what,
                    &self.view.owner,
                    &self.view.command,
                    "yes",
                    Some(out.exit_code),
                );
                self.admin.emit_resolved(&self.view.id, &self.view.owner, "completed");
                Ok(out)
            }
            Err(AdminError::Cancelled) => {
                self.admin.append_audit(what, &self.view.owner, &self.view.command, "cancelled", None);
                self.admin.emit_resolved(&self.view.id, &self.view.owner, "cancelled");
                Err(AdminError::Cancelled)
            }
            Err(err) => {
                self.admin.append_audit(what, &self.view.owner, &self.view.command, "error", None);
                self.admin.emit_resolved(&self.view.id, &self.view.owner, "error");
                Err(err)
            }
        }
    }
}

impl Drop for PendingUse {
    fn drop(&mut self) {
        if !self.finished {
            self.admin.remove_pending_on_drop(&self.view.id, &self.view.owner);
        }
    }
}

fn ensure_unix() -> Result<(), AdminError> {
    #[cfg(unix)]
    {
        Ok(())
    }
    #[cfg(not(unix))]
    {
        Err(AdminError::Unavailable("not available here"))
    }
}

fn new_id(prefix: &str) -> Result<String, AdminError> {
    Ok(format!("{prefix}-{}", random_hex(8).map_err(|e| AdminError::Io(e.to_string()))?))
}

/// Validate a command before showing it to the person.
pub fn validate_command(command: &str) -> Result<(), AdminError> {
    if command.trim().is_empty() {
        return Err(AdminError::Refused("Command is empty.".into()));
    }
    if command.len() > MAX_COMMAND_BYTES {
        return Err(AdminError::Refused("Command is over 8 KB.".into()));
    }
    for ch in command.chars() {
        if is_forbidden_char(ch) {
            return Err(AdminError::Refused(
                "Command contains hidden or control characters.".into(),
            ));
        }
    }
    if let TerminalRisk::Blocked(why) = classify_terminal_command(command) {
        return Err(AdminError::Refused(format!("Command is blocked: {why}.")));
    }
    Ok(())
}

fn is_forbidden_char(ch: char) -> bool {
    let cp = ch as u32;
    // Allow plain newline and tab; forbid all other C0/DEL/C1 controls (including \r and ESC).
    if ch != '\n' && ch != '\t' && (cp < 0x20 || cp == 0x7F || (0x80..=0x9F).contains(&cp)) {
        return true;
    }
    // Bidi controls, zero-width/invisible formatting characters, line/paragraph separators, and Unicode tags.
    matches!(
        cp,
        0x00AD
            | 0x034F
            | 0x061C
            | 0x115F..=0x1160
            | 0x17B4..=0x17B5
            | 0x180E
            | 0x200B..=0x200F
            | 0x2028..=0x202E
            | 0x2060..=0x2064
            | 0x2066..=0x206F
            | 0xFE00..=0xFE0F
            | 0xFEFF
            | 0xFFA0
            | 0xFFF9..=0xFFFB
            | 0xE0000..=0xE007F
            | 0xE0100..=0xE01EF
    )
}

/// Plain-language warning for dangerous commands shown alongside the approval prompt.
pub fn command_warning(command: &str) -> Option<String> {
    let low = command.to_ascii_lowercase();
    let norm: String = low.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut notes: Vec<&'static str> = Vec::new();

    if [
        "/etc/shadow",
        "/etc/gshadow",
        "/etc/master.passwd",
        "/etc/security/passwd",
        "/etc/sudoers",
        "/var/db/dslocal",
    ]
    .iter()
    .any(|p| low.contains(p))
    {
        notes.push("Reads or changes the system password store.");
    }

    if (has_word(&norm, "curl") || has_word(&norm, "wget"))
        && norm.contains('|')
        && [
            "| sh", "|sh", "| bash", "|bash", "| zsh", "|zsh", "| dash", "|dash", "| python",
            "|python", "| perl", "|perl", "| ruby", "| node", "| sudo", "|sudo",
        ]
        .iter()
        .any(|p| norm.contains(p))
    {
        notes.push("Installs or runs a remote script through a pipe.");
    }

    if has_word(&norm, "rm")
        || has_word(&norm, "shred")
        || has_word(&norm, "unlink")
        || norm.contains(" -delete")
    {
        notes.push("Deletes files.");
    }

    if low.contains("/boot")
        || low.contains("/etc/fstab")
        || has_word(&norm, "grub-install")
        || has_word(&norm, "update-grub")
        || has_word(&norm, "efibootmgr")
        || has_word(&norm, "bootctl")
        || has_word(&norm, "update-initramfs")
        || has_word(&norm, "mkinitcpio")
        || has_word(&norm, "dracut")
    {
        notes.push("Changes boot settings.");
    }

    if has_word(&norm, "fdisk")
        || has_word(&norm, "parted")
        || has_word(&norm, "gdisk")
        || has_word(&norm, "sfdisk")
        || has_word(&norm, "cfdisk")
        || has_word(&norm, "lvremove")
        || has_word(&norm, "vgremove")
        || has_word(&norm, "pvremove")
        || has_word(&norm, "mdadm")
        || has_word(&norm, "cryptsetup")
        || has_word(&norm, "mount")
        || has_word(&norm, "umount")
        || has_word(&norm, "dd")
        || norm.contains("zfs destroy")
        || norm.contains("zpool ")
        || low.contains("/dev/sd")
        || low.contains("/dev/nvme")
        || low.contains("/dev/vd")
        || low.contains("/dev/disk")
    {
        notes.push("Changes disks or mounts.");
    }

    if has_word(&norm, "useradd")
        || has_word(&norm, "userdel")
        || has_word(&norm, "usermod")
        || has_word(&norm, "adduser")
        || has_word(&norm, "deluser")
        || has_word(&norm, "groupadd")
        || has_word(&norm, "groupdel")
        || has_word(&norm, "groupmod")
        || has_word(&norm, "passwd")
        || has_word(&norm, "chpasswd")
        || has_word(&norm, "visudo")
        || has_word(&norm, "dscl")
        || low.contains("/etc/passwd")
        || low.contains("/etc/group")
    {
        notes.push("Changes users or groups.");
    }

    if (has_word(&norm, "chmod")
        || has_word(&norm, "chown")
        || has_word(&norm, "chgrp")
        || has_word(&norm, "setfacl"))
        && (norm.contains(" -r")
            || norm.contains(" --recursive")
            || [
                " /etc", " /usr", " /var", " /bin", " /sbin", " /lib", " /boot", " /root",
                " /opt", " /sys", " /proc", " /dev",
            ]
            .iter()
            .any(|p| norm.contains(p))
            || norm.ends_with(" /"))
    {
        notes.push("Changes permissions of system folders.");
    }

    if notes.is_empty() {
        None
    } else {
        Some(notes.join(" "))
    }
}

fn has_word(haystack: &str, word: &str) -> bool {
    haystack
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '-' && c != '.')
        .any(|tok| tok == word)
}

fn validate_https_url(raw: &str) -> Result<(), AdminError> {
    let parsed = url::Url::parse(raw).map_err(|_| AdminError::Invalid("URL must be a valid https URL.".into()))?;
    if parsed.scheme() != "https" || parsed.host_str().is_none() {
        return Err(AdminError::Invalid("URL must use https.".into()));
    }
    Ok(())
}

fn validate_env_name(name: &str) -> Result<(), AdminError> {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return Err(AdminError::Invalid("Environment variable name is empty.".into()));
    };
    if !(first.is_ascii_alphabetic() || first == '_')
        || !chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
    {
        return Err(AdminError::Invalid("Environment variable name is not valid.".into()));
    }
    let upper = name.to_ascii_uppercase();
    if upper == "PATH"
        || upper == "IFS"
        || upper == "ENV"
        || upper == "BASH_ENV"
        || upper.starts_with("LD_")
        || upper.starts_with("DYLD_")
    {
        return Err(AdminError::Invalid("That environment variable name is not allowed.".into()));
    }
    Ok(())
}

fn append_private_line(path: &Path, line: &str) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            .open(path)?;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
        writeln!(f, "{line}")?;
        Ok(())
    }
    #[cfg(not(unix))]
    {
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new().create(true).append(true).open(path)?;
        writeln!(f, "{line}")?;
        Ok(())
    }
}

/// Keeps the first `OUTPUT_HEAD_CAP` (4 KB) and last `OUTPUT_TAIL_CAP` (60 KB) bytes.
struct CappedOutput {
    head: Vec<u8>,
    tail: VecDeque<u8>,
    dropped: usize,
}

impl CappedOutput {
    fn new() -> Self {
        Self {
            head: Vec::new(),
            tail: VecDeque::new(),
            dropped: 0,
        }
    }

    fn push(&mut self, text: &str) {
        let mut bytes = text.as_bytes();
        if self.head.len() < OUTPUT_HEAD_CAP {
            let take = (OUTPUT_HEAD_CAP - self.head.len()).min(bytes.len());
            self.head.extend_from_slice(&bytes[..take]);
            bytes = &bytes[take..];
        }
        if bytes.is_empty() {
            return;
        }
        if bytes.len() >= OUTPUT_TAIL_CAP {
            self.dropped += self.tail.len() + (bytes.len() - OUTPUT_TAIL_CAP);
            self.tail.clear();
            self.tail.extend(&bytes[bytes.len() - OUTPUT_TAIL_CAP..]);
        } else {
            let overflow = (self.tail.len() + bytes.len()).saturating_sub(OUTPUT_TAIL_CAP);
            if overflow > 0 {
                self.tail.drain(..overflow);
                self.dropped += overflow;
            }
            self.tail.extend(bytes);
        }
    }

    fn finish(self) -> String {
        if self.dropped == 0 {
            let mut all = self.head;
            all.extend(self.tail);
            return String::from_utf8_lossy(&all).into_owned();
        }
        let head = String::from_utf8_lossy(&self.head);
        let tail_vec: Vec<u8> = self.tail.into_iter().collect();
        let tail = String::from_utf8_lossy(&tail_vec);
        format!("{head}\n... [output truncated] ...\n{tail}")
    }
}

/// Redacts known secret patterns plus a per-run secret literal, even when split across chunks.
struct StreamingRedactor<'a> {
    secret: Option<&'a str>,
    strip_marker: Option<&'static str>,
    pending: String,
    hold_bytes: usize,
}

impl<'a> StreamingRedactor<'a> {
    fn new(secret: Option<&'a str>, strip_marker: Option<&'static str>) -> Self {
        let secret = secret.filter(|s| !s.is_empty());
        let sec_hold = secret.map_or(0, |s| s.len().saturating_sub(1));
        let marker_hold = strip_marker.map_or(0, |m| m.len().saturating_sub(1));
        Self {
            secret,
            strip_marker,
            pending: String::new(),
            hold_bytes: sec_hold.max(marker_hold),
        }
    }

    fn push(&mut self, chunk: &str) -> String {
        if chunk.is_empty() {
            return String::new();
        }
        self.pending.push_str(chunk);
        self.scrub_literals_in_pending();

        // Redact everything before any incomplete trailing token so hold_bytes never splits
        // a completed `Bearer <token>` or phrase across two emit boundaries.
        let complete_end =
            crate::secrets::potential_secret_tail_start(&self.pending).unwrap_or(self.pending.len());
        let redacted_prefix_len = if complete_end > 0 {
            let redacted = self.redact_final(&self.pending[..complete_end]);
            let new_len = redacted.len();
            self.pending.replace_range(..complete_end, &redacted);
            new_len
        } else {
            0
        };

        let mut safe_end = redacted_prefix_len.min(self.pending.len().saturating_sub(self.hold_bytes));
        while safe_end > 0 && !self.pending.is_char_boundary(safe_end) {
            safe_end -= 1;
        }
        if safe_end == 0 {
            return String::new();
        }
        self.pending.drain(..safe_end).collect()
    }

    fn finish(&mut self) -> String {
        if self.pending.is_empty() {
            return String::new();
        }
        self.scrub_literals_in_pending();
        let rest = std::mem::take(&mut self.pending);
        self.redact_final(&rest)
    }

    fn scrub_literals_in_pending(&mut self) {
        if let Some(marker) = self.strip_marker
            && self.pending.contains(marker)
        {
            self.pending = self.pending.replace(marker, "");
        }
        if let Some(sec) = self.secret
            && self.pending.contains(sec)
        {
            self.pending = self.pending.replace(sec, crate::redact::HIDDEN);
        }
    }

    fn redact_final(&self, text: &str) -> String {
        let first = crate::redact::redact(text);
        let second = crate::secrets::redact_text(first.as_ref());
        if let Some(sec) = self.secret
            && second.contains(sec)
        {
            second.replace(sec, crate::redact::HIDDEN)
        } else {
            second
        }
    }
}

enum SudoOutcome {
    Completed(RunOutput),
    WrongPassword,
}

fn shell_program() -> &'static str {
    if Path::new("/bin/bash").exists() {
        "/bin/bash"
    } else {
        "/bin/sh"
    }
}

#[cfg(unix)]
fn configure_isolated_session(cmd: &mut tokio::process::Command) {
    // SAFETY: `setsid` and `setpgid` are async-signal-safe POSIX calls.
    // A new session detaches from any controlling tty so sudo never reads `/dev/tty`
    // and puts the child in its own process group (PGID == PID).
    unsafe {
        cmd.pre_exec(|| {
            if libc::setsid() == -1 {
                let _ = libc::setpgid(0, 0);
            }
            Ok(())
        });
    }
}

#[cfg(unix)]
async fn terminate_child(child: &mut tokio::process::Child) {
    if let Some(pid) = child.id() {
        let pid_i32 = pid as i32;
        // Send SIGTERM first so sudo can relay it to root children before exiting.
        unsafe {
            libc::kill(pid_i32, libc::SIGTERM);
            libc::kill(-pid_i32, libc::SIGTERM);
        }
        if tokio::time::timeout(CANCEL_GRACE, child.wait()).await.is_ok() {
            return;
        }
        unsafe {
            libc::kill(-pid_i32, libc::SIGKILL);
            libc::kill(pid_i32, libc::SIGKILL);
        }
    }
    let _ = child.start_kill();
    let _ = child.wait().await;
}

fn looks_like_wrong_sudo_password(stderr_raw: &str, exit_code: i32) -> bool {
    if exit_code == 0 {
        return false;
    }
    // Re-prompting after we sent one line and closed stdin is a definite auth failure.
    if stderr_raw.matches(SUDO_PROMPT_MARKER).count() >= 2 {
        return true;
    }
    let low = stderr_raw.to_ascii_lowercase();
    for line in low.lines().map(str::trim) {
        let stripped = line.trim_start_matches(&SUDO_PROMPT_MARKER.to_ascii_lowercase()).trim();
        if stripped == "sorry, try again."
            || stripped == "authentication failed, try again."
            || stripped == "authentication failed."
            || stripped.starts_with("sudo:")
                && (stripped.contains("incorrect password")
                    || stripped.contains("incorrect authentication attempt")
                    || stripped.contains("authentication failed")
                    || stripped.contains("no password was provided")
                    || stripped.contains("a password is required")
                    || stripped.contains("pam authentication error"))
        {
            return true;
        }
    }
    false
}

#[cfg(unix)]
async fn run_sudo_command<F>(
    sudo_path: &Path,
    command: &str,
    cwd: &Path,
    password: Option<&Secret>,
    cancel_rx: watch::Receiver<bool>,
    on_chunk: &mut F,
) -> Result<SudoOutcome, AdminError>
where
    F: FnMut(&str) + Send,
{
    use std::process::Stdio;
    use tokio::io::AsyncWriteExt;

    let shell = shell_program();
    let mut cmd = tokio::process::Command::new(sudo_path);
    if password.is_some() {
        // `-k` ignores any cached ticket and avoids leaving a new cached ticket behind.
        cmd.args(["-S", "-k", "-p", SUDO_PROMPT_MARKER, "--", shell, "-c", command])
            .stdin(Stdio::piped());
    } else {
        cmd.args(["-k", "-n", "--", shell, "-c", command])
            .stdin(Stdio::null());
    }
    cmd.current_dir(cwd)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    configure_isolated_session(&mut cmd);

    let mut child = cmd.spawn().map_err(|e| AdminError::Io(format!("Failed to start sudo: {e}")))?;

    if let Some(pw) = password
        && let Some(mut stdin) = child.stdin.take()
    {
        let _ = stdin.write_all(pw.expose().as_bytes()).await;
        let _ = stdin.write_all(b"\n").await;
        let _ = stdin.flush().await;
        drop(stdin);
    }

    let (exit_code, output, stderr_probe) = stream_child(
        &mut child,
        password.map(Secret::expose),
        Some(SUDO_PROMPT_MARKER),
        cancel_rx,
        on_chunk,
    )
    .await?;

    if looks_like_wrong_sudo_password(&stderr_probe, exit_code) {
        return Ok(SudoOutcome::WrongPassword);
    }
    Ok(SudoOutcome::Completed(RunOutput { exit_code, output }))
}

#[cfg(not(unix))]
async fn run_sudo_command<F>(
    _sudo_path: &Path,
    _command: &str,
    _cwd: &Path,
    _password: Option<&Secret>,
    _cancel_rx: watch::Receiver<bool>,
    _on_chunk: &mut F,
) -> Result<SudoOutcome, AdminError>
where
    F: FnMut(&str) + Send,
{
    Err(AdminError::Unavailable("not available here"))
}

#[cfg(unix)]
async fn run_as_person<F>(
    command: &str,
    cwd: &Path,
    secret: Option<(&str, &Secret)>,
    cancel_rx: watch::Receiver<bool>,
    on_chunk: &mut F,
) -> Result<RunOutput, AdminError>
where
    F: FnMut(&str) + Send,
{
    use std::process::Stdio;

    let shell = shell_program();
    let mut cmd = tokio::process::Command::new(shell);
    cmd.args(["-c", command])
        .current_dir(cwd)
        .envs(secret.map(|(name, value)| (name, value.expose())))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    configure_isolated_session(&mut cmd);

    let mut child = cmd.spawn().map_err(|e| AdminError::Io(format!("Failed to start command: {e}")))?;

    let (exit_code, output, _) = stream_child(
        &mut child,
        secret.map(|(_, value)| value.expose()),
        None,
        cancel_rx,
        on_chunk,
    )
    .await?;

    Ok(RunOutput { exit_code, output })
}

#[cfg(not(unix))]
async fn run_as_person<F>(
    _command: &str,
    _cwd: &Path,
    _secret: Option<(&str, &Secret)>,
    _cancel_rx: watch::Receiver<bool>,
    _on_chunk: &mut F,
) -> Result<RunOutput, AdminError>
where
    F: FnMut(&str) + Send,
{
    Err(AdminError::Unavailable("not available here"))
}

/// The text so far. A letter cut in two by the end of a read waits for its other half, or a password with such a
/// letter in it would not be recognised and hidden.
#[cfg(unix)]
fn whole_chars(rest: &mut Vec<u8>, new: &[u8]) -> String {
    rest.extend_from_slice(new);
    let end = match std::str::from_utf8(rest) {
        Err(err) if err.error_len().is_none() => err.valid_up_to(),
        _ => rest.len(),
    };
    let out = String::from_utf8_lossy(&rest[..end]).into_owned();
    rest.drain(..end);
    out
}

#[cfg(unix)]
async fn stream_child<F>(
    child: &mut tokio::process::Child,
    secret: Option<&str>,
    strip_marker: Option<&'static str>,
    mut cancel_rx: watch::Receiver<bool>,
    on_chunk: &mut F,
) -> Result<(i32, String, String), AdminError>
where
    F: FnMut(&str) + Send,
{
    use tokio::io::AsyncReadExt;

    let mut stdout = child.stdout.take();
    let mut stderr = child.stderr.take();
    let mut out_buf = [0u8; 4096];
    let mut err_buf = [0u8; 4096];

    let mut redactor = StreamingRedactor::new(secret, strip_marker);
    let mut capped = CappedOutput::new();
    let mut stderr_probe = String::new();
    let (mut out_rest, mut err_rest) = (Vec::new(), Vec::new());

    let mut emit = |chunk: &str, redactor: &mut StreamingRedactor<'_>, capped: &mut CappedOutput| {
        let clean = redactor.push(chunk);
        if !clean.is_empty() {
            capped.push(&clean);
            on_chunk(&clean);
        }
    };

    loop {
        if *cancel_rx.borrow() {
            terminate_child(child).await;
            return Err(AdminError::Cancelled);
        }
        if stdout.is_none() && stderr.is_none() {
            break;
        }
        tokio::select! {
            changed = cancel_rx.changed() => {
                if changed.is_err() || *cancel_rx.borrow() {
                    terminate_child(child).await;
                    return Err(AdminError::Cancelled);
                }
            }
            res = async {
                match stdout.as_mut() {
                    Some(s) => s.read(&mut out_buf).await,
                    None => std::future::pending().await,
                }
            } => {
                match res {
                    Ok(0) | Err(_) => stdout = None,
                    Ok(n) => {
                        let s = whole_chars(&mut out_rest, &out_buf[..n]);
                        emit(&s, &mut redactor, &mut capped);
                    }
                }
            }
            res = async {
                match stderr.as_mut() {
                    Some(s) => s.read(&mut err_buf).await,
                    None => std::future::pending().await,
                }
            } => {
                match res {
                    Ok(0) | Err(_) => stderr = None,
                    Ok(n) => {
                        let s = whole_chars(&mut err_rest, &err_buf[..n]);
                        if stderr_probe.len() < 4096 {
                            stderr_probe.push_str(&s);
                        }
                        emit(&s, &mut redactor, &mut capped);
                    }
                }
            }
        }
    }

    let tail = redactor.finish();
    if !tail.is_empty() {
        capped.push(&tail);
        on_chunk(&tail);
    }

    let status = tokio::select! {
        changed = cancel_rx.changed() => {
            if changed.is_err() || *cancel_rx.borrow() {
                terminate_child(child).await;
                return Err(AdminError::Cancelled);
            }
            child.wait().await.map_err(|e| AdminError::Io(e.to_string()))?
        }
        res = child.wait() => res.map_err(|e| AdminError::Io(e.to_string()))?,
    };

    Ok((status.code().unwrap_or(-1), capped.finish(), stderr_probe))
}

#[cfg(test)]
#[path = "admin_tests.rs"]
mod tests;
