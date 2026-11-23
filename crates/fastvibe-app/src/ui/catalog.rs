//! Catalog actions and schema-driven harness configuration.
use super::*;
use fastvibe_core::{ConfigOptionKind, ConfigValue};
use gpui_kit::component::FocusableExt;
use std::collections::BTreeMap;

impl App {
    pub(super) fn model_options(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.controller.active().cloned() else {
            return;
        };
        let catalogs = self.controller.catalogs();
        let Some(model) = catalogs
            .get(&session.harness)
            .and_then(|models| models.iter().find(|m| m.id == session.model))
        else {
            return;
        };
        let fields = model.config_options.clone();
        let inputs: BTreeMap<_, _> = fields
            .iter()
            .map(|field| {
                let value = session
                    .config
                    .get(&field.id)
                    .or(field.default.as_ref())
                    .map(|v| match v {
                        ConfigValue::String(s) => s.clone(),
                        ConfigValue::Bool(b) => b.to_string(),
                        ConfigValue::Number(n) => n.to_string(),
                        ConfigValue::Null => String::new(),
                    })
                    .unwrap_or_default();
                (
                    field.id.clone(),
                    cx.new(|cx| InputState::new(window, cx).default_value(value)),
                )
            })
            .collect();
        let weak = cx.entity().downgrade();
        window.open_dialog(cx, move |dialog, _, _| {
            let mut content = div().flex().flex_col().gap_3();
            for (i, field) in fields.iter().enumerate() {
                let input = &inputs[&field.id];
                content = content.child(div().child(field.label.clone()));
                if field.kind == ConfigOptionKind::Select || field.kind == ConfigOptionKind::Boolean
                {
                    let options = if field.kind == ConfigOptionKind::Boolean {
                        vec![
                            ("true".to_string(), "开启".to_string()),
                            ("false".into(), "关闭".into()),
                        ]
                    } else {
                        field
                            .options
                            .iter()
                            .map(|o| (o.value.clone(), o.label.clone()))
                            .collect()
                    };
                    let mut row = div().flex().flex_wrap().gap_1();
                    for (j, (value, label)) in options.into_iter().enumerate() {
                        let input = input.clone();
                        row = row.child(
                            Button::new(SharedString::from(format!("option-{i}-{j}")))
                                .focus_ring(false)
                                .ghost()
                                .small()
                                .label(label)
                                .on_click(move |_, window, cx| {
                                    input.update(cx, |s, cx| s.set_value(value.clone(), window, cx))
                                }),
                        );
                    }
                    content = content.child(row);
                }
                content = content.child(Input::new(input).focus_ring(false));
            }
            let inputs = inputs.clone();
            let fields = fields.clone();
            let weak = weak.clone();
            dialog.title("模型选项").child(content).footer(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        Button::new("options-cancel")
                            .focus_ring(false)
                            .label("取消")
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("options-save")
                            .focus_ring(false)
                            .primary()
                            .label("保存")
                            .on_click(move |_, window, cx| {
                                let values = fields
                                    .iter()
                                    .map(|field| {
                                        let text = inputs[&field.id].read(cx).value().to_string();
                                        let value = match field.kind {
                                            ConfigOptionKind::Select | ConfigOptionKind::Text => {
                                                Ok(ConfigValue::String(text))
                                            }
                                            ConfigOptionKind::Boolean => text
                                                .parse::<bool>()
                                                .map(ConfigValue::Bool)
                                                .map_err(|_| {
                                                    anyhow::anyhow!(
                                                        "{}：请选择开启或关闭",
                                                        field.label
                                                    )
                                                }),
                                            ConfigOptionKind::Number => text
                                                .parse::<i64>()
                                                .map(ConfigValue::Number)
                                                .map_err(|_| {
                                                    anyhow::anyhow!("{}：请输入整数", field.label)
                                                }),
                                        }?;
                                        Ok((field.id.clone(), value))
                                    })
                                    .collect::<anyhow::Result<BTreeMap<_, _>>>();
                                let _ = weak.update(cx, |this, cx| {
                                    match values.and_then(|values| {
                                        this.controller.configure(session.id, values)
                                    }) {
                                        Ok(()) => {
                                            window.close_dialog(cx);
                                            this.catalog_changed(window, cx);
                                            cx.notify();
                                        }
                                        Err(e) => this.report(e, window, cx),
                                    }
                                });
                            }),
                    ),
            )
        });
    }
}
