use super::*;
use crate::ui::prompt_chips::Resolver;
use gpui_kit::component::input::InputEditsEvent;
use std::collections::BTreeMap;

/// A plain spelling is offered once. If the user undoes its conversion or chooses
/// to keep it as text, subsequent edits elsewhere must leave that occurrence alone.
#[derive(Default)]
pub(super) struct Typed {
    dirty: bool,
    offered: BTreeMap<usize, InlineToken>,
    pending: Vec<(Range<usize>, InlineToken)>,
    paste: Option<(usize, String)>,
}

impl Typed {
    pub(super) fn keep_plain(&mut self, at: usize, token: InlineToken) {
        self.offered.insert(at, token);
    }

    fn move_offsets(&mut self, old: Range<usize>, new_end: usize) {
        self.offered = std::mem::take(&mut self.offered)
            .into_iter()
            .filter_map(|(start, token)| {
                let end = start + token.text().len();
                let next = if end <= old.start {
                    start
                } else if old.end <= start {
                    new_end + (start - old.end)
                } else if start == old.start && end == old.end && end == new_end {
                    // Undo and Keep as text replace just the metadata at the same spelling.
                    start
                } else {
                    return None;
                };
                Some((next, token))
            })
            .collect();
        self.dirty = true;
    }

    fn rebuild(&mut self, text: &str, resolver: &Resolver<'_>, tokens: &[InlineTokenSpan]) {
        let mut found = Vec::new();
        Chip::scan(text, 0..text.len(), resolver, &mut found);
        let previous = std::mem::take(&mut self.offered);
        self.pending.clear();
        for (range, chip) in found {
            let token = chip.editor_token(resolver.root);
            let i = tokens.partition_point(|s| s.range().end <= range.start);
            let overlaps = tokens.get(i).filter(|s| s.range().start < range.end);
            let extended = overlaps.is_some_and(|s| {
                s.range().start == range.start
                    && s.range().end < range.end
                    && s.token().id() == token.id()
            }) && tokens
                .get(i + 1)
                .is_none_or(|s| range.end <= s.range().start);
            if (overlaps.is_some() && !extended) || previous.get(&range.start) == Some(&token) {
                self.offered.insert(range.start, token);
            } else {
                self.pending.push((range, token));
            }
        }
        self.dirty = false;
    }

    fn ready(&mut self, text: &str, caret: usize) -> Vec<(Range<usize>, InlineToken)> {
        let pasted = self.paste.take().and_then(|(at, s)| {
            let range = at..at + s.len();
            (text.get(range.clone()) == Some(&s)).then_some(range)
        });
        let mut ready = Vec::new();
        self.pending.retain(|(range, token)| {
            if (range.start..=range.end).contains(&caret)
                && !pasted
                    .as_ref()
                    .is_some_and(|r| r.start <= range.start && range.end <= r.end)
            {
                return true;
            }
            ready.push((range.clone(), token.clone()));
            self.offered.insert(range.start, token.clone());
            false
        });
        ready
    }
}

impl DraftChips {
    pub(in crate::ui) fn invalidate(&mut self) {
        self.typed.dirty = true;
    }
    pub(in crate::ui) fn input_edits(&mut self, event: &InputEditsEvent) {
        for (e, _) in event.edits() {
            self.typed
                .move_offsets(e.start_byte..e.old_end_byte, e.new_end_byte);
        }
    }
    pub(in crate::ui) fn left_reference(&self, caret: usize) -> bool {
        self.typed
            .pending
            .iter()
            .any(|(r, _)| !(r.start..=r.end).contains(&caret))
    }
    pub(super) fn expect_paste(&mut self, start: usize, text: &str) {
        self.typed.paste = Some((start, text.to_owned()));
    }
}

impl App {
    pub(in crate::ui) fn sync_draft_references(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let input = self.draft.read(cx);
        if self.page.is_some()
            || self.input_history.is_some()
            || !input.focus_handle(cx).is_focused(w)
            || !input.selected_range().is_empty()
            || !(self.draft_chips.typed.dirty || self.draft_chips.left_reference(input.cursor()))
        {
            return;
        }
        if self
            .draft
            .update(cx, |d, cx| d.marked_text_range(w, cx).is_some())
        {
            return;
        }
        let text = self.draft.read(cx).value();
        if self.draft_chips.typed.dirty {
            let root = self.working_directory().map(Path::to_owned);
            let paths = root
                .as_deref()
                .filter(|_| text.contains(['@', '＠']))
                .and_then(|root| {
                    let owner = cx.weak_entity();
                    self.prompt_files
                        .update(cx, |index, cx| index.directory(root, owner, cx))
                        .and_then(Result::ok)
                });
            let resolver = Resolver {
                root: root.as_deref(),
                paths: paths.as_deref(),
                attachments: self
                    .controller
                    .active()
                    .map_or(&[], |s| s.draft_attachments.as_slice()),
                commands: &[],
            };
            self.draft_chips
                .typed
                .rebuild(&text, &resolver, self.draft.read(cx).tokens());
        }
        let caret = self.draft.read(cx).cursor();
        let ready = self.draft_chips.typed.ready(&text, caret);
        if !ready.is_empty() {
            self.draft.update(cx, |d, cx| {
                for (range, token) in ready {
                    if text.get(range.clone()) != Some(token.text().as_ref()) {
                        continue;
                    }
                    let spans = d.tokens();
                    let first = spans.partition_point(|s| s.range().end <= range.start);
                    if spans[first..]
                        .iter()
                        .take_while(|s| s.range().start < range.end)
                        .any(|s| s.range().start < range.start || s.range().end > range.end)
                    {
                        continue;
                    }
                    // A non-grapheme boundary is still valid plain text.
                    let _ = d.replace_range_with_token(range, token, w, cx);
                }
                d.set_selected_range(caret..caret, cx);
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{InlineToken, Path, Resolver, Typed};
    use fastvibe_core::worktree::mentions::ProjectPaths;
    use gpui_kit::component::input::InputContent;

    #[test]
    fn caret_leaving_a_reference_decorates_it_once_even_after_undo_or_keep_as_text() {
        let files = ProjectPaths {
            files: vec!["有，字.rs".into()],
            folders: vec![],
        };
        let resolver = Resolver {
            root: Some(Path::new("/项目")),
            commands: &[],
            attachments: &[],
            paths: Some(&files),
        };
        let mut typed = Typed::default();
        let url = "https://localhost:9090/q";
        let source = format!("看 @\"有，字.rs\":3 和 {url}");
        let at = source.find('@').unwrap();
        let url_at = source.find(url).unwrap();
        typed.rebuild(&source, &resolver, &[]);
        let first = typed.ready(&source, source.len());
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].1.id().as_ref(), "/项目/有，字.rs");
        let link = typed.ready(&source, at - 1);
        assert_eq!(link.len(), 1);
        assert_eq!(link[0].1.text().as_ref(), url);

        // The native undo history replaced the second token with exactly its original text.
        typed.move_offsets(url_at..source.len(), source.len());
        typed.rebuild(&source, &resolver, &[]);
        assert!(typed.ready(&source, 0).is_empty());
        // Inserting an identical URL before it preserves the choice for the old occurrence.
        let pasted = format!("{url} ");
        let with_copy = format!("{pasted}{source}");
        typed.move_offsets(0..0, pasted.len());
        typed.rebuild(&with_copy, &resolver, &[]);
        let added = typed.ready(&with_copy, with_copy.len());
        assert_eq!(added.len(), 1);
        assert_eq!(added[0].0, 0..url.len());

        // Extending a selected file with line numbers must keep the complete source spelling.
        let original = "@\"有，字.rs\"";
        let doc = InputContent::new(source.clone())
            .with_token(
                at..at + original.len(),
                InlineToken::new("/项目/有，字.rs", original),
            )
            .unwrap();
        let mut fresh = Typed::default();
        fresh.rebuild(&source, &resolver, doc.tokens());
        let changed = fresh.ready(&source, source.len());
        assert_eq!(changed.len(), 1);
        assert_eq!(changed[0].1.text().as_ref(), format!("{original}:3"));
    }

    #[test]
    fn mixed_paste_marks_the_last_link_even_with_the_caret_at_its_end() {
        let mut typed = Typed::default();
        let pasted = "https://example.org/a 和 https://example.org/b";
        let source = format!("前言 {pasted}");
        typed.paste = Some((source.find("https:").unwrap(), pasted.into()));
        typed.rebuild(
            &source,
            &Resolver {
                root: None,
                commands: &[],
                attachments: &[],
                paths: None,
            },
            &[],
        );
        assert_eq!(typed.ready(&source, source.len()).len(), 2);
        assert!(typed.ready(&source, source.len()).is_empty());
    }
}
