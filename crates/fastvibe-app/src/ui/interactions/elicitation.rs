//! MCP form and web requests share a native card across drivers.
use super::*;
use gpui_kit::base::SelectableText;
use gpui_kit::component::FocusableExt;
use gpui_kit::component::{
    Selectable,
    checkbox::Checkbox,
    date_picker::{DatePicker, DatePickerEvent, DatePickerState},
    switch::Switch,
};
use serde_json::Value;

type FormKey = (Uuid, String);

/// Kettu uses the registrable domain under the ICANN suffix. Private hosting
/// suffixes (e.g. github.io) are sites themselves. IP literals keep their host.
pub(super) fn site_name(url: &url::Url) -> Option<&str> {
    let host = url.host_str()?;
    if !matches!(url.host(), Some(url::Host::Domain(_))) {
        return Some(host);
    }
    let mut name = host.trim_end_matches('.');
    let mut child = host;
    while psl::suffix(name.as_bytes()).is_some_and(|s| s.typ() == Some(psl::Type::Private)) {
        let Some((_, parent)) = name.split_once('.') else {
            break;
        };
        child = name;
        name = parent;
    }
    Some(psl::domain_str(name).unwrap_or(child))
}

#[derive(Default)]
pub(super) struct FieldDrafts {
    values: HashMap<String, Value>,
    dates: HashMap<String, Entity<DatePickerState>>,
    pub(super) attempted: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Control {
    Text,
    Date,
    Switch,
    Select,
    Checkboxes,
}

fn control(f: &FormField) -> Control {
    if !f.choices.is_empty() {
        Control::Select
    } else if f.choice_items().is_some() {
        Control::Checkboxes
    } else if f.kind == FieldKind::Boolean {
        Control::Switch
    } else if f.kind == FieldKind::String && f.format.as_deref() == Some("date") {
        Control::Date
    } else {
        Control::Text
    }
}
pub(super) fn text_control(f: &FormField) -> bool {
    control(f) == Control::Text
}

impl InteractionForm {
    pub(super) fn prepare_fields(
        &mut self,
        key: &FormKey,
        fields: &[FormField],
        w: &mut Window,
        cx: &mut Context<App>,
    ) {
        for f in fields {
            let initial = f
                .default
                .as_ref()
                .filter(|v| f.validate_input(Some(v)).is_ok())
                .cloned();
            match control(f) {
                Control::Date => {
                    let default = initial
                        .as_ref()
                        .and_then(Value::as_str)
                        .and_then(|s| chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d").ok());
                    let picker = cx.new(|cx| {
                        let mut picker = DatePickerState::new(w, cx).date_format("%Y-%m-%d");
                        if let Some(day) = default {
                            picker.set_date(day, w, cx);
                        }
                        picker
                    });
                    let key = key.clone();
                    self._subscriptions.push(cx.subscribe(
                        &picker,
                        move |app, _, _: &DatePickerEvent, cx| {
                            app.form_edited(&key, cx);
                        },
                    ));
                    self.fields.dates.insert(f.id.clone(), picker);
                }
                Control::Switch => {
                    self.fields
                        .values
                        .insert(f.id.clone(), initial.unwrap_or(Value::Bool(false)));
                }
                Control::Select | Control::Checkboxes => {
                    if let Some(value) = initial {
                        self.fields.values.insert(f.id.clone(), value);
                    }
                }
                Control::Text => {}
            }
        }
    }

    fn field_value(&self, f: &FormField, cx: &gpui_kit::App) -> anyhow::Result<Option<Value>> {
        let value = match control(f) {
            Control::Text => {
                let text = self
                    .inputs
                    .get(&f.id)
                    .map(|i| i.read(cx).value())
                    .unwrap_or_default();
                if text.is_empty() {
                    None
                } else {
                    Some(fastvibe_app::presentation::parse_form_value(f, &text)?)
                }
            }
            Control::Date => self
                .fields
                .dates
                .get(&f.id)
                .and_then(|p| p.read(cx).date_time().start())
                .map(|d| Value::String(d.date().to_string())),
            _ => self
                .fields
                .values
                .get(&f.id)
                .filter(|v| !v.as_array().is_some_and(Vec::is_empty))
                .cloned(),
        };
        f.validate_input(value.as_ref())?;
        Ok(value)
    }

    pub(super) fn values(
        &self,
        fields: &[FormField],
        cx: &gpui_kit::App,
    ) -> anyhow::Result<BTreeMap<String, Value>> {
        let mut data = BTreeMap::new();
        for f in fields {
            if let Some(value) = self.field_value(f, cx)? {
                data.insert(f.id.clone(), value);
            }
        }
        Ok(data)
    }
}

#[derive(Clone)]
struct Target {
    form: FormKey,
    field: String,
    owner: WeakEntity<App>,
}
impl Target {
    fn edit(&self, cx: &mut gpui_kit::App, change: impl FnOnce(&mut Value)) {
        let _ = self.owner.update(cx, |app, cx| {
            let Some(form) = app.forms.get_mut(&self.form) else {
                return;
            };
            change(
                form.fields
                    .values
                    .entry(self.field.clone())
                    .or_insert(Value::Null),
            );
            app.form_edited(&self.form, cx);
        });
    }
}

fn choices(
    field: &FormField,
    id: &str,
    selected: Option<&Value>,
    disabled: bool,
    target: Target,
    cx: &Context<App>,
) -> AnyElement {
    if field.choices.len() <= 5 {
        let segments = field.choices.iter().enumerate().map(|(i, v)| {
            let target = target.clone();
            let value = v.clone();
            Button::new(SharedString::from(format!("{id}-choice-{i}")))
                .focus_ring(false)
                .ghost()
                .small()
                .h(px(28.))
                .rounded(px(6.))
                .px(px(8.))
                .selected(Some(v) == selected)
                .label(field.choice_label(i))
                .disabled(disabled)
                .on_click(move |_, _, cx| target.edit(cx, |v| *v = value.clone()))
        });
        return div()
            .flex()
            .flex_wrap()
            .items_center()
            .rounded(px(8.))
            .p(px(2.))
            .bg(cx.theme().secondary)
            .children(segments)
            .into_any_element();
    }
    let options: Vec<_> = field
        .choices
        .iter()
        .enumerate()
        .map(|(i, v)| (field.choice_label(i), v.clone(), Some(v) == selected))
        .collect();
    let label = options
        .iter()
        .find(|(_, _, set)| *set)
        .map(|(label, _, _)| label.to_owned())
        .unwrap_or_else(|| "请选择".into());
    Button::new(SharedString::from(format!("{id}-choices")))
        .focus_ring(false)
        .outline()
        .small()
        .h(px(34.))
        .w(px(224.))
        .max_w_full()
        .accessibility_label(format!("{} · {label}", field.label()))
        .label(label)
        .child(app_icon("icons/hugeicons/caret-down.svg").size(px(12.)))
        .disabled(disabled)
        .dropdown_menu_with_anchor(Anchor::TopLeft, move |menu, _, _| {
            options.iter().fold(menu, |menu, (name, value, set)| {
                let target = target.clone();
                let value = value.clone();
                menu.item(
                    PopupMenuItem::new(name.clone())
                        .checked(*set)
                        .on_click(move |_, _, cx| target.edit(cx, |v| *v = value.clone())),
                )
            })
        })
        .into_any_element()
}

fn field_control(
    form: &InteractionForm,
    f: &FormField,
    target: Target,
    id: &str,
    disabled: bool,
    cx: &Context<App>,
) -> AnyElement {
    let selected = form.fields.values.get(&f.id);
    match control(f) {
        Control::Switch => Switch::new(SharedString::from(id.to_owned()))
            .focus_ring(false)
            .accessibility_label(f.label().to_owned())
            .checked(selected.and_then(Value::as_bool).unwrap_or(false))
            .disabled(disabled)
            .on_click(move |checked, _, cx| target.edit(cx, |v| *v = Value::Bool(*checked)))
            .into_any_element(),
        Control::Select => choices(f, id, selected, disabled, target, cx),
        Control::Checkboxes => {
            let items = f.choice_items().unwrap();
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_x(px(16.))
                .gap_y(px(8.))
                .children(items.choices.iter().enumerate().map(|(i, value)| {
                    let target = target.clone();
                    let checked = selected
                        .and_then(Value::as_array)
                        .is_some_and(|a| a.contains(value));
                    let value = value.clone();
                    Checkbox::new(SharedString::from(format!("{id}-check-{i}")))
                        .focus_ring(false)
                        .label(items.choice_label(i))
                        .checked(checked)
                        .disabled(disabled)
                        .on_click(move |checked, _, cx| {
                            target.edit(cx, |v| {
                                let mut picks = v.as_array().cloned().unwrap_or_default();
                                if *checked && !picks.contains(&value) {
                                    picks.push(value.clone());
                                }
                                if !checked {
                                    picks.retain(|x| x != &value);
                                }
                                *v = Value::Array(picks);
                            })
                        })
                }))
                .into_any_element()
        }
        Control::Date => DatePicker::new(&form.fields.dates[&f.id])
            .w(px(224.))
            .max_w_full()
            .cleanable(!f.required)
            .placeholder("选择日期")
            .disabled(disabled)
            .into_any_element(),
        Control::Text => Input::new(&form.inputs[&f.id])
            .focus_ring(false)
            .aria_label(f.label().to_owned())
            .h(px(34.))
            .rounded(px(10.))
            .when(
                matches!(f.kind, FieldKind::Number | FieldKind::Integer),
                |i| i.w(px(160.)).max_w_full().font_features(tabular_numbers()),
            )
            .disabled(disabled)
            .into_any_element(),
    }
}

impl App {
    pub(super) fn elicitation_card(
        &self,
        card: Div,
        run: Uuid,
        request: &Rc<Interaction>,
        badge: AnyElement,
        disabled: bool,
        cx: &Context<Self>,
    ) -> Div {
        let InteractionBody::Form {
            server,
            message,
            fields,
            url,
            supported,
            ..
        } = &request.body
        else {
            return card;
        };
        let key = (run, request.id.clone());
        let form = &self.forms[&key];
        let id = format!("elicitation-{run}-{}", request.id);
        let muted = cx.theme().muted_foreground;
        let confirmation = *supported && url.is_none() && fields.is_empty();
        let header = div()
            .flex()
            .items_center()
            .gap(px(10.))
            .child(
                div()
                    .size(px(28.))
                    .rounded(crate::ui::tokens::RADIUS_MD)
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(cx.theme().secondary)
                    .child(app_icon("icons/hugeicons/plug.svg").size(crate::ui::tokens::ICON_MD)),
            )
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .text_size(px(13.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(server.clone().unwrap_or_else(|| "补充信息".into())),
            )
            .child(badge);
        let mut body = div().flex().flex_col().gap(px(12.)).min_w_0();
        let prompt = message.as_deref().unwrap_or(&request.title);
        if confirmation
            && prompt != request.title
            && !matches!(request.title.as_str(), "" | "补充信息")
        {
            body = body.child(
                div()
                    .text_size(px(14.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(SelectableText::new(
                        SharedString::from(format!("{id}-title")),
                        request.title.clone(),
                    )),
            );
        }
        if !matches!(prompt, "" | "Additional information" | "补充信息") {
            body = body.child(
                div()
                    .text_size(px(14.))
                    .font_weight(FontWeight::MEDIUM)
                    .child(SelectableText::new(
                        SharedString::from(format!("{id}-message")),
                        prompt.to_owned(),
                    )),
            );
        }
        let mut submit = if confirmation { "确认" } else { "提交" }.to_string();
        let mut usable = *supported;
        if let Some(url) = url {
            let target = fastvibe_core::harness::form_web_target(url);
            let site = target.as_ref().and_then(site_name).map(str::to_owned);
            usable &= site.is_some();
            submit = site
                .as_ref()
                .map(|s| format!("打开 {s}"))
                .unwrap_or_else(|| "打开页面".into());
            body = body
                .child(
                    div()
                        .flex()
                        .min_w_0()
                        .items_center()
                        .gap(px(12.))
                        .px(px(12.))
                        .py(px(10.))
                        .rounded(px(8.))
                        .bg(cx.theme().secondary)
                        .child(app_icon("icons/hugeicons/globe.svg").size(px(16.)))
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .when_some(site, |d, s| {
                                    d.child(
                                        div().truncate().font_weight(FontWeight::SEMIBOLD).child(s),
                                    )
                                })
                                .child(
                                    div()
                                        .truncate()
                                        .line_height(px(18.))
                                        .text_size(px(12.))
                                        .font_family(cx.theme().mono_font_family.clone())
                                        .text_color(muted)
                                        .child(SelectableText::new(
                                            SharedString::from(format!("{id}-address")),
                                            url.clone(),
                                        )),
                                ),
                        ),
                )
                .child(div().text_size(px(12.)).text_color(muted).child(if usable {
                    "将在浏览器中打开"
                } else {
                    "此链接无法打开"
                }));
        } else if usable {
            for (i, f) in fields.iter().enumerate() {
                let target = Target {
                    form: key.clone(),
                    field: f.id.clone(),
                    owner: cx.weak_entity(),
                };
                let control =
                    field_control(form, f, target, &format!("{id}-field-{i}"), disabled, cx);
                let error = form
                    .fields
                    .attempted
                    .then(|| form.field_value(f, cx).err())
                    .flatten();
                body = body.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_start()
                        .gap_x(px(16.))
                        .gap_y(px(4.))
                        .child(
                            div()
                                .w(px(132.))
                                .max_w_full()
                                .min_h(px(34.))
                                .flex()
                                .flex_col()
                                .justify_center()
                                .text_size(crate::ui::tokens::TEXT_CAPTION)
                                .font_weight(FontWeight::MEDIUM)
                                .child(f.label().to_owned())
                                .when(!f.required && f.kind != FieldKind::Boolean, |d| {
                                    d.child(
                                        div()
                                            .font_weight(FontWeight::NORMAL)
                                            .text_color(muted)
                                            .text_size(crate::ui::tokens::TEXT_CAPTION)
                                            .child("选填"),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .flex_1()
                                .flex_basis(px(148.))
                                .max_w_full()
                                .min_w_0()
                                .min_h(px(34.))
                                .flex()
                                .flex_col()
                                .justify_center()
                                .gap(px(4.))
                                .child(div().min_w_0().flex().items_center().child(control))
                                .when_some(f.description.clone(), |d, h| {
                                    d.child(div().text_size(px(12.)).text_color(muted).child(h))
                                })
                                .when(
                                    matches!(f.kind, FieldKind::Object | FieldKind::Array)
                                        && text_control(f),
                                    |d| {
                                        d.child(
                                            div()
                                                .text_size(px(12.))
                                                .text_color(muted)
                                                .child("以 JSON 格式填写"),
                                        )
                                    },
                                )
                                .when_some(error, |d, e| {
                                    d.child(
                                        div()
                                            .id(SharedString::from(format!("{id}-error-{i}")))
                                            .role(accesskit::Role::Alert)
                                            .text_size(px(12.))
                                            .text_color(cx.theme().danger)
                                            .child(e.to_string()),
                                    )
                                }),
                        ),
                );
            }
            if let Some(server) = server {
                body = body.child(
                    div()
                        .text_size(px(12.))
                        .text_color(muted)
                        .child(format!("回答将发送给 {server}")),
                );
            }
        } else {
            body = body.child(
                div()
                    .text_size(px(12.))
                    .text_color(muted)
                    .child("此请求的字段格式暂不支持。"),
            );
        }
        let accept = request.clone();
        let decline = request.clone();
        let cancel = request.clone();
        let actions = div()
            .flex()
            .flex_wrap()
            .justify_end()
            .gap(px(8.))
            .when(confirmation, |row| {
                row.child(
                    Button::new(SharedString::from(format!("{id}-cancel")))
                        .focus_ring(false)
                        .small()
                        .ghost()
                        .disabled(disabled)
                        .label("取消")
                        .on_click(cx.listener(move |app, _, w, cx| {
                            app.send_response(run, &cancel, InteractionResponse::Cancel, w, cx)
                        })),
                )
            })
            .child(
                Button::new(SharedString::from(format!("{id}-decline")))
                    .focus_ring(false)
                    .small()
                    .outline()
                    .disabled(disabled)
                    .label("拒绝")
                    .child(div().text_size(px(10.)).opacity(0.7).child("Esc"))
                    .on_click(cx.listener(move |app, _, w, cx| {
                        app.send_response(
                            run,
                            &decline,
                            InteractionResponse::Choice("decline".into()),
                            w,
                            cx,
                        )
                    })),
            )
            .child(
                Button::new(SharedString::from(format!("{id}-submit")))
                    .focus_ring(false)
                    .small()
                    .primary()
                    .disabled(disabled || !usable)
                    .label(submit)
                    .child(div().text_size(px(10.)).opacity(0.7).child(
                        if cfg!(target_os = "macos") {
                            "⌘↵"
                        } else {
                            "Ctrl+↵"
                        },
                    ))
                    .on_click(
                        cx.listener(move |app, _, w, cx| app.submit_form(run, &accept, w, cx)),
                    ),
            );
        let request = request.clone();
        card.capture_key_down(cx.listener(move |app, event: &KeyDownEvent, w, cx| {
            if event.is_held || w.has_active_dialog(cx) {
                return;
            }
            let stack = w.context_stack();
            if stack
                .iter()
                .any(|c| c.contains("DatePicker") || c.contains("PopupMenu"))
            {
                return;
            }
            let k = &event.keystroke;
            if k.key == "escape"
                && !k.modifiers.modified()
                && stack.iter().any(|c| c.contains("Input"))
            {
                if let Some(form) = app.forms.get(&(run, request.id.clone())) {
                    form.focus.focus(w, cx);
                }
            } else if k.key == "enter"
                && (k.modifiers.platform || k.modifiers.control)
                && !k.modifiers.alt
                && !k.modifiers.shift
            {
                if app.can_answer(run, &request) {
                    app.submit_form(run, &request, w, cx);
                }
            } else {
                return;
            }
            w.prevent_default();
            cx.stop_propagation();
        }))
        .child(header)
        .child(body)
        .child(actions)
    }
}
