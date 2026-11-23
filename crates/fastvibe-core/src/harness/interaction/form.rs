use super::*;

pub(super) fn representable_properties(schema: &Value) -> bool {
    schema.get("properties").is_none_or(|properties| {
        properties.as_object().is_some_and(|fields| {
            fields.len() <= 100
                && fields
                    .keys()
                    .all(|key| !key.is_empty() && key.encode_utf16().count() <= 200)
        })
    })
}
pub(super) fn schema_has_complex_rules(v: &Value) -> bool {
    v.get("oneOf").is_some() || v.get("anyOf").is_some() || other_rules(v)
}
fn other_rules(v: &Value) -> bool {
    ["allOf", "not", "$ref", "pattern", "dependentRequired"]
        .iter()
        .any(|k| v.get(k).is_some())
}
pub(super) fn supported_field(f: &FormField) -> bool {
    f.kind != FieldKind::Unsupported
        && (f.kind != FieldKind::Array || f.items.is_some())
        && f.fields.iter().all(supported_field)
        && f.items.as_ref().is_none_or(|i| supported_field(i))
}
pub(super) fn form_fields(v: &Value) -> Vec<FormField> {
    if !representable_properties(v) {
        return Vec::new();
    }
    v["properties"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(id, f)| {
            form_field(
                id,
                f,
                v["required"]
                    .as_array()
                    .is_some_and(|a| a.iter().any(|x| x == id)),
                false,
            )
        })
        .collect()
}
// MCP represents named choices as string constants. Other schema alternatives
// still require a dedicated handler and must not become unrestricted text.
fn named_choices(branches: &Value) -> Option<(Vec<Value>, Vec<String>)> {
    let branches = branches.as_array().filter(|v| !v.is_empty())?;
    let mut values = Vec::new();
    let mut labels = Vec::new();
    for branch in branches {
        let value = branch["const"].as_str()?;
        if !branch
            .as_object()?
            .keys()
            .all(|k| matches!(k.as_str(), "const" | "title" | "description" | "type"))
            || branch.get("type").is_some_and(|t| t != "string")
            || values.contains(&branch["const"])
        {
            return None;
        }
        values.push(branch["const"].clone());
        labels.push(
            branch["title"]
                .as_str()
                .filter(|s| !s.is_empty())
                .unwrap_or(value)
                .to_owned(),
        );
    }
    Some((values, labels))
}

fn form_field(id: &str, v: &Value, required: bool, is_item: bool) -> FormField {
    let alternatives = if is_item { "anyOf" } else { "oneOf" };
    let named = named_choices(&v[alternatives]);
    let from_enum = v["enum"].as_array();
    let string_enum =
        from_enum.is_some_and(|items| !items.is_empty() && items.iter().all(Value::is_string));
    let mut kind = match v["type"].as_str() {
        Some("string") => FieldKind::String,
        None if named.is_some() || (is_item && string_enum) => FieldKind::String,
        Some("number") => FieldKind::Number,
        Some("integer") => FieldKind::Integer,
        Some("boolean") => FieldKind::Boolean,
        Some("object") => FieldKind::Object,
        Some("array") => FieldKind::Array,
        _ => FieldKind::Unsupported,
    };
    let (choices, choice_labels) = if let Some((values, labels)) = named {
        if kind != FieldKind::String
            || v.get("enum").is_some()
            || other_rules(v)
            || (v.get("oneOf").is_some() && v.get("anyOf").is_some())
        {
            kind = FieldKind::Unsupported;
        }
        (values, labels)
    } else {
        if schema_has_complex_rules(v)
            || v.get("enum")
                .is_some_and(|a| a.as_array().is_none_or(Vec::is_empty))
        {
            kind = FieldKind::Unsupported;
        }
        let labels = v["enumNames"]
            .as_array()
            .filter(|names| Some(names.len()) == from_enum.map(Vec::len))
            .map(|names| {
                names
                    .iter()
                    .map(|v| v.as_str().unwrap_or_default().to_owned())
                    .collect()
            })
            .unwrap_or_default();
        (from_enum.cloned().unwrap_or_default(), labels)
    };
    let format = string(&v["format"]);
    if kind == FieldKind::Object && !representable_properties(v) {
        kind = FieldKind::Unsupported;
    }
    if kind == FieldKind::String
        && choices.is_empty()
        && v.get("format").is_some()
        && !matches!(
            format.as_deref(),
            Some("email" | "uri" | "date" | "date-time")
        )
    {
        kind = FieldKind::Unsupported;
    }
    FormField {
        id: id.into(),
        title: string(&v["title"]),
        description: string(&v["description"]),
        kind,
        required,
        secret: ["writeOnly", "isSecret", "x-secret", "secret"]
            .iter()
            .any(|key| v[key].as_bool() == Some(true))
            || format.as_deref() == Some("password"),
        choices,
        choice_labels,
        format,
        unique_items: v["uniqueItems"].as_bool().unwrap_or(false),
        default: v.get("default").cloned(),
        fields: form_fields(v),
        items: v
            .get("items")
            .map(|i| Box::new(form_field("item", i, true, true))),
        minimum: v["minimum"].as_f64(),
        maximum: v["maximum"].as_f64(),
        min_length: v["minLength"].as_u64().or(v["minItems"].as_u64()),
        max_length: v["maxLength"].as_u64().or(v["maxItems"].as_u64()),
    }
}
pub(super) fn validate_form(fields: &[FormField], data: &BTreeMap<String, Value>) -> Result<()> {
    anyhow::ensure!(
        data.keys().all(|k| fields.iter().any(|f| &f.id == k)),
        "Unknown form field"
    );
    for f in fields {
        f.validate_input(data.get(&f.id))?;
    }
    Ok(())
}

impl FormField {
    pub fn label(&self) -> &str {
        self.title
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(&self.id)
    }

    pub fn choice_label(&self, index: usize) -> String {
        if let Some(label) = self.choice_labels.get(index).filter(|s| !s.is_empty()) {
            return label.clone();
        }
        self.choices
            .get(index)
            .map(|v| {
                v.as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| v.to_string())
            })
            .unwrap_or_default()
    }

    pub fn choice_items(&self) -> Option<&FormField> {
        self.items
            .as_deref()
            .filter(|item| self.kind == FieldKind::Array && !item.choices.is_empty())
    }

    pub fn has_private_input(&self) -> bool {
        self.secret
            || self.fields.iter().any(Self::has_private_input)
            || self.items.as_deref().is_some_and(Self::has_private_input)
    }

    /// Store the labels seen by the user. Structured JSON editors and private
    /// inputs record only the fact that the field was filled.
    pub(super) fn recorded_answer(&self, value: &Value) -> AnswerRecord {
        if self.has_private_input() {
            return AnswerRecord::Private;
        }
        let label = |field: &Self, value: &Value| {
            field
                .choices
                .iter()
                .position(|c| c == value)
                .map(|i| field.choice_label(i))
        };
        let values = if let Some(item) = self.choice_items() {
            value
                .as_array()
                .and_then(|a| a.iter().map(|v| label(item, v)).collect())
        } else if !self.choices.is_empty() && !value.is_object() && !value.is_array() {
            label(self, value).map(|text| vec![text])
        } else {
            match value {
                Value::String(text) => Some(vec![text.clone()]),
                Value::Number(n) => Some(vec![n.to_string()]),
                Value::Bool(on) => Some(vec![if *on { "是" } else { "否" }.into()]),
                _ => None,
            }
        };
        values.map_or(AnswerRecord::Private, AnswerRecord::Visible)
    }

    pub fn validate_input(&self, input: Option<&Value>) -> Result<()> {
        let Some(v) = input else {
            anyhow::ensure!(!self.required, "请填写{}", self.label());
            return Ok(());
        };
        if self.required
            && self.choices.is_empty()
            && (v.as_str() == Some("")
                || (self.choice_items().is_some() && v.as_array().is_some_and(Vec::is_empty)))
        {
            anyhow::bail!("请填写{}", self.label());
        }
        validate_field(self, v)
    }
}

pub fn form_web_url(value: &str) -> Option<String> {
    form_web_target(value).map(Into::into)
}

pub fn form_web_target(value: &str) -> Option<url::Url> {
    let url = url::Url::parse(value).ok()?;
    (matches!(url.scheme(), "http" | "https")
        && url.host_str().is_some()
        && url.username().is_empty()
        && url.password().is_none())
    .then_some(url)
}

fn format_valid(format: &str, text: &str) -> bool {
    match format {
        "email" => text.split_once('@').is_some_and(|(user, host)| {
            !user.is_empty()
                && !host.is_empty()
                && !host.contains('@')
                && !text.chars().any(char::is_whitespace)
        }),
        "uri" => url::Url::parse(text)
            .is_ok_and(|u| matches!(u.scheme(), "http" | "https") && u.host_str().is_some()),
        "date" => {
            text.len() == 10
                && text.as_bytes()[4] == b'-'
                && text.as_bytes()[7] == b'-'
                && chrono::NaiveDate::parse_from_str(text, "%Y-%m-%d").is_ok()
        }
        "date-time" => {
            if !text
                .get(10..11)
                .is_some_and(|c| c.eq_ignore_ascii_case("T"))
            {
                return false;
            }
            let parsed = if text
                .get(16..17)
                .is_some_and(|c| matches!(c, "Z" | "z" | "+" | "-"))
            {
                chrono::DateTime::parse_from_rfc3339(&format!("{}:00{}", &text[..16], &text[16..]))
            } else {
                chrono::DateTime::parse_from_rfc3339(text)
            };
            parsed.is_ok_and(|dt| dt.timestamp_subsec_nanos() < 1_000_000_000)
        }
        _ => false,
    }
}
fn validate_field(f: &FormField, v: &Value) -> Result<()> {
    let valid = match f.kind {
        FieldKind::String => v.is_string(),
        FieldKind::Number => v.is_number(),
        FieldKind::Integer => v.is_i64() || v.is_u64(),
        FieldKind::Boolean => v.is_boolean(),
        FieldKind::Object => v.is_object(),
        FieldKind::Array => v.is_array(),
        FieldKind::Unsupported => false,
    };
    anyhow::ensure!(valid, "{}的类型不正确", f.label());
    anyhow::ensure!(
        f.choices.is_empty() || f.choices.contains(v),
        "请选择{}的有效选项",
        f.label()
    );
    if f.choices.is_empty()
        && let (Some(text), Some(format)) = (v.as_str(), f.format.as_deref())
    {
        anyhow::ensure!(
            format_valid(format, text),
            "{}的格式应为 {format}",
            f.label()
        );
    }
    if let Some(n) = v.as_f64() {
        anyhow::ensure!(
            f.minimum.is_none_or(|x| n >= x) && f.maximum.is_none_or(|x| n <= x),
            "{}超出数值范围",
            f.label()
        );
    }
    if let Some(n) = v
        .as_str()
        .map(|s| s.chars().count())
        .or_else(|| v.as_array().map(Vec::len))
    {
        anyhow::ensure!(
            f.min_length.is_none_or(|x| n as u64 >= x)
                && f.max_length.is_none_or(|x| n as u64 <= x),
            "{}的长度或选项数量超出范围",
            f.label()
        );
    }
    if let Some(o) = v.as_object() {
        validate_form(
            &f.fields,
            &o.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
        )?;
    }
    if let Some(a) = v.as_array() {
        let item = f.items.as_ref().context("Array item schema unavailable")?;
        if f.unique_items || f.choice_items().is_some() {
            anyhow::ensure!(
                !a.iter().enumerate().any(|(i, v)| a[..i].contains(v)),
                "{}含有重复选项",
                f.label()
            );
        }
        for v in a {
            validate_field(item, v)?;
        }
    }
    Ok(())
}
