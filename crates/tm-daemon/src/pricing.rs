//! Custom model pricing & display-alias overrides stored under `~/.taskmaster/model-pricing.json`.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::secret::random_hex;

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct ModelPricingRule {
    pub id: String,
    pub model_pattern: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alias: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_per_1m: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_per_1m: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_read_per_1m: Option<f64>,
}

pub fn project_pricing_path(project: &std::path::Path) -> PathBuf {
    project.join(".taskmaster/model-pricing.json")
}

pub fn pricing_path() -> Option<PathBuf> {
    if cfg!(test) {
        return None;
    }
    std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".taskmaster").join("model-pricing.json"))
}

pub fn load_rules_for(project: &std::path::Path) -> Vec<ModelPricingRule> {
    let mut rules = load_rules_from(pricing_path().as_ref());
    for pr in load_rules_from(Some(&project_pricing_path(project))) {
        if let Some(ex) = rules.iter_mut().find(|r| r.id == pr.id || r.model_pattern == pr.model_pattern) {
            *ex = pr;
        } else {
            rules.push(pr);
        }
    }
    rules
}

pub fn load_rules_from(path: Option<&PathBuf>) -> Vec<ModelPricingRule> {
    let Some(p) = path else {
        return Vec::new();
    };
    std::fs::read_to_string(p)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn list_rules() -> Vec<ModelPricingRule> {
    load_rules_from(pricing_path().as_ref())
}

pub fn save_rules_to(path: &PathBuf, rules: &[ModelPricingRule]) -> anyhow::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(rules)?)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

pub fn upsert_rule_at(path: &PathBuf, mut rule: ModelPricingRule) -> anyhow::Result<Vec<ModelPricingRule>> {
    if rule.model_pattern.trim().is_empty() {
        anyhow::bail!("`model_pattern` is required");
    }
    if rule.id.trim().is_empty() {
        rule.id = format!("mp-{}", random_hex(4)?);
    }
    let mut rules = load_rules_from(Some(path));
    if let Some(ex) = rules.iter_mut().find(|r| r.id == rule.id || r.model_pattern == rule.model_pattern) {
        *ex = rule;
    } else {
        rules.push(rule);
    }
    save_rules_to(path, &rules)?;
    Ok(rules)
}

pub fn delete_rule_at(path: &PathBuf, id: &str) -> anyhow::Result<Vec<ModelPricingRule>> {
    let mut rules = load_rules_from(Some(path));
    rules.retain(|r| r.id != id);
    save_rules_to(path, &rules)?;
    Ok(rules)
}

pub fn estimate_cost_with_rules(
    rules: &[ModelPricingRule],
    model: &str,
    input_tokens: u64,
    output_tokens: u64,
    cache_read_tokens: u64,
) -> Option<(Option<String>, f64)> {
    let matched = rules.iter().find(|r| {
        globset::Glob::new(&r.model_pattern)
            .map(|g| g.compile_matcher().is_match(model))
            .unwrap_or_else(|_| r.model_pattern == model)
    })?;
    let in_rate = matched.input_per_1m.unwrap_or(0.0);
    let out_rate = matched.output_per_1m.unwrap_or(0.0);
    let cache_rate = matched.cache_read_per_1m.unwrap_or(in_rate * 0.1);
    let usd = (input_tokens as f64 / 1_000_000.0) * in_rate
        + (output_tokens as f64 / 1_000_000.0) * out_rate
        + (cache_read_tokens as f64 / 1_000_000.0) * cache_rate;
    Some((matched.alias.clone(), usd))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custom_pricing_overrides_compute_usd_and_alias() {
        let dir = std::env::temp_dir().join(format!("tm-pricing-{}", random_hex(4).unwrap()));
        let path = dir.join("model-pricing.json");
        let rules = upsert_rule_at(
            &path,
            ModelPricingRule {
                id: String::new(),
                model_pattern: "my-local/*".into(),
                alias: Some("Local Quantized 70B".into()),
                input_per_1m: Some(0.5),
                output_per_1m: Some(1.5),
                cache_read_per_1m: Some(0.05),
            },
        )
        .unwrap();
        let (alias, usd) = estimate_cost_with_rules(&rules, "my-local/qwen-72b", 1_000_000, 1_000_000, 1_000_000).unwrap();
        assert_eq!(alias.as_deref(), Some("Local Quantized 70B"));
        assert!((usd - 2.05).abs() < 1e-6);
        let after = delete_rule_at(&path, &rules[0].id).unwrap();
        assert!(after.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
