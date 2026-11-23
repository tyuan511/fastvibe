use super::{App, HarnessId, ModelSpec, ReasoningLevel, reasoning};

/// Indices always refer to the same snapshot, even when the live registry is refreshed.
pub(super) struct Catalog {
    pub models: Vec<ModelSpec>,
    pub main: Vec<usize>,
    pub more: Vec<usize>,
    pub selected: usize,
}

impl Catalog {
    pub fn for_app(app: &App, harness: HarnessId, selected: &str) -> Self {
        let mut models = app
            .controller
            .catalogs()
            .get(&harness)
            .cloned()
            .unwrap_or_default();
        if !models.iter().any(|m| m.id == "default") {
            let automatic = app
                .controller
                .registry
                .get(harness)
                .and_then(|h| h.model_catalog().into_iter().find(|m| m.id == "default"))
                .unwrap_or_else(|| ModelSpec {
                    id: "default".into(),
                    label: "默认模型".into(),
                    ..Default::default()
                });
            models.push(automatic);
        }
        Self::new(models, selected)
    }

    fn new(mut models: Vec<ModelSpec>, value: &str) -> Self {
        let selected = models
            .iter()
            .position(|m| m.id == value)
            .unwrap_or_else(|| {
                models.push(ModelSpec {
                    id: value.into(),
                    label: value.into(),
                    ..Default::default()
                });
                models.len() - 1
            });
        let marked = models.iter().any(|m| m.older);
        let (mut main, more): (Vec<_>, _) =
            (0..models.len()).partition(|&i| if marked { !models[i].older } else { i < 4 });
        if !main.contains(&selected) {
            main.push(selected);
        }
        Self {
            models,
            main,
            more,
            selected,
        }
    }

    pub fn matches(&self, query: &str) -> Vec<usize> {
        let query = query.trim().to_lowercase();
        self.more
            .iter()
            .copied()
            .filter(|&i| {
                let m = &self.models[i];
                [&m.label, &m.id, &m.description]
                    .iter()
                    .any(|s| s.to_lowercase().contains(&query))
            })
            .collect()
    }
}

pub(super) fn name(model: &ModelSpec) -> &str {
    let full = if model.label.trim().is_empty() {
        &model.id
    } else {
        &model.label
    };
    full.rsplit('/')
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or(full)
}

pub(super) fn levels(model: &ModelSpec) -> Vec<ReasoningLevel> {
    let mut levels = Vec::new();
    for level in model.reasoning.iter().filter_map(|s| reasoning(s)) {
        if level != ReasoningLevel::Default && !levels.contains(&level) {
            levels.push(level);
        }
    }
    levels
}

pub(super) fn effective(model: &ModelSpec, current: ReasoningLevel) -> ReasoningLevel {
    if current == ReasoningLevel::Default {
        model
            .default_reasoning
            .as_deref()
            .and_then(reasoning)
            .filter(|l| levels(model).contains(l))
            .unwrap_or(current)
    } else {
        current
    }
}

pub(super) fn compatible(model: &ModelSpec, current: ReasoningLevel) -> ReasoningLevel {
    if levels(model).contains(&current) {
        current
    } else {
        ReasoningLevel::Default
    }
}

pub(super) fn next_effort(model: &ModelSpec, current: ReasoningLevel) -> Option<ReasoningLevel> {
    let choices = levels(model);
    if choices.is_empty() {
        return None;
    }
    let current = effective(model, current);
    let next = choices
        .iter()
        .position(|l| *l == current)
        .map_or(0, |i| (i + 1) % choices.len());
    Some(choices[next])
}

#[cfg(test)]
pub(super) fn rating(model: &ModelSpec, older: bool) -> Option<[u8; 3]> {
    let text = format!("{} {}", model.id, model.label).to_ascii_lowercase();
    let words = text
        .split(|c: char| !c.is_ascii_alphanumeric())
        .collect::<Vec<_>>();
    let mut score: [u8; 3] = if text.contains("fable") {
        [1, 5, 5]
    } else if text.contains("opus") {
        [2, 5, 4]
    } else if text.contains("sonnet") {
        [4, 4, 3]
    } else if text.contains("haiku") {
        [5, 3, 1]
    } else if words.contains(&"sol") {
        [2, 5, 4]
    } else if text.contains("astra") {
        [1, 5, 5]
    } else if text.contains("terra") {
        [3, 4, 3]
    } else if text.contains("luna") {
        [5, 3, 2]
    } else if text.contains("nano") {
        [5, 2, 1]
    } else if text.contains("mini") {
        [5, 3, 1]
    } else if text.contains("codex")
        || text.match_indices("gpt").any(|(i, _)| {
            text[i + 3..]
                .trim_start_matches('-')
                .starts_with(|c: char| c.is_ascii_digit())
        })
    {
        [3, 4, 3]
    } else {
        return None;
    };
    if older {
        score[1] = score[1].saturating_sub(1).max(1);
    }
    if words.contains(&"1m") {
        score[2] = (score[2] + 1).min(5);
    }
    Some(score)
}

#[cfg(test)]
mod tests {
    use super::{
        Catalog, ModelSpec, ReasoningLevel, compatible, effective, name, next_effort, rating,
    };
    fn model(id: &str) -> ModelSpec {
        ModelSpec {
            id: id.into(),
            label: id.into(),
            ..Default::default()
        }
    }
    #[test]
    fn search_and_number_rows_keep_selection_in_view() {
        let mut entries = (0..8)
            .map(|i| model(&format!("p/m{i}")))
            .collect::<Vec<_>>();
        entries[6].description = "Long context".into();
        let c = Catalog::new(entries.clone(), "p/m6");
        assert_eq!(c.main, [0, 1, 2, 3, 6]);
        assert_eq!(c.matches(" CONTEXT "), [6]);
        assert_eq!(c.matches("p/m7"), [7]);
        entries[2].older = true;
        let c = Catalog::new(entries, "saved-custom");
        assert_eq!(c.more, [2]);
        assert_eq!(c.main.last(), Some(&c.selected));
        assert_eq!(name(&c.models[7]), "m7");
        assert_eq!(c.models[c.selected].id, "saved-custom");
    }
    #[test]
    fn effort_cycles_from_reported_default_and_model_switch_keeps_only_supported_overrides() {
        let mut m = model("other");
        m.reasoning = vec!["minimal".into(), "high".into()];
        m.default_reasoning = Some("high".into());
        use ReasoningLevel::{Default, High, Minimal, Ultra};
        assert_eq!(effective(&m, Default), High);
        assert_eq!(next_effort(&m, Default), Some(Minimal));
        assert_eq!(compatible(&m, High), High);
        assert_eq!(compatible(&m, Ultra), Default);
        assert_eq!(next_effort(&model("empty"), Default), None);
    }
    #[test]
    fn unknown_families_stay_unscored() {
        assert_eq!(rating(&model("my/consolation"), false), None);
        assert_eq!(rating(&model("p/gpt-6.2-sol [1m]"), true), Some([2, 4, 5]));
    }
}
