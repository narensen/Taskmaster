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
    client: String,
    redirect: String,
    verifier: String,
    state: String,
}

#[derive(Deserialize)]
struct Callback {
    state: String,
    code: String,
    iss: Option<String>,
}

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new().redirects(0).timeout(Duration::from_secs(10)).build()
}

impl Login {
    fn register(redirect: String) -> Result<Self> {
        let result: Value = agent().post(&format!("{ISSUER}/oauth/mcp/register"))
            .send_json(json!({
                "client_name": "Taskmaster",
                "redirect_uris": [&redirect],
                "grant_types": ["authorization_code"],
                "response_types": ["code"],
                "token_endpoint_auth_method": "none"
            })).context("Open T3 Code and enable MCP sign-in")?.into_json()?;
        Ok(Self {
            client: result["client_id"].as_str().context("Missing client ID")?.to_owned(),
            redirect,
            verifier: URL_SAFE_NO_PAD.encode(crate::secret::random_bytes(32)?),
            state: crate::secret::random_hex(24)?,
        })
    }

    fn url(&self) -> String {
        let mut url = url::Url::parse(&format!("{ISSUER}/oauth/mcp/authorize")).unwrap();
        url.query_pairs_mut()
            .append_pair("client_id", &self.client)
            .append_pair("response_type", "code")
            .append_pair("redirect_uri", &self.redirect)
            .append_pair("resource", DEFAULT_T3_MCP_ENDPOINT)
            .append_pair("scope", "orchestration:read orchestration:operate")
            .append_pair("state", &self.state)
            .append_pair("code_challenge_method", "S256")
            .append_pair("code_challenge", &URL_SAFE_NO_PAD.encode(Sha256::digest(&self.verifier)));
        url.into()
    }

    fn finish(&self, reply: Callback) -> Result<()> {
        ensure!(reply.state == self.state && reply.iss.as_deref().is_none_or(|i| i == ISSUER), "Invalid T3 login");
        let result: Value = agent().post(&format!("{ISSUER}/oauth/mcp/token"))
            .send_form(&[
                ("grant_type", "authorization_code"),
                ("client_id", &self.client),
                ("code", &reply.code),
                ("redirect_uri", &self.redirect),
                ("code_verifier", &self.verifier),
                ("resource", DEFAULT_T3_MCP_ENDPOINT),
            ])?.into_json()?;
        let token = result["access_token"].as_str().filter(|s| !s.trim().is_empty()).context("No MCP token")?;
        save_config(Some(DEFAULT_T3_MCP_ENDPOINT), Some(token))?;
        Ok(())
    }
}

/// One short-lived, loopback-only callback. No credentials pass through the web app.
pub async fn start() -> Result<String> {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let redirect = format!("http://{}/callback", listener.local_addr()?);
    let login = tokio::task::spawn_blocking(move || Login::register(redirect)).await??;
    let url = login.url();
    let login = Arc::new(std::sync::Mutex::new(Some(login)));
    let done = Arc::new(tokio::sync::Notify::new());
    let stop = done.clone();
    let router = Router::new().route("/callback", get(move |Query(reply): Query<Callback>| {
        let login = login.clone();
        let done = done.clone();
        async move {
            let Some(login) = login.lock().unwrap().take_if(|l| l.state == reply.state) else {
                return "Invalid or expired T3 Code sign-in.";
            };
            let result = tokio::task::spawn_blocking(move || login.finish(reply)).await;
            done.notify_one();
            match result {
                Ok(Ok(())) => "T3 Code connected. Return to Taskmaster and select Sync.",
                _ => "T3 Code could not be verified. Reconnect from Taskmaster Devices.",
            }
        }
    }));
    tokio::spawn(async move {
        let _ = axum::serve(listener, router).with_graceful_shutdown(async move {
            let _ = tokio::time::timeout(Duration::from_secs(600), stop.notified()).await;
        }).await;
    });
    Ok(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn t3_login_binds_challenge_state_and_local_resource() {
        let login = Login {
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
