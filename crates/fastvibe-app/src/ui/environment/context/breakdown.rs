use super::*;
use fastvibe_app::controller::CONTEXT_REFRESH_MS;
use fastvibe_core::harness::context::{ContextCategory, ContextPart, ContextReport};
use fastvibe_core::repository::{ContextKey, ContextSnapshot};
use gpui_kit::component::FocusableExt;

const UNCATEGORIZED: &str = "未分类用量";

#[derive(Default)]
pub(super) struct Breakdown {
    key: Option<ContextKey>,
    refresh_due: bool,
    task: Option<Task<()>>,
    error: Option<String>,
    expanded: Option<String>,
    focused: Option<String>,
    focus: HashMap<String, CategoryFocus>,
}

struct CategoryFocus {
    handle: FocusHandle,
    _focus: Subscription,
    _blur: Subscription,
}

/// One report supplies the figure, cell assignments and capacity caption.
pub(super) struct Measured<'a> {
    pub report: &'a ContextReport,
    pub used: u64,
    rows: Vec<usize>,
    uncategorized: u64,
    reserved: u64,
}

impl<'a> Measured<'a> {
    pub fn new(report: &'a ContextReport) -> Option<Self> {
        if report.window == 0 {
            return None;
        }
        let mut rows = Vec::new();
        let mut categorized = 0u64;
        let mut reserved = 0u64;
        for (i, part) in report.parts.iter().enumerate() {
            let Some(tokens) = part.tokens else { continue };
            match part.category() {
                ContextCategory::Free => continue,
                ContextCategory::AutoCompact => reserved = reserved.saturating_add(tokens),
                _ => categorized = categorized.saturating_add(tokens),
            }
            rows.push(i);
        }
        if rows.is_empty() {
            return None;
        }
        rows.sort_by_key(|&i| report.parts[i].category());
        let used = report.used.max(categorized);
        Some(Self {
            report,
            used,
            rows,
            uncategorized: used - categorized,
            reserved,
        })
    }

    fn free(&self) -> u64 {
        self.report
            .window
            .saturating_sub(self.used)
            .saturating_sub(self.reserved)
    }

    fn segments(&self) -> impl Iterator<Item = (Part, u64)> + '_ {
        let (sources, reserved) = self.rows.split_at(self.rows.partition_point(|&index| {
            self.report.parts[index].category() != ContextCategory::AutoCompact
        }));
        let measured = |&index: &usize| {
            (
                Part::Category(index),
                self.report.parts[index].tokens.unwrap_or_default(),
            )
        };
        sources
            .iter()
            .map(measured)
            .chain([(Part::Used, self.uncategorized)])
            .chain(reserved.iter().map(measured))
    }
}

impl ContextPanel {
    pub(super) fn update_report(&mut self, owner: &Entity<App>, cx: &mut Context<Self>) {
        let controller = &owner.read(cx).controller;
        let next = controller.context_key();
        if self.breakdown.key == next && !self.breakdown.refresh_due {
            return;
        }
        let changed_source =
            self.breakdown.key.as_ref().map(|k| &k.source) != next.as_ref().map(|k| &k.source);
        if changed_source {
            self.breakdown.expanded = None;
            self.breakdown.focused = None;
            self.breakdown.focus.clear();
            self.hot = None;
        } else if self.breakdown.task.is_some() && self.breakdown.key == next {
            return;
        }
        self.breakdown.task = None;
        self.breakdown.error = None;
        self.breakdown.key = next.clone();
        let forced = std::mem::take(&mut self.breakdown.refresh_due);
        let Some(key) = next.filter(|key| !key.live) else {
            return;
        };
        let requested_ms = now_ms();
        if !forced
            && controller.measured_context().is_some_and(|snapshot| {
                snapshot.key.same_request(&key)
                    && requested_ms.saturating_sub(snapshot.requested_ms) < CONTEXT_REFRESH_MS
            })
        {
            return;
        }
        let sequence = controller.view.as_ref().unwrap().cursor.sequence;
        let read = match controller.read_context(&key) {
            Ok(read) => read,
            Err(e) => {
                self.breakdown.error = Some(e.to_string());
                return;
            }
        };
        let app = owner.downgrade();
        self.breakdown.task = Some(cx.spawn(async move |weak, cx| {
            let result = read
                .recv()
                .await
                .unwrap_or_else(|_| Err("读取期间会话已关闭".into()));
            let _ = weak.update(cx, |panel, cx| {
                if panel.breakdown.key.as_ref() != Some(&key) {
                    return;
                }
                let result = result.map_err(anyhow::Error::msg).and_then(|report| {
                    app.update(cx, |app, cx| {
                        app.controller.store_context(ContextSnapshot {
                            key: key.clone(),
                            requested_ms,
                            sequence,
                            report,
                        })?;
                        cx.notify();
                        anyhow::Ok(())
                    })?
                });
                panel.breakdown.error = result.err().map(|e| e.to_string());
                panel.breakdown.task = None;
                cx.notify();
            });
        }));
    }

    pub(super) fn update_category_focus(
        &mut self,
        owner: &Entity<App>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let names: HashSet<_> = owner
            .read(cx)
            .controller
            .measured_context()
            .into_iter()
            .flat_map(|snapshot| &snapshot.report.parts)
            .filter(|part| !part.items.is_empty() && part.category() != ContextCategory::Free)
            .map(|part| part.name.clone())
            .collect();
        self.breakdown.focus.retain(|name, _| names.contains(name));
        if self
            .breakdown
            .focused
            .as_ref()
            .is_some_and(|name| !names.contains(name))
        {
            self.breakdown.focused = None;
        }
        for name in names {
            self.breakdown.focus.entry(name.clone()).or_insert_with(|| {
                let focus = cx.focus_handle();
                let incoming = name.clone();
                let on_focus = cx.on_focus_in(&focus, w, move |panel, _, cx| {
                    panel.breakdown.focused = Some(incoming.clone());
                    panel.hot = None;
                    cx.notify();
                });
                let on_blur = cx.on_focus_out(&focus, w, move |panel, _, _, cx| {
                    if panel.breakdown.focused.as_ref() == Some(&name) {
                        panel.breakdown.focused = None;
                        cx.notify();
                    }
                });
                CategoryFocus {
                    handle: focus,
                    _focus: on_focus,
                    _blur: on_blur,
                }
            });
        }
    }

    pub(super) fn report_refreshing(&self) -> bool {
        self.breakdown.task.is_some()
    }

    pub(super) fn report_status(
        &self,
        has_report: bool,
        live: bool,
        live_pending: bool,
        live_error: Option<&str>,
        cx: &Context<Self>,
    ) -> Option<Div> {
        let muted = cx.theme().muted_foreground;
        let status = div()
            .flex()
            .gap(px(6.))
            .items_center()
            .text_color(muted)
            .mt(px(4.));
        let pending = live_pending || self.breakdown.task.is_some();
        let error = if live {
            live_error
        } else {
            self.breakdown.error.as_deref()
        };
        if let Some(error) = error {
            let label = if has_report {
                "更新失败，显示上次的明细"
            } else {
                "无法读取上下文明细"
            };
            return Some(
                status
                    .child(div().id("context-error").flex_1().child(label).tooltip({
                        let error = error.to_owned();
                        move |_, cx| cx.new(|_| Tooltip::new(error.clone())).into()
                    }))
                    .child(
                        Button::new("retry-context-report")
                            .focus_ring(false)
                            .ghost()
                            .xsmall()
                            .disabled(pending)
                            .label("重试")
                            .on_click(cx.listener(move |panel, _, _, cx| {
                                if live {
                                    let _ = panel
                                        .app
                                        .update(cx, |app, _| app.controller.retry_live_context());
                                } else {
                                    panel.breakdown.refresh_due = true;
                                    cx.notify();
                                }
                            })),
                    ),
            );
        }
        (!has_report && (pending || live)).then(|| {
            let reduce_motion = cx.reduce_motion();
            div().mt(px(4.)).child(
                div()
                    .id("context-report-loading")
                    .role(accesskit::Role::Group)
                    .aria_label("正在读取上下文明细")
                    .children([0.8, 0.6, 2. / 3.].into_iter().map(|width| {
                        let line = if reduce_motion {
                            div()
                                .bg(cx.theme().skeleton)
                                .w(relative(width))
                                .h(px(12.))
                                .rounded(crate::ui::tokens::RADIUS_MD)
                                .into_any_element()
                        } else {
                            gpui_kit::component::skeleton::Skeleton::new()
                                .w(relative(width))
                                .h(px(12.))
                                .rounded(crate::ui::tokens::RADIUS_MD)
                                .into_any_element()
                        };
                        div().h(px(24.)).flex().items_center().child(line)
                    })),
            )
        })
    }

    pub(super) fn measured_rows(
        &self,
        report: &ContextReport,
        measured: Option<&Measured<'_>>,
        columns: u16,
        cx: &Context<Self>,
    ) -> Div {
        let parts = &report.parts;
        let mut column = div();
        let hot = self
            .hot
            .filter(|part| *part != Part::Used || measured.is_some_and(|m| m.uncategorized > 0))
            .or_else(|| {
                let name = self.breakdown.focused.as_ref()?;
                parts
                    .iter()
                    .position(|part| &part.name == name && part.tokens.is_some())
                    .map(Part::Category)
            });
        if let Some(measured) = measured {
            let cells = cell_owners(report.window, measured.segments());
            let colors: Vec<_> = parts.iter().map(|p| part_color(p.category(), cx)).collect();
            let detail = match hot {
                Some(Part::Category(i))
                    if let Some(p) = parts.get(i)
                        && let Some(n) = p.tokens =>
                {
                    part_caption(title(p), n, report.window)
                }
                Some(Part::Used) => {
                    part_caption(UNCATEGORIZED, measured.uncategorized, report.window)
                }
                _ => capacity_caption(measured.used, report.window, measured.free()),
            };
            column = column
                .mt(px(10.))
                .child(self.cells(cells, &colors, columns, hot, cx))
                .child(
                    div()
                        .id("context-part-list")
                        .mt(px(10.))
                        .max_h(px(9. * 26.))
                        .overflow_y_scrollbar()
                        .children(measured.segments().filter_map(|(part, count)| {
                            match part {
                                Part::Category(i) => Some(
                                    self.category_row(i, &parts[i], hot, cx).into_any_element(),
                                ),
                                Part::Used if count > 0 => Some(
                                    self.used_row(UNCATEGORIZED, count, hot, cx)
                                        .into_any_element(),
                                ),
                                _ => None,
                            }
                        })),
                )
                .child(self.caption(detail, cx));
        }
        // An itemized list without a measured category can be explored independently.
        let mut lists = parts
            .iter()
            .enumerate()
            .filter(|(_, p)| p.tokens.is_none())
            .peekable();
        if lists.peek().is_some() {
            column = column.child(
                div()
                    .mt(px(6.))
                    .id("context-unmeasured-lists")
                    .max_h(px(9. * 26.))
                    .overflow_y_scrollbar()
                    .children(lists.map(|(i, p)| self.category_row(i, p, hot, cx))),
            );
        }
        column
    }

    fn category_row(
        &self,
        index: usize,
        part: &ContextPart,
        hot: Option<Part>,
        cx: &Context<Self>,
    ) -> Div {
        let name = &part.name;
        let open = self.breakdown.expanded.as_ref() == Some(name);
        let toggle = !part.items.is_empty();
        let label = title(part);
        let inner = div()
            .flex()
            .w_full()
            .min_w_0()
            .gap(px(10.))
            .items_center()
            .child(
                div()
                    .size(px(8.))
                    .flex_shrink_0()
                    .rounded(px(2.))
                    .bg(part_color(part.category(), cx)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(2.))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_left()
                            .child(label.to_owned()),
                    )
                    .when(toggle, |row| {
                        row.child(
                            app_icon(if open {
                                "icons/hugeicons/arrow-up.svg"
                            } else {
                                "icons/hugeicons/arrow-down.svg"
                            })
                            .size(px(16.))
                            .flex_shrink_0(),
                        )
                    }),
            )
            .when_some(part.tokens, |r, n| {
                r.child(
                    div()
                        .id(("context-kind-value", index))
                        .flex_shrink_0()
                        .text_right()
                        .child(token_figure(n, false))
                        .tooltip(move |_, cx| {
                            cx.new(|_| Tooltip::new(format!("{} tokens", number(n))))
                                .into()
                        }),
                )
            });
        let measured = part.tokens.is_some();
        let wrap = div()
            .id(("context-kind-row", index))
            .when(toggle, |wrap| wrap.aria_expanded(open))
            .on_hover(cx.listener(move |panel, inside: &bool, _, cx| {
                let part = Part::Category(index);
                if *inside && measured {
                    panel.hover(Some(part), cx);
                } else if panel.hot == Some(part) {
                    panel.hover(None, cx);
                }
            }));
        let row = div()
            .rounded(px(6.))
            .when(hot == Some(Part::Category(index)), |s| {
                s.bg(cx.theme().accent)
            })
            .hover(|s| s.bg(cx.theme().accent));
        let row = if toggle {
            let name = name.clone();
            row.child(
                Button::new(("inspect-context-part", index))
                    .focus_ring(false)
                    .ghost()
                    .small()
                    .compact()
                    .w_full()
                    .h(px(26.))
                    .px(px(3.))
                    .child(inner)
                    .accessibility_label(format!("{}{}", if open { "收起" } else { "展开" }, label))
                    .when_some(self.breakdown.focus.get(&part.name), |button, focus| {
                        button.track_focus(&focus.handle)
                    })
                    .on_click(cx.listener(move |panel, _, _, cx| {
                        panel.breakdown.expanded = (!open).then(|| name.clone());
                        cx.notify();
                    })),
            )
        } else {
            row.child(inner.px(px(3.)).h(px(26.)))
        };
        let mut group = wrap.child(row);
        if open {
            for (i, item) in part.items.iter().enumerate() {
                let full = item
                    .detail
                    .as_ref()
                    .map_or_else(|| item.name.clone(), |d| format!("{} · {d}", item.name));
                let shown = if part.category() == ContextCategory::MemoryFiles {
                    middle(&full, 36)
                } else {
                    full.clone()
                };
                let tip = format!("{full} · {} tokens", number(item.tokens));
                group = group.child(
                    div()
                        .id((SharedString::from(format!("context-part-{index}-item")), i))
                        .h(px(22.))
                        .flex()
                        .items_center()
                        .pl(px(16.))
                        .gap(px(8.))
                        .text_color(cx.theme().muted_foreground)
                        .child(div().min_w_0().flex_1().truncate().child(shown))
                        .child(token_figure(item.tokens, false))
                        .tooltip(move |_, cx| cx.new(|_| Tooltip::new(tip.clone())).into()),
                );
            }
        }
        div().child(group)
    }
}

fn title(part: &ContextPart) -> &str {
    use ContextCategory::*;
    match part.category() {
        Messages => "消息",
        MemoryFiles => "记忆文件",
        SystemTools => "系统工具",
        McpTools => "MCP 工具",
        SystemPrompt => "系统提示词",
        Skills => "技能",
        McpInstructions => "MCP 服务说明",
        Free => "可用空间",
        AutoCompact => "自动压缩预留",
        Other if part.name.eq_ignore_ascii_case("custom agents") => "自定义助手",
        Other => &part.name,
    }
}

fn part_color(category: ContextCategory, cx: &gpui_kit::App) -> Hsla {
    use ContextCategory::*;
    let theme = cx.theme();
    match category {
        Messages => theme.info,
        MemoryFiles => theme.warning,
        SystemTools => theme.success,
        McpTools => theme.yellow,
        SystemPrompt => theme.muted_foreground,
        Skills => theme.muted_foreground.opacity(0.72),
        McpInstructions | Other => theme.muted_foreground.opacity(0.46),
        AutoCompact => theme.foreground.opacity(0.42),
        Free => theme.border,
    }
}

fn middle(text: &str, max: usize) -> String {
    let length = text.chars().count();
    if length <= max {
        return text.to_owned();
    }
    let prefix = (max - 1) / 2;
    format!(
        "{}…{}",
        text.chars().take(prefix).collect::<String>(),
        text.chars()
            .skip(length - (max - 1 - prefix))
            .collect::<String>()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn partial_breakdown_keeps_the_reported_usage_and_reserved_space_separate() {
        let part = |name: &str, tokens| ContextPart {
            name: name.into(),
            tokens,
            items: vec![],
        };
        let mut report = ContextReport {
            used: 80,
            window: 200,
            model: None,
            parts: vec![part("Custom Agents", None)],
        };
        assert!(Measured::new(&report).is_none());
        report.parts.push(part("Autocompact buffer", Some(20)));
        report.parts.push(part("Messages", Some(30)));
        report.parts.push(part("FREE SPACE", Some(95)));
        let measured = Measured::new(&report).unwrap();
        assert_eq!(measured.used, 80);
        assert_eq!(measured.free(), 100);
        assert_eq!(
            measured.segments().collect::<Vec<_>>(),
            [
                (Part::Category(2), 30),
                (Part::Used, 50),
                (Part::Category(1), 20)
            ]
        );
        assert_eq!(
            cell_owners(report.window, measured.segments())
                .iter()
                .filter(|p| **p == Part::Free)
                .count(),
            CELLS / 2
        );
    }

    #[::core::prelude::v1::test]
    fn categorized_usage_controls_the_figure_when_it_exceeds_the_summary() {
        let report = ContextReport {
            used: 10,
            window: 100,
            model: None,
            parts: vec![ContextPart {
                name: "Messages".into(),
                tokens: Some(30),
                items: vec![],
            }],
        };
        let measured = Measured::new(&report).unwrap();
        assert_eq!(measured.used, 30);
        assert_eq!(measured.free(), 70);
        assert_eq!(measured.uncategorized, 0);
    }
}
