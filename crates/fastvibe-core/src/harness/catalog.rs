//! Normalize the installed Codex model registry before presenting it to clients.
use super::{ConfigOption, ConfigOptionKind, ConfigValue, ModelSpec};
use serde_json::Value;
use std::collections::HashMap;

// The registry supplies the wire tier ID, which can differ from its display name.
const FAST_TIER_PREFIX: &str = "service_tier/";

fn fast_tier(row: &Value) -> Option<&str> {
    let current = row["serviceTiers"]
        .as_array()
        .into_iter()
        .flatten()
        .find_map(|tier| {
            let id = tier["id"].as_str()?.trim();
            (!id.is_empty()
                && (id == "fast"
                    || tier["name"]
                        .as_str()
                        .is_some_and(|s| s.eq_ignore_ascii_case("fast"))))
            .then_some(id)
        });
    current.or_else(|| {
        row["additionalSpeedTiers"]
            .as_array()?
            .iter()
            .any(|v| v.as_str() == Some("fast"))
            .then_some("fast")
    })
}

pub(super) fn selected_service_tier(config: &super::BTreeMap<String, ConfigValue>) -> Option<&str> {
    config.iter().find_map(|(key, value)| {
        let id = key.strip_prefix(FAST_TIER_PREFIX)?.trim();
        if id.is_empty() {
            return None;
        }
        match value {
            ConfigValue::Bool(true) => Some(id),
            ConfigValue::Bool(false) => Some("default"),
            _ => None,
        }
    })
}

pub(super) fn codex_model(row: &Value) -> Option<ModelSpec> {
    if row["hidden"].as_bool() == Some(true) {
        return None;
    }
    let field = |key: &str| row[key].as_str().map(str::trim).filter(|s| !s.is_empty());
    let id = field("model").or_else(|| field("id"))?;
    Some(ModelSpec {
        id: id.into(),
        label: field("displayName").unwrap_or(id).into(),
        description: field("description").unwrap_or_default().into(),
        default_reasoning: field("defaultReasoningEffort").map(str::to_owned),
        reasoning: row["supportedReasoningEfforts"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|e| e["reasoningEffort"].as_str().map(str::to_owned))
            .collect(),
        older: field("upgrade").is_some(),
        config_options: fast_tier(row)
            .map(|id| ConfigOption {
                id: format!("{FAST_TIER_PREFIX}{id}"),
                label: "快速模式".into(),
                kind: ConfigOptionKind::Boolean,
                options: vec![],
                default: None,
            })
            .into_iter()
            .collect(),
    })
}

fn gpt_family(id: &str) -> Option<(String, Vec<u32>)> {
    let normalized = id.to_ascii_lowercase();
    let (version, family) = normalized.strip_prefix("gpt-")?.split_once('-')?;
    if family.is_empty() || !family.bytes().all(|c| c.is_ascii_alphabetic()) {
        return None;
    }
    let mut version = version
        .split('.')
        .map(str::parse)
        .collect::<Result<Vec<u32>, _>>()
        .ok()?;
    while version.last() == Some(&0) {
        version.pop();
    }
    Some((family.into(), version))
}

/// Compare only versioned members of the same family, including across registry pages.
pub(super) fn mark_older_versions(models: &mut [ModelSpec]) {
    let versions = models.iter().map(|m| gpt_family(&m.id)).collect::<Vec<_>>();
    let mut newest = HashMap::new();
    for (family, version) in versions.iter().flatten() {
        let best = newest.entry(family).or_insert(version);
        if version > *best {
            *best = version;
        }
    }
    for (model, version) in models.iter_mut().zip(&versions) {
        if let Some((family, version)) = version {
            model.older |= version < newest[family];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn service_tier_uses_the_registered_id_only_after_an_explicit_choice() {
        let mut settings = Default::default();
        assert_eq!(selected_service_tier(&settings), None);
        let m = codex_model(&json!({"id":"test","serviceTiers":[{"id":"priority","name":"Fast"}]}))
            .unwrap();
        let option = &m.config_options[0];
        assert_eq!(option.kind, ConfigOptionKind::Boolean);
        settings.insert(option.id.clone(), ConfigValue::Bool(true));
        assert_eq!(selected_service_tier(&settings), Some("priority"));
        settings.insert(option.id.clone(), ConfigValue::Bool(false));
        assert_eq!(selected_service_tier(&settings), Some("default"));
        assert_eq!(
            fast_tier(&json!({"additionalSpeedTiers":["fast"]})),
            Some("fast")
        );
        assert!(
            codex_model(&json!({"id":"other"}))
                .unwrap()
                .config_options
                .is_empty()
        );
    }

    #[test]
    fn registry_keeps_model_metadata_and_compares_numeric_versions_within_family() {
        assert!(codex_model(&json!({"hidden":true,"id":"private"})).is_none());
        assert!(codex_model(&json!({"displayName":"No id"})).is_none());
        let mut models: Vec<_> = [
            json!({"id":"gpt-6.9-sol", "displayName":"Sol", "defaultReasoningEffort":"minimal", "description":"Fast", "supportedReasoningEfforts":[{"reasoningEffort":"minimal"}]}),
            json!({"id":"gpt-6.10-sol"}), json!({"id":"gpt-6.10.0-sol"}),
            json!({"id":"gpt-6.1-astra"}), json!({"id":"other","upgrade":"next"}),
        ].iter().filter_map(codex_model).collect();
        mark_older_versions(&mut models);
        assert_eq!(
            models.iter().map(|m| m.older).collect::<Vec<_>>(),
            [true, false, false, false, true]
        );
        assert_eq!(models[0].default_reasoning.as_deref(), Some("minimal"));
        assert_eq!(models[0].reasoning, ["minimal"]);
        assert_eq!(models[0].description, "Fast");
        assert_eq!(models[0].label, "Sol");
    }
}
