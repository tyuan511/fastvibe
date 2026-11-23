//! File and command suggestions belong to their pane and keep focus in the editor.
use super::*;
use fastvibe_core::{
    attachment::{Attachment, MAX_DRAFT_ATTACHMENTS},
    harness::{commands::SlashCommand, model::ToolKind},
    worktree::mentions::ProjectPaths,
};
use gpui_kit::component::input::{InlineToken, InputContent};
use std::sync::Arc;

mod matching;
use matching::{Choice, Kind, Trigger};
mod panel;

#[derive(Clone, PartialEq, Eq)]
struct Source {
    cwd: PathBuf,
    harness: HarnessId,
    kind: Kind,
}

impl Suggestions {
    fn loading(&self) -> bool {
        self.listing.is_some()
            || (self
                .source
                .as_ref()
                .is_some_and(|s| s.kind == Kind::Mention)
                && self.files.is_none()
                && self.error.is_none())
    }
}

#[derive(Default)]
pub(in crate::ui) struct Suggestions {
    source: Option<Source>,
    trigger: Option<Trigger>,
    dismissed: Option<(Kind, usize)>,
    catalog: Vec<SlashCommand>,
    files: Option<Arc<ProjectPaths>>,
    error: Option<String>,
    rows: Vec<Choice>,
    active: usize,
    scroll: ScrollHandle,
    listing: Option<Task<()>>,
    matching: Option<Task<()>>,
}

fn file_token(cwd: &Path, path: &str) -> InlineToken {
    use crate::ui::prompt_chips::{Chip, Target};
    Chip {
        raw: matching::mention_text(path),
        target: Target::Project {
            root: cwd.into(),
            path: path.trim_end_matches('/').into(),
            folder: path.ends_with('/'),
        },
        lines: None,
    }
    .editor_token(Some(cwd))
}

/// Replace only leading whitespace when putting a sent command back in the editor. All
/// argument text and its input tokens keep their original payloads and undo history.
fn command_insertion(text: &str, command: &str) -> Option<std::ops::Range<usize>> {
    if text
        .strip_prefix(command)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with(char::is_whitespace))
    {
        return None;
    }
    Some(0..text.len() - text.trim_start().len())
}

pub(in crate::ui) fn draft_content(
    text: String,
    cwd: Option<&Path>,
    attachments: &[Attachment],
    commands: &[SlashCommand],
) -> InputContent {
    let resolver = crate::ui::prompt_chips::Resolver {
        root: cwd,
        paths: None,
        attachments,
        commands,
    };
    let mut spans = Vec::new();
    crate::ui::prompt_chips::Chip::scan(&text, 0..text.len(), &resolver, &mut spans);
    let plain = InputContent::new(text);
    let tokens: Vec<_> = spans
        .into_iter()
        .map(|(range, chip)| (range, chip.editor_token(cwd)))
        .collect();
    let annotate = |doc: InputContent, (range, token): &(std::ops::Range<usize>, InlineToken)| {
        doc.with_token(range.clone(), token.clone())
    };
    tokens
        .iter()
        .try_fold(plain.clone(), annotate)
        .unwrap_or_else(|_| {
            // An unusual Unicode boundary can invalidate one span. Keep the other references.
            tokens.iter().fold(plain, |doc, entry| {
                annotate(doc.clone(), entry).unwrap_or(doc)
            })
        })
}

impl App {
    pub(in crate::ui) fn restored_input(&mut self, text: String) -> InputContent {
        self.draft_chips = Default::default();
        self.draft_chips.invalidate();
        draft_content(
            text,
            self.working_directory(),
            self.controller
                .active()
                .map_or(&[], |s| s.draft_attachments.as_slice()),
            &self.known_commands(),
        )
    }

    pub(in crate::ui) fn reuse_sent_command(
        &mut self,
        name: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let command = format!("/{name}");
        self.input_history = None;
        self.draft.update(cx, |d, cx| {
            let text = d.value();
            if let Some(replace) = command_insertion(&text, &command) {
                d.set_selected_range(replace, cx);
                let token = InlineToken::new(format!("command:{name}"), command.clone());
                if d.replace_with_token(token, w, cx).is_err() {
                    d.replace(command, w, cx);
                }
                d.insert(" ", w, cx);
            }
            let end = d.value().len();
            d.set_selected_range(end..end, cx);
            d.focus(w, cx);
        });
        self.save_suggestion_edit(w, cx);
        self.refresh_suggestions(w, cx);
        cx.notify();
    }

    pub(in crate::ui) fn known_commands(&self) -> Vec<SlashCommand> {
        if let Some(s) = self.controller.active()
            && !s.slash_commands.is_empty()
        {
            return s.slash_commands.clone();
        }
        self.controller
            .registry
            .get(self.picker_harness())
            .map(|d| d.command_catalog())
            .unwrap_or_default()
    }

    pub(in crate::ui) fn sync_suggestion_source(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(source) = self.suggestions.source.as_ref() {
            if self.working_directory() != Some(source.cwd.as_path())
                || self.picker_harness() != source.harness
            {
                self.refresh_suggestions(w, cx);
            } else if source.kind == Kind::Mention && self.suggestions.loading() {
                let cwd = source.cwd.clone();
                self.sync_mention_files(&cwd, w, cx);
            } else if source.kind == Kind::Slash
                && let Some(s) = self.controller.active()
                && !s.slash_commands.is_empty()
                && self.suggestions.listing.is_none()
                && s.slash_commands != self.suggestions.catalog
            {
                self.suggestions.catalog = s.slash_commands.clone();
                self.match_suggestions(w, cx);
            }
        }
    }

    fn live_trigger(&self, w: &mut Window, cx: &mut Context<Self>) -> Option<Trigger> {
        if self.input_history.is_some() || !self.draft.read(cx).focus_handle(cx).is_focused(w) {
            return None;
        }
        self.draft.update(cx, |d, cx| {
            if !d.selected_range().is_empty() || d.marked_text_range(w, cx).is_some() {
                return None;
            }
            let t = matching::trigger(&d.value(), d.cursor())?;
            (!d.tokens()
                .iter()
                .any(|s| s.range().contains(&t.range.start)))
            .then_some(t)
        })
    }

    pub(in crate::ui) fn refresh_suggestions(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let t = self.live_trigger(w, cx);
        let source = t.as_ref().and_then(|t| {
            Some(Source {
                kind: t.kind,
                cwd: self.working_directory()?.into(),
                harness: self.picker_harness(),
            })
        });
        let same_source = self.suggestions.source == source;
        if same_source && self.suggestions.trigger == t {
            return;
        }
        if !same_source {
            self.suggestions = Suggestions::default();
        }
        let state = &mut self.suggestions;
        if state.dismissed != t.as_ref().map(|t| (t.kind, t.range.start)) {
            state.dismissed = None;
        }
        state.source = source.clone();
        state.trigger = t;
        state.active = 0;
        state.rows.clear();
        state.matching = None;
        if let Some(source) = source
            && state.dismissed.is_none()
        {
            if !same_source {
                self.load_suggestions(source, w, cx);
            }
            self.match_suggestions(w, cx);
        }
        cx.notify();
    }

    fn load_suggestions(&mut self, source: Source, w: &mut Window, cx: &mut Context<Self>) {
        let cwd = source.cwd.clone();
        let draft = self.draft.clone();
        if source.kind == Kind::Mention {
            self.prompt_files
                .update(cx, |files, _| files.refresh_directory(&cwd));
        } else if let Some(driver) = self.controller.registry.get(source.harness) {
            self.suggestions.catalog = self.known_commands();
            let previous = self
                .controller
                .active()
                .map(|s| s.slash_commands.clone())
                .unwrap_or_default();
            let rx = driver.discover_commands(cwd);
            self.suggestions.listing = Some(cx.spawn_in(w, async move |weak, cx| {
                let result = rx
                    .recv()
                    .await
                    .unwrap_or_else(|_| Err("读取命令列表时连接已关闭".into()));
                let _ = weak.update_in(cx, |app, w, cx| {
                    if app.draft != draft || app.suggestions.source.as_ref() != Some(&source) {
                        return;
                    }
                    match result {
                        Ok(list) => {
                            if let Some(id) = app.controller.snapshot.active_session {
                                match app.controller.repo.remember_commands(
                                    id,
                                    source.harness,
                                    &source.cwd,
                                    &previous,
                                    &list,
                                ) {
                                    Ok(saved) => {
                                        app.suggestions.catalog = saved.clone();
                                        if let Some(s) = app
                                            .controller
                                            .snapshot
                                            .sessions
                                            .iter_mut()
                                            .find(|s| s.id == id)
                                        {
                                            s.slash_commands = saved;
                                        }
                                    }
                                    Err(error) => {
                                        app.suggestions.catalog = list;
                                        app.report(error, w, cx);
                                    }
                                }
                            } else {
                                app.suggestions.catalog = list;
                            }
                        }
                        Err(e) => app.suggestions.error = Some(e),
                    }
                    app.suggestions.listing = None;
                    app.match_suggestions(w, cx);
                    cx.notify();
                });
            }));
        }
    }

    fn sync_mention_files(&mut self, cwd: &Path, w: &mut Window, cx: &mut Context<Self>) {
        let owner = cx.weak_entity();
        if let Some(result) = self
            .prompt_files
            .update(cx, |index, cx| index.directory(cwd, owner, cx))
        {
            match result {
                Ok(files) => self.suggestions.files = Some(files),
                Err(e) => self.suggestions.error = Some(e),
            }
            self.match_suggestions(w, cx);
        }
    }

    fn recent_mention_paths(&self, cwd: &Path) -> Vec<String> {
        let mut paths = Vec::new();
        for tool in self
            .controller
            .view
            .iter()
            .flat_map(|v| v.runs.iter().rev())
            .flat_map(|r| r.view.tools.iter().rev().map(|s| &s.value))
        {
            if !matches!(tool.kind, ToolKind::Read | ToolKind::FileChange) {
                continue;
            }
            for path in tool.files.iter().map(|c| c.path.as_str()).chain(
                tool.input
                    .as_ref()
                    .and_then(|v| v.get("file_path").or_else(|| v.get("path")))
                    .and_then(serde_json::Value::as_str),
            ) {
                let full = tool.cwd.as_deref().map(Path::new).unwrap_or(cwd).join(path);
                if let Some(p) = full.strip_prefix(cwd).ok().and_then(Path::to_str) {
                    let p = p.replace(std::path::MAIN_SEPARATOR, "/");
                    if !paths.contains(&p) {
                        paths.push(p);
                    }
                    if paths.len() == 50 {
                        return paths;
                    }
                }
            }
        }
        paths
    }

    fn match_suggestions(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(t) = self.suggestions.trigger.clone() else {
            return;
        };
        if t.kind == Kind::Slash {
            let key = self
                .suggestions
                .rows
                .get(self.suggestions.active)
                .map(|c| c.key.clone());
            let mut catalog = self.suggestions.catalog.clone();
            if self.controller.can_ask_side() {
                catalog.retain(|c| c.name != "btw");
                catalog.push(SlashCommand {
                    name: "btw".into(),
                    description: "在侧聊中提问".into(),
                    hint: "[问题]".into(),
                });
            }
            self.suggestions.rows = matching::commands(&catalog, &t.query);
            self.suggestions.active = key
                .and_then(|k| self.suggestions.rows.iter().position(|r| r.key == k))
                .unwrap_or(0);
            return;
        }
        let Some(files) = self.suggestions.files.clone() else {
            return;
        };
        let recent = if t.query.is_empty() {
            self.working_directory()
                .map(|cwd| self.recent_mention_paths(cwd))
                .unwrap_or_default()
        } else {
            vec![]
        };
        let query = t.query.clone();
        let source = self.suggestions.source.clone();
        let draft = self.draft.clone();
        self.suggestions.matching = Some(cx.spawn_in(w, async move |weak, cx| {
            let background = cx.background_executor().clone();
            if !query.is_empty() {
                background.timer(Duration::from_millis(25)).await;
            }
            let rows = background
                .spawn(async move { matching::paths(&files, &query, &recent) })
                .await;
            let _ = weak.update(cx, |app, cx| {
                if app.draft == draft
                    && app.suggestions.source == source
                    && app.suggestions.trigger.as_ref() == Some(&t)
                {
                    app.suggestions.rows = rows;
                    app.suggestions.active = 0;
                    app.suggestions.scroll.scroll_to_item(0);
                    app.suggestions.matching = None;
                    cx.notify();
                }
            });
        }));
    }

    pub(super) fn begin_suggestion(&mut self, sign: char, w: &mut Window, cx: &mut Context<Self>) {
        self.suggestions.dismissed = None;
        self.draft.update(cx, |d, cx| {
            let range = d.selected_range();
            let prefix = if matching::starts_word(&d.value(), range.start) {
                ""
            } else {
                " "
            };
            d.replace(format!("{prefix}{sign}"), w, cx);
            d.focus(w, cx);
        });
        self.save_suggestion_edit(w, cx);
        self.refresh_suggestions(w, cx);
    }

    fn save_suggestion_edit(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.input_history = None;
        if let Some(id) = self.ensure_composer_session(w, cx)
            && let Err(e) = self
                .controller
                .save_draft(id, self.draft.read(cx).value().to_string())
        {
            self.report(e, w, cx);
        }
    }

    fn use_suggestion(
        &mut self,
        key: &str,
        drill: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(t) = self.live_trigger(w, cx) else {
            return false;
        };
        if self.suggestions.trigger.as_ref() != Some(&t)
            || !self.suggestions.rows.iter().any(|r| r.key == key)
            || self.suggestions.source.as_ref().is_none_or(|s| {
                Some(s.cwd.as_path()) != self.working_directory()
                    || s.harness != self.picker_harness()
            })
        {
            return false;
        }
        let text = self.draft.read(cx).value();
        if t.kind == Kind::Slash {
            let (placed, caret) =
                matching::place_command(&text, &t, key, &self.suggestions.catalog);
            // Only edit the changed prefix and the trigger. Tokens in the user's arguments
            // keep their ranges and the native undo history keeps both operations.
            self.draft.update(cx, |d, cx| {
                if t.range.start != 0 {
                    let end = t.range.end
                        + usize::from(
                            text[..t.range.start].ends_with(' ')
                                && text[t.range.end..].starts_with(' '),
                        );
                    d.set_selected_range(t.range.start..end, cx);
                    d.replace("", w, cx);
                }
                let head = format!("/{key} ");
                let suffix = &placed[head.len()..];
                let old_end = d.value().len() - suffix.len();
                d.set_selected_range(0..old_end, cx);
                let cmd = format!("/{key}");
                let marked =
                    d.replace_with_token(InlineToken::new(format!("command:{key}"), cmd), w, cx);
                if marked.is_ok() {
                    d.insert(" ", w, cx);
                } else {
                    d.replace(head, w, cx);
                }
                d.set_selected_range(caret..caret, cx);
            });
        } else if drill && key.ends_with('/') {
            self.draft.update(cx, |d, cx| {
                d.set_selected_range(t.range, cx);
                d.replace(matching::folder_prefix(key), w, cx);
            });
        } else {
            let Some(cwd) = self.working_directory().map(Path::to_owned) else {
                return false;
            };
            let absolute = cwd.join(key);
            let ready = self
                .controller
                .active()
                .map_or(&[][..], |s| s.draft_attachments.as_slice());
            let exists = ready
                .iter()
                .any(|a| a.relative_path(&cwd) == Some(Path::new(key)));
            if !exists && ready.len() + self.pending_attachments().len() >= MAX_DRAFT_ATTACHMENTS {
                self.report(
                    format!("每条消息最多可添加 {MAX_DRAFT_ATTACHMENTS} 个附件"),
                    w,
                    cx,
                );
                return true;
            }
            let token = file_token(&cwd, key);
            let result = self.draft.update(cx, |d, cx| {
                let caret = t.range.start + token.text().len() + 1;
                d.replace_range_with_token(t.range.clone(), token, w, cx)?;
                if !text[t.range.end..].starts_with(' ') {
                    d.insert(" ", w, cx);
                }
                d.set_selected_range(caret..caret, cx);
                Ok::<_, gpui_kit::component::input::InlineTokenError>(())
            });
            if let Err(e) = result {
                self.report(e, w, cx);
                return true;
            }
            if !exists {
                self.attach_paths(vec![absolute], w, cx);
            }
        }
        self.save_suggestion_edit(w, cx);
        self.refresh_suggestions(w, cx);
        cx.notify();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::{Attachment, Kind, Path, PathBuf, SlashCommand, Uuid, draft_content, matching};
    use fastvibe_core::attachment::AttachmentKind;
    fn file(path: &str) -> Attachment {
        Attachment {
            id: Uuid::new_v4(),
            name: path.rsplit('/').next().unwrap().into(),
            kind: AttachmentKind::File,
            path: Some(PathBuf::from(path)),
            source_path: None,
            mime_type: None,
            size: None,
        }
    }
    #[test]
    fn reusing_a_sent_command_keeps_the_rest_of_the_draft_and_does_not_repeat_the_head() {
        for (text, expected) in [
            ("", Some(0..0)),
            ("　@文件", Some(0..3)),
            ("/reviewer x", Some(0..0)),
            ("/review", None),
            ("/review\n@文件", None),
            ("/other keep", Some(0..0)),
        ] {
            assert_eq!(super::command_insertion(text, "/review"), expected);
        }
        let cmds = [SlashCommand {
            name: "review".into(),
            hint: String::new(),
            description: String::new(),
        }];
        for text in ["/review", "/review\n后文"] {
            let doc = draft_content(text.into(), None, &[], &cmds);
            assert_eq!(
                doc.tokens().first().unwrap().token().id().as_ref(),
                "command:review"
            );
        }
    }
    #[test]
    fn restoring_mentions_preserves_same_names_quoted_paths_and_leading_command() {
        let root = Path::new("/project");
        let mut link = file("/real/src/file.rs");
        link.source_path = Some(root.join("link/file.rs"));
        let files = [
            file("/project/src/file.rs"),
            file("/project/dir 2/file.rs"),
            file("/project/src/file"),
            link,
        ];
        let commands = [SlashCommand {
            name: "review".into(),
            hint: "".into(),
            description: "".into(),
        }];
        let text = "/review @src/file.rs @\"dir 2/file.rs\" @link/file.rs @other/file.rs";
        let restored = draft_content(text.into(), Some(root), &files, &commands);
        let ids: Vec<_> = restored
            .tokens()
            .iter()
            .map(|s| s.token().id().as_ref())
            .collect();
        assert_eq!(
            ids,
            [
                "command:review",
                "/project/src/file.rs",
                "/project/dir 2/file.rs",
                "/project/link/file.rs"
            ]
        );
        for s in restored.tokens() {
            assert_eq!(&text[s.range()], s.token().text().as_ref());
        }
    }

    #[test]
    fn tab_into_a_folder_preserves_unicode_and_spaces_in_the_next_query() {
        for name in ["目录/", "two words/", "a \"quoted\"/"] {
            let typed = format!("前文 {}子", matching::folder_prefix(name));
            let trigger = matching::trigger(&typed, typed.len()).unwrap();
            assert_eq!(trigger.kind, Kind::Mention);
            assert_eq!(trigger.query, format!("{name}子"));
        }
    }
}
