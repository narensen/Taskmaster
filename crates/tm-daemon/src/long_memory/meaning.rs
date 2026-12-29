//! What a passage means, as numbers, from a small model on this computer. Nothing is sent anywhere: an
//! address that is not this computer's own is refused.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};

/// Fetched when the person wants search by meaning. Small, and reads over a hundred languages.
pub const SUGGESTED: &str = "embeddinggemma";
/// Their first 512 numbers are made to be used alone.
const KNOWN: &[&str] = &["embeddinggemma", "qwen3-embedding", "nomic-embed-text", "mxbai-embed-large"];

fn here() -> Option<String> {
    let base = crate::computer_team::ollama_base_url();
    matches!(url::Url::parse(&base).ok()?.host_str(), Some("localhost" | "127.0.0.1" | "[::1]")).then_some(base)
}

/// The model that is installed, asked for once a minute at most.
pub fn model() -> Option<String> {
    static KEPT: Mutex<Option<(Instant, Option<String>)>> = Mutex::new(None);
    let mut kept = KEPT.lock().unwrap();
    if let Some((at, model)) = kept.as_ref()
        && at.elapsed() < Duration::from_secs(if model.is_some() { 60 } else { 10 })
    {
        return model.clone();
    }
    let found = look();
    *kept = Some((Instant::now(), found.clone()));
    found
}

fn look() -> Option<String> {
    let body: Value = ureq::get(&format!("{}/api/tags", here()?)).timeout(Duration::from_millis(900)).call().ok()?.into_json().ok()?;
    let names: Vec<&str> = body["models"].as_array()?.iter().filter(|m| m["remote_host"].is_null()).filter_map(|m| m["name"].as_str()).collect();
    KNOWN.iter().find_map(|k| names.iter().find(|n| n.rsplit('/').next().unwrap_or(n).starts_with(k))).map(|n| n.to_string())
}

fn embed(model: &str, input: Vec<String>, patience: Duration) -> Result<Vec<Vec<f32>>> {
    let base = here().context("the model is not on this computer")?;
    let count = input.len();
    let body: Value = ureq::post(&format!("{base}/api/embed"))
        .timeout(patience)
        .send_json(json!({ "model": model, "input": input, "truncate": true, "keep_alive": "10m" }))
        .map_err(|err| anyhow::anyhow!("the model that reads for meaning did not answer: {err}"))?
        .into_json()?;
    let read: Vec<Vec<f32>> = body["embeddings"]
        .as_array()
        .context("the model gave no numbers")?
        .iter()
        .map(|v| v.as_array().into_iter().flatten().filter_map(Value::as_f64).map(|x| x as f32).collect())
        .collect();
    ensure!(read.len() == count, "the model read {} of {count} passages", read.len());
    Ok(read)
}

/// Each model was taught to tell a question from a text by the words in front of it.
pub fn of_question(model: &str, question: &str, patience: Duration) -> Result<Vec<f32>> {
    let question: String = question.chars().take(1200).collect();
    let input = if model.contains("embeddinggemma") {
        format!("task: search result | query: {question}")
    } else if model.contains("qwen3") {
        format!("Instruct: Given a question, find the passage of the person's own records that answers it\nQuery:{question}")
    } else if model.contains("nomic") {
        format!("search_query: {question}")
    } else {
        format!("Represent this sentence for searching relevant passages: {question}")
    };
    Ok(embed(model, vec![input], patience)?.remove(0))
}

pub fn of_passages(model: &str, passages: &[(i64, String, String)]) -> Result<Vec<(i64, Vec<f32>)>> {
    let input = passages
        .iter()
        .map(|(_, title, text)| {
            let title = if title.trim().is_empty() || text.starts_with(title.as_str()) { "none" } else { title };
            if model.contains("embeddinggemma") {
                format!("title: {title} | text: {text}")
            } else if model.contains("nomic") {
                format!("search_document: {title}\n{text}")
            } else {
                format!("{title}\n{text}")
            }
        })
        .collect();
    let read = embed(model, input, Duration::from_secs(180))?;
    Ok(passages.iter().map(|p| p.0).zip(read).collect())
}
