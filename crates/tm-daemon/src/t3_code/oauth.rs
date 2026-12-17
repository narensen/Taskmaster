//! Local T3 Code advertises an OAuth resource specifically for MCP.
//! An ordinary T3 terminal session cannot authenticate this resource.
use super::{DEFAULT_T3_MCP_ENDPOINT, save_config};
use anyhow::{Context, Result, ensure};
use axum::{Router, extract::Query, routing::get};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{sync::Arc, time::Duration};

const ISSUER: &str = "http://127.0.0.1:3773";

struct Login {
    issuer: String,
    client: String,
    redirect: String,
    verifier: String,
    state: String,
}

#[derive(Deserialize)]
struct Callback {
    state: String,
    #[serde(default)]
    code: String,
    iss: Option<String>,
}

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new().redirects(0).timeout(Duration::from_secs(10)).build()
}

impl Login {
    fn register(issuer: &str, redirect: String) -> Result<Self> {
        let result: Value = agent().post(&format!("{issuer}/oauth/mcp/register"))
            .send_json(json!({
                "client_name": "Taskmaster",
                "redirect_uris": [&redirect],
                "grant_types": ["authorization_code"],
                "response_types": ["code"],
                "token_endpoint_auth_method": "none"
            })).context("Open T3 Code and enable MCP sign-in")?.into_json()?;
        Ok(Self {
            issuer: issuer.into(),
            client: result["client_id"].as_str().context("Missing client ID")?.to_owned(),
            redirect,
            verifier: URL_SAFE_NO_PAD.encode(crate::secret::random_bytes(32)?),
            state: crate::secret::random_hex(24)?,
        })
    }

    fn url(&self) -> String {
        let mut url = url::Url::parse(&format!("{}/oauth/mcp/authorize", self.issuer)).unwrap();
        url.query_pairs_mut()
            .append_pair("client_id", &self.client)
            .append_pair("response_type", "code")
            .append_pair("redirect_uri", &self.redirect)
            .append_pair("resource", &format!("{}/mcp", self.issuer))
            .append_pair("scope", "orchestration:read orchestration:operate")
            .append_pair("state", &self.state)
            .append_pair("code_challenge_method", "S256")
            .append_pair("code_challenge", &URL_SAFE_NO_PAD.encode(Sha256::digest(&self.verifier)));
        url.into()
    }

    fn finish(&self, reply: Callback) -> Result<()> {
        ensure!(!reply.code.is_empty() && reply.state == self.state && reply.iss.as_deref().is_none_or(|i| i == self.issuer), "Invalid T3 login");
        let result: Value = agent().post(&format!("{}/oauth/mcp/token", self.issuer))
            .send_form(&[
                ("grant_type", "authorization_code"),
                ("client_id", &self.client),
                ("code", &reply.code),
                ("redirect_uri", &self.redirect),
                ("code_verifier", &self.verifier),
                ("resource", &format!("{}/mcp", self.issuer)),
            ])?.into_json()?;
        let token = result["access_token"].as_str().filter(|s| !s.trim().is_empty()).context("No MCP token")?;
        save_config(Some(DEFAULT_T3_MCP_ENDPOINT), Some(token))?;
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, Deserialize)]
pub struct PhoneLogin {
    pub mcp_url: String,
    pub phone_origin: String,
}

impl PhoneLogin {
    fn issuer(&self) -> Result<String> {
        for (value, suffix) in [(&self.mcp_url, "/mcp"), (&self.phone_origin, "")] {
            let url = url::Url::parse(value)?;
            ensure!(url.scheme() == "https" && url.domain().is_some()
                && *value == format!("{}{suffix}", url.origin().ascii_serialization()),
                "Use the HTTPS T3 Connect MCP URL ending in /mcp and the HTTPS phone origin.");
        }
        Ok(self.mcp_url.trim_end_matches("/mcp").to_owned())
    }

    pub fn configure(self) -> Result<()> {
        let _guard = super::CONFIG_LOCK.lock().unwrap();
        let mut cfg = super::load_config();
        cfg.phone_login = if self.mcp_url.is_empty() {
            None
        } else {
            self.issuer()?;
            Some(self)
        };
        super::persist_config(&cfg)
    }
}

type Owner = (String, String);
#[derive(Default)]
struct Pending(std::collections::HashMap<Owner, (std::time::Instant, Login)>);

impl Pending {
    fn take(&mut self, owner: &Owner, state: &str) -> Result<Login> {
        self.0.retain(|_, (time, _)| time.elapsed() < Duration::from_secs(600));
        ensure!(self.0.get(owner).is_some_and(|(_, login)| login.state == state),
            "Sign-in expired or belongs to another phone. Start again.");
        Ok(self.0.remove(owner).unwrap().1)
    }
}

// Only invoked for a claimed command from a currently paired phone.
// The desktop pins both origins. No URL from a relay command is fetched.
pub fn phone(owner: Owner, kind: &str, body: &Value) -> Result<Value> {
    static PENDING: std::sync::LazyLock<std::sync::Mutex<Pending>> = std::sync::LazyLock::new(Default::default);
    let settings = super::load_config().phone_login.context("Enable phone sign-in in Taskmaster’s T3 Code MCP settings on your computer.")?;
    let issuer = settings.issuer()?;
    let redirect = format!("{}/", settings.phone_origin);
    if kind == "t3_code.auth.start" {
        ensure!(body["origin"] == settings.phone_origin, "This phone site does not match the computer’s settings.");
        let login = Login::register(&issuer, redirect).map_err(|_| anyhow::anyhow!("Cannot reach T3 Connect. Check the MCP URL and that T3 Code is online."))?;
        let url = login.url();
        let mut pending = PENDING.lock().unwrap();
        pending.0.retain(|_, (time, _)| time.elapsed() < Duration::from_secs(600));
        ensure!(pending.0.len() < 64 || pending.0.contains_key(&owner), "Too many pending sign-ins.");
        pending.0.insert(owner, (std::time::Instant::now(), login));
        return Ok(json!({"authorize_url":url}));
    }
    ensure!(kind == "t3_code.auth.finish", "Unknown sign-in request");
    let reply: Callback = serde_json::from_value(body.clone()).map_err(|_| anyhow::anyhow!("Invalid sign-in response"))?;
    let login = PENDING.lock().unwrap().take(&owner, &reply.state)?;
    ensure!(login.issuer == issuer && login.redirect == redirect, "Sign-in settings changed. Start again.");
    login.finish(reply).map_err(|_| anyhow::anyhow!("T3 Code could not verify access on this computer. Start sign-in again."))?;
    Ok(json!({"connected":true}))
}

// Keep only the current desktop attempt. A status request waits for the
// callback without re-probing T3 or exposing the verifier to the renderer.
type Attempt = (String, tokio::sync::watch::Sender<&'static str>);
static ACTIVE: std::sync::Mutex<Option<Attempt>> = std::sync::Mutex::new(None);

pub async fn wait_for_login(id: &str) -> &'static str {
    let Some(mut rx) = ACTIVE.lock().unwrap().as_ref()
        .filter(|(key, _)| key == id).map(|(_, tx)| tx.subscribe()) else {
        return "expired";
    };
    let _ = tokio::time::timeout(Duration::from_secs(20), rx.wait_for(|s| *s != "pending")).await;
    *rx.borrow()
}

/// One short-lived, loopback-only callback. No credentials pass through the web app.
pub async fn start() -> Result<(String, String)> {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let redirect = format!("http://{}/callback", listener.local_addr()?);
    let login = tokio::task::spawn_blocking(move || Login::register(ISSUER, redirect)).await??;
    let url = login.url();
    let id = crate::secret::random_hex(16)?;
    let (tx, _) = tokio::sync::watch::channel("pending");
    if let Some((_, previous)) = ACTIVE.lock().unwrap().replace((id.clone(), tx.clone())) {
        previous.send_replace("expired");
    }
    let login = Arc::new(std::sync::Mutex::new(Some(login)));
    let complete = tx.clone();
    let router = Router::new().route("/callback", get(move |Query(reply): Query<Callback>| {
        let login = login.clone();
        let complete = complete.clone();
        async move {
            if *complete.borrow() != "pending" {
                return "This sign-in has expired. Return to Taskmaster.";
            }
            let Some(login) = login.lock().unwrap().take_if(|l| l.state == reply.state) else {
                return "Invalid or expired T3 Code sign-in.";
            };
            if reply.code.is_empty() {
                complete.send_replace("cancelled");
                return "Sign-in cancelled. You can return to Taskmaster.";
            }
            match tokio::task::spawn_blocking(move || login.finish(reply)).await {
                Ok(Ok(())) => {
                    complete.send_replace("connected");
                    "T3 Code connected. You can close this tab and return to Taskmaster."
                }
                _ => {
                    complete.send_replace("failed");
                    "T3 Code could not be verified. Reconnect from Taskmaster Devices."
                }
            }
        }
    }));
    tokio::spawn(async move {
        let mut monitor = tx.subscribe();
        let _ = axum::serve(listener, router).with_graceful_shutdown(async move {
            if tokio::time::timeout(Duration::from_secs(600), monitor.wait_for(|s| *s != "pending")).await.is_err() {
                tx.send_replace("expired");
            }
        }).await;
    });
    Ok((url, id))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn t3_sign_in_result_is_scoped_to_the_current_attempt() {
        let (tx, _) = tokio::sync::watch::channel("pending");
        *ACTIVE.lock().unwrap() = Some(("active".into(), tx.clone()));
        assert_eq!(wait_for_login("old").await, "expired");
        tx.send_replace("cancelled");
        assert_eq!(wait_for_login("active").await, "cancelled");
        *ACTIVE.lock().unwrap() = None;
    }

    #[test]
    fn t3_phone_login_pins_origins_and_consumes_once() {
        let mut settings = PhoneLogin {
            mcp_url: "https://computer.example/mcp".into(),
            phone_origin: "https://phone.example".into(),
        };
        let issuer = settings.issuer().unwrap();
        for bad in ["http://computer.example/mcp", "https://user@computer.example/mcp", "https://computer.example/mcp?x"] {
            settings.mcp_url = bad.into();
            assert!(settings.issuer().is_err());
        }
        let owner = ("pc".into(), "phone".into());
        let mut pending = Pending::default();
        for age in [601, 0] {
            let login = Login {
                issuer: issuer.clone(), redirect: "https://phone.example/".into(),
                client: "client".into(), state: "request".into(), verifier: "secret".into(),
            };
            let url = url::Url::parse(&login.url()).unwrap();
            assert_eq!(url.origin().ascii_serialization(), issuer);
            assert!(url.query_pairs().any(|(k, v)| k == "resource" && v == "https://computer.example/mcp"));
            pending.0.insert(owner.clone(), (std::time::Instant::now() - Duration::from_secs(age), login));
            assert!(pending.take(&("pc".into(), "other".into()), "request").is_err());
            assert!(pending.take(&owner, "other").is_err());
            assert_eq!(pending.take(&owner, "request").is_ok(), age == 0);
            assert!(pending.take(&owner, "request").is_err());
        }
    }

    #[test]
    fn t3_login_binds_challenge_state_and_local_resource() {
        let login = Login {
            issuer: ISSUER.into(),
            client: "example".into(),
            redirect: "http://127.0.0.1:43210/callback".into(),
            verifier: "only-the-client-knows-this-value".into(),
            state: "expected".into(),
        };
        let url = url::Url::parse(&login.url()).unwrap();
        let params: std::collections::HashMap<_, _> = url.query_pairs().collect();
        assert_eq!(params["resource"], DEFAULT_T3_MCP_ENDPOINT);
        assert_eq!(params["redirect_uri"], login.redirect);
        assert_eq!(params["code_challenge_method"], "S256");
        assert_eq!(params["code_challenge"], URL_SAFE_NO_PAD.encode(Sha256::digest(&login.verifier)));
        assert!(!url.as_str().contains(&login.verifier));
        for (state, issuer) in [("wrong", ISSUER), ("expected", "https://example.invalid")] {
            let error = login.finish(Callback {
                state: state.into(), iss: Some(issuer.into()), code: "unused".into(),
            }).unwrap_err();
            assert_eq!(error.to_string(), "Invalid T3 login");
        }
    }
}
