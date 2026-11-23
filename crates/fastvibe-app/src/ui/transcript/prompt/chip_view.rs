use super::{chips::ChipLayout, *};
use crate::ui::prompt_chips::{Chip, Target};
use gpui_kit::base::text::{
    MarkdownNode, MarkdownParseContext, MarkdownPlugin, markdown_ast::Node,
};
use gpui_kit::component::FocusableExt;

pub(super) struct Chips {
    pub layout: Arc<ChipLayout>,
    pub place: Place,
    pub owner: WeakEntity<App>,
    pub session: Uuid,
}
impl MarkdownPlugin for Chips {
    fn name(&self) -> &str {
        "sent-prompt-chip"
    }
    fn parse(&self, node: &Node, cx: &MarkdownParseContext<'_>) -> Option<MarkdownNode> {
        self.layout.parse(node, cx.offset())
    }
    fn render(
        &self,
        node: &MarkdownNode,
        _: &mut Window,
        cx: &mut gpui_kit::App,
    ) -> impl IntoElement {
        let Some(chip) = node.data::<Chip>() else {
            return div().child(node.as_text().to_owned()).into_any_element();
        };
        let at = node.source_range().map_or(0, |s| s.start);
        let id = SharedString::from(format!("sent-chip-{}-{at}", self.place.run));
        let label = chip.raw.clone();
        let command = matches!(chip.target, Target::Command(_));
        let thumb = match &chip.target {
            Target::Attachment(a) if a.kind == AttachmentKind::Image => self
                .owner
                .upgrade()
                .and_then(|app| app.read(cx).attachment_image(a.id)),
            _ => None,
        };
        let face = chip.face(true, false, px(260.), thumb, cx);
        if matches!(chip.target, Target::Project { folder: true, .. }) {
            return face.into_any_element();
        }
        let (owner, place, session, chip) = (
            self.owner.clone(),
            self.place.clone(),
            self.session,
            chip.clone(),
        );
        Button::new(id)
            .focus_ring(false)
            .ghost()
            .compact()
            .p_0()
            .h(px(22.))
            .max_w(px(262.))
            .mx(px(if command { 0. } else { 1. }))
            .rounded(px(6.))
            .tooltip(label.clone())
            .accessibility_label(label)
            .child(face)
            .on_click(move |_, w, cx| {
                cx.stop_propagation();
                let _ = owner.update(cx, |app, cx| {
                    if app.controller.snapshot.active_session != Some(session) {
                        return;
                    }
                    match &chip.target {
                        Target::Command(name) => app.reuse_sent_command(name, w, cx),
                        Target::Attachment(a) => {
                            app.open_attachment_at(a, Some(place.clone()), chip.lines, w, cx)
                        }
                        Target::Project { root, path, .. } => {
                            app.show_mentioned_file(root, Path::new(path), chip.lines, cx)
                        }
                        Target::Url { href, .. } => cx.open_url(href),
                    }
                });
            })
            .into_any_element()
    }
}
