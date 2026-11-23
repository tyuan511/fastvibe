use super::*;
use std::sync::Arc;
impl Chip {
    pub(in crate::ui) fn face(
        &self,
        sent: bool,
        selected: bool,
        max_width: Pixels,
        thumb: Option<Arc<Image>>,
        cx: &gpui_kit::App,
    ) -> Div {
        let neutral = cx.theme().muted_foreground;
        let control = cx.theme().info;
        let command = matches!(self.target, Target::Command(_));
        let link = matches!(self.target, Target::Url { .. });
        let local = matches!(self.target, Target::Url { local: true, .. });
        let (icon, title, extra) = match &self.target {
            Target::Command(name) => (None, name.clone(), None),
            Target::Attachment(a) => (
                Some(match a.kind {
                    AttachmentKind::Directory => "icons/hugeicons/folder.svg",
                    AttachmentKind::Image => "icons/hugeicons/image.svg",
                    _ => "icons/hugeicons/file.svg",
                }),
                if a.kind == AttachmentKind::Directory {
                    format!("{}/", a.name)
                } else {
                    a.name.clone()
                },
                None,
            ),
            Target::Project { path, folder, .. } => (
                Some(if *folder {
                    "icons/hugeicons/folder.svg"
                } else {
                    "icons/hugeicons/file.svg"
                }),
                if *folder {
                    format!("{path}/")
                } else {
                    path.rsplit('/').next().unwrap_or(path).into()
                },
                None,
            ),
            Target::Url {
                host, tail, local, ..
            } => (
                Some(if *local {
                    "icons/hugeicons/browser.svg"
                } else {
                    "icons/hugeicons/globe.svg"
                }),
                host.clone(),
                (!tail.is_empty()).then(|| tail.clone()),
            ),
        };
        let extra = extra.or_else(|| {
            self.lines.map(|(a, b)| {
                if a == b {
                    format!(":{a}")
                } else {
                    format!(":{a}–{b}")
                }
            })
        });
        let mut face = div()
            .flex()
            .items_center()
            .min_w_0()
            .font_weight(FontWeight::NORMAL)
            .max_w(max_width.min(px(260.)))
            .when(command, |d| {
                d.font_weight(FontWeight::MEDIUM)
                    .text_color(control)
                    .child(div().text_color(control.opacity(0.55)).child("/"))
            })
            .when(!command, |d| {
                d.h(px(22.))
                    .gap(px(5.))
                    .pl(px(5.))
                    .pr(px(6.))
                    .rounded(px(6.))
                    .border(px(if selected { 1.5 } else { 0.5 }))
                    .border_color(if selected { control } else { cx.theme().border })
                    .bg(if selected {
                        control.opacity(if cx.theme().is_dark() { 0.11 } else { 0.07 })
                    } else if sent {
                        cx.theme().popover
                    } else {
                        cx.theme().secondary
                    })
                    .text_size(px(13.))
            })
            .when_some(icon.filter(|_| thumb.is_none()), |d, path| {
                let icon = app_icon(path).flex_shrink_0();
                if local {
                    d.child(
                        div()
                            .flex_none()
                            .size(px(14.))
                            .rounded(px(3.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .bg(control.opacity(if cx.theme().is_dark() { 0.11 } else { 0.07 }))
                            .child(icon.size(px(9.)).text_color(control)),
                    )
                } else {
                    d.child(
                        icon.size(px(if link { 14. } else { 13. }))
                            .text_color(neutral),
                    )
                }
            })
            .when_some(thumb, |d, thumb| {
                d.child(
                    img(thumb)
                        .size(px(16.))
                        .rounded(px(3.))
                        .object_fit(ObjectFit::Cover),
                )
            })
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .when(link, |d| d.font_weight(FontWeight::MEDIUM))
                    .child(title),
            );
        if let Some(extra) = extra {
            face = face.child(div().min_w_0().truncate().text_color(neutral).child(extra));
        }
        face
    }
}
