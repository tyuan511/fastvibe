use super::transcript::clamp::PreviewKind;
use super::*;
use fastvibe_app::presentation::{DiffLine, DiffLineKind, diff_rows, diff_stats};

pub(super) enum DiffHeading<'a> {
    Path(&'a str),
    InFile,
    Patch,
}

#[derive(Clone, Copy)]
pub(super) enum FileChangeLayout<'a> {
    Named,
    UnderFile,
    ToolSection { directory: Option<&'a Path> },
}

impl App {
    /// Renders a unified diff in the Kettu style: tabular muted line numbers,
    /// 2px semantic left gutter bar (green added / red removed), soft 8% row
    /// tint, and a soft bottom fade with an inline "Show full diff" toggle.
    pub(super) fn render_diff_card(
        &self,
        key: &str,
        heading: DiffHeading<'_>,
        diff_text: &str,
        embedded: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        if diff_text.is_empty() {
            return div()
                .text_size(px(12.))
                .text_color(cx.theme().muted_foreground)
                .child("没有行变更")
                .into_any_element();
        }
        let lines = diff_rows(diff_text, matches!(heading, DiffHeading::Patch));
        if lines.is_empty() {
            return super::transcript::code(key, diff_text, cx).into_any_element();
        }
        let (added, removed) = diff_stats(&lines);
        let body = self.detail_preview_rows(
            key,
            PreviewKind::Diff,
            lines.len(),
            move |prefix, cx| {
                let count = prefix.unwrap_or(lines.len()).min(lines.len());
                diff_body(&lines[..count], cx).into_any_element()
            },
            cx,
        );

        let mono = cx.theme().mono_font_family.clone();
        let muted = cx.theme().muted_foreground;
        let success = cx.theme().success;
        let danger = cx.theme().danger;
        let surface = cx.theme().popover;
        let mut container = div()
            .w_full()
            .flex()
            .flex_col()
            .rounded(crate::ui::tokens::RADIUS_LG)
            .border(px(0.5))
            .border_color(cx.theme().border)
            .bg(surface)
            .overflow_hidden();
        if embedded {
            container = container.border_0().rounded_none();
        }

        if let DiffHeading::Path(path) = heading {
            container = container.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .px_3()
                    .py_2()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().secondary)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .min_w_0()
                            .child(
                                app_icon("icons/hugeicons/file-edit.svg")
                                    .size(px(14.))
                                    .flex_shrink_0()
                                    .text_color(muted),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(crate::ui::tokens::TEXT_CAPTION)
                                    .font_family(mono.clone())
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(path.to_string()),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .flex_shrink_0()
                            .text_size(crate::ui::tokens::TEXT_CAPTION)
                            .font_family(mono)
                            .when(added > 0, |row| {
                                row.child(div().text_color(success).child(format!("+{added}")))
                            })
                            .when(removed > 0, |row| {
                                row.child(div().text_color(danger).child(format!("-{removed}")))
                            }),
                    ),
            );
        }

        container.child(body).into_any_element()
    }

    pub(super) fn render_command_preview(
        &self,
        command: &str,
        cwd: Option<&str>,
        cx: &Context<Self>,
    ) -> AnyElement {
        div()
            .min_w_0()
            .w_full()
            .px(px(12.))
            .py(px(8.))
            .rounded(px(8.))
            .bg(cx.theme().secondary)
            .child(
                div()
                    .font_family(cx.theme().mono_font_family.clone())
                    .text_size(px(12.))
                    .line_height(px(18.))
                    .whitespace_normal()
                    .child(command.to_owned()),
            )
            .when_some(cwd, |panel, cwd| {
                panel.child(
                    div()
                        .mt(px(4.))
                        .text_size(crate::ui::tokens::TEXT_CAPTION)
                        .text_color(cx.theme().muted_foreground)
                        .truncate()
                        .child(cwd.to_owned()),
                )
            })
            .into_any_element()
    }
}

fn diff_body(lines: &[DiffLine], cx: &gpui_kit::App) -> Div {
    let mono = cx.theme().mono_font_family.clone();
    let muted = cx.theme().muted_foreground;
    let success = cx.theme().success;
    let danger = cx.theme().danger;

    let mut rows = div().flex().flex_col();
    for line in lines {
        match line.kind {
            DiffLineKind::Hunk => {
                rows = rows.child(
                    div()
                        .px_3()
                        .line_height(px(20.))
                        .bg(cx.theme().secondary)
                        .text_size(px(12.))
                        .font_family(mono.clone())
                        .text_color(muted)
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .child(line.text.clone()),
                );
            }
            DiffLineKind::Added | DiffLineKind::Removed | DiffLineKind::Context => {
                let (gutter, bg, sign, line_num) = match line.kind {
                    DiffLineKind::Added => (
                        success,
                        palette::tint(success, if cx.theme().is_dark() { 0.12 } else { 0.09 }),
                        "+",
                        line.new_line,
                    ),
                    DiffLineKind::Removed => (
                        danger,
                        palette::tint(danger, if cx.theme().is_dark() { 0.10 } else { 0.07 }),
                        "-",
                        line.old_line,
                    ),
                    DiffLineKind::Context => (
                        Hsla::transparent_black(),
                        Hsla::transparent_black(),
                        " ",
                        line.new_line.or(line.old_line),
                    ),
                    DiffLineKind::Hunk => unreachable!(),
                };
                let trimmed = line.text.trim_start();
                let is_comment = trimmed.starts_with("//")
                    || trimmed.starts_with('#')
                    || trimmed.starts_with("/*")
                    || trimmed.starts_with('*');
                let text_color = if is_comment {
                    muted
                } else {
                    cx.theme().foreground
                };
                let num_label = line_num.map(|n| n.to_string()).unwrap_or_default();

                rows = rows.child(
                    div()
                        .w_full()
                        .flex()
                        .items_start()
                        .border_l_2()
                        .border_color(gutter)
                        .bg(bg)
                        .font_family(mono.clone())
                        .text_size(px(12.))
                        .line_height(px(20.))
                        .child(
                            div()
                                .w(px(36.))
                                .flex_shrink_0()
                                .pr_2()
                                .text_right()
                                .text_color(muted)
                                .child(num_label),
                        )
                        .child(
                            div()
                                .w(px(14.))
                                .flex_shrink_0()
                                .text_color(match line.kind {
                                    DiffLineKind::Added => success,
                                    DiffLineKind::Removed => danger,
                                    _ => muted,
                                })
                                .child(sign),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .pr_3()
                                .whitespace_normal()
                                .text_color(text_color)
                                .child(line.text.clone()),
                        ),
                );
            }
        }
    }
    rows
}
