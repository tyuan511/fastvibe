//! Register prompt actions on Markdown text and autolinks only.
use super::*;
use crate::ui::prompt_chips::{Chip, Resolver, Target, url_in_text, url_target};
use ::markdown::mdast::Node;
#[cfg(test)]
use fastvibe_core::{harness::commands::SlashCommand, worktree::mentions::ProjectPaths};
use gpui_kit::base::text::MarkdownNode;
use std::collections::BTreeMap;

#[derive(Default)]
pub(super) struct ChipLayout {
    nodes: BTreeMap<usize, Chip>,
    pub named: HashSet<Uuid>,
}

impl ChipLayout {
    const LINK: &'static str = "fastvibe-sent:chip";
    pub fn prepare(source: &str, resolver: &Resolver<'_>) -> Option<(SharedString, Self)> {
        let root = fastvibe_app::presentation::prose_ast(source)?;
        let mut found = Vec::new();
        let mut stack = vec![&root];
        while let Some(node) = stack.pop() {
            let Some(pos) = node.position() else { continue };
            let span = pos.start.offset..pos.end.offset;
            match node {
                Node::Text(_) => Chip::scan(source, span, resolver, &mut found),
                Node::Link(link) => {
                    if let [Node::Text(t)] = link.children.as_slice()
                        && t.value == link.url
                    {
                        let naked = source[span.clone()] == t.value;
                        let raw = if naked {
                            url_in_text(&t.value)
                        } else {
                            &t.value
                        };
                        if let Some(target) = url_target(raw) {
                            let end = if naked {
                                span.start + raw.len()
                            } else {
                                span.end
                            };
                            found.push((
                                span.start..end,
                                Chip {
                                    raw: raw.to_owned(),
                                    target,
                                    lines: None,
                                },
                            ));
                        }
                    }
                }
                Node::LinkReference(_) | Node::Image(_) | Node::ImageReference(_) => {}
                _ => {
                    if let Some(children) = node.children() {
                        stack.extend(children.iter().rev());
                    }
                }
            }
        }
        if found.is_empty() {
            return None;
        }
        let mut layout = Self::default();
        let mut rendered = String::with_capacity(source.len());
        let mut copied = 0;
        for (span, chip) in found {
            rendered.push_str(&source[copied..span.start]);
            if let Target::Attachment(a) = &chip.target {
                layout.named.insert(a.id);
            }
            layout.nodes.insert(rendered.len(), chip);
            rendered.push('<');
            rendered.push_str(Self::LINK);
            rendered.push('>');
            copied = span.end;
        }
        rendered.push_str(&source[copied..]);
        Some((rendered.into(), layout))
    }

    pub(super) fn parse(&self, node: &Node, offset: usize) -> Option<MarkdownNode> {
        let Node::Link(link) = node else { return None };
        if link.url != Self::LINK {
            return None;
        }
        let at = offset + link.position.as_ref()?.start.offset;
        let chip = self.nodes.get(&at)?;
        Some(
            MarkdownNode::new("sent-prompt-chip", chip.clone())
                .text(chip.raw.clone())
                .markdown(chip.raw.clone()),
        )
    }
}

#[cfg(test)]
mod tests;
