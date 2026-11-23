//! Session-owned import queues continue on the window owner when a split pane closes.
use super::*;
use fastvibe_core::attachment::{
    Attachment, AttachmentKind, ImportedAttachment, MAX_DRAFT_ATTACHMENTS, image_thumbnail,
};
use gpui_kit::component::FocusableExt;
use std::{cell::RefCell, collections::VecDeque, rc::Rc, sync::Arc};

enum Source {
    Path(PathBuf),
    ClipboardImage(Image),
    Text(String),
}

impl Source {
    fn name(&self) -> String {
        match self {
            Self::Path(path) => path
                .file_name()
                .unwrap_or(path.as_os_str())
                .to_string_lossy()
                .into_owned(),
            Self::ClipboardImage(image) => format!("剪贴板图片.{}", image.format.extension()),
            Self::Text(_) => "粘贴的文本.txt".into(),
        }
    }

    fn import(self, name: String) -> anyhow::Result<ImportedAttachment> {
        match self {
            Self::Path(path) => ImportedAttachment::from_path(&path),
            Self::ClipboardImage(image) => {
                ImportedAttachment::image(name, image.format.mime_type(), image.bytes)
            }
            Self::Text(text) => ImportedAttachment::text(name, text),
        }
    }
}

enum JobState {
    Queued(Source),
    Reading,
    Failed(String),
}

struct Job {
    key: Uuid,
    name: String,
    state: JobState,
}

/// Exact draft for which the user already pressed Send. Import keeps each
/// tile's ID when it moves from the reading queue into the persisted draft.
#[derive(PartialEq, Eq, Debug)]
struct AttachmentDraft {
    text: String,
    ids: Vec<Uuid>,
}

impl AttachmentDraft {
    fn matches(&self, editor_text: &str, saved: &fastvibe_core::Session) -> bool {
        self.text == editor_text
            && self.text == saved.draft
            && self
                .ids
                .iter()
                .copied()
                .eq(saved.draft_attachments.iter().map(|a| a.id))
    }
}

struct AfterImports {
    pane: WeakEntity<App>,
    editor: EntityId,
    draft: AttachmentDraft,
}

#[derive(Default)]
pub(super) struct Queues {
    sessions: HashMap<Uuid, Vec<Job>>,
    running: HashSet<Uuid>,
    after_imports: HashMap<Uuid, AfterImports>,
}
pub(super) type Imports = Rc<RefCell<Queues>>;

impl Queues {
    pub(super) fn cancel_deferred_sends(&mut self) {
        self.after_imports.clear();
    }
    fn remove(&mut self, session: Uuid, key: Uuid) {
        if let Some(jobs) = self.sessions.get_mut(&session) {
            jobs.retain(|job| job.key != key);
            if jobs.is_empty() {
                self.sessions.remove(&session);
            }
        }
    }

    fn take_ready_send(&mut self, session: Uuid) -> Option<AfterImports> {
        if self.sessions.contains_key(&session) {
            return None;
        }
        self.after_imports.remove(&session)
    }

    fn next(&mut self, session: Uuid) -> Option<(Uuid, String, Source)> {
        let job = self
            .sessions
            .get_mut(&session)?
            .iter_mut()
            .find(|job| matches!(job.state, JobState::Queued(_)))?;
        let JobState::Queued(source) = std::mem::replace(&mut job.state, JobState::Reading) else {
            unreachable!()
        };
        Some((job.key, job.name.clone(), source))
    }
}

#[derive(Default)]
pub(super) struct Thumbnails {
    reading: RefCell<HashSet<Uuid>>,
    // Cache failed thumbnails as well. A deleted/corrupt blob must not trigger a render loop.
    images: RefCell<VecDeque<(Uuid, Option<Arc<Image>>)>>,
}

impl App {
    fn attachment_draft(&self, text: &str) -> AttachmentDraft {
        let mut ids = self
            .controller
            .active()
            .into_iter()
            .flat_map(|s| s.draft_attachments.iter().map(|a| a.id))
            .collect::<Vec<_>>();
        ids.extend(self.pending_attachments().into_iter().map(|(id, _)| id));
        AttachmentDraft {
            text: text.to_owned(),
            ids,
        }
    }

    pub(super) fn wait_for_attachments(
        &mut self,
        text: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = self.controller.snapshot.active_session else {
            return;
        };
        let draft = self.attachment_draft(text);
        let mut queues = self.attachment_imports.borrow_mut();
        if queues
            .sessions
            .get(&session)
            .is_some_and(|jobs| jobs.iter().any(|j| matches!(j.state, JobState::Failed(_))))
        {
            drop(queues);
            self.report("请先移除导入失败的附件，再发送消息", w, cx);
            return;
        }
        queues.after_imports.insert(
            session,
            AfterImports {
                pane: cx.weak_entity(),
                editor: self.draft.entity_id(),
                draft,
            },
        );
        cx.notify();
    }

    pub(super) fn attachment_text_changed(&self, session: Uuid, text: &str) {
        let mut queues = self.attachment_imports.borrow_mut();
        if queues
            .after_imports
            .get(&session)
            .is_some_and(|pending| pending.draft.text != text)
        {
            queues.after_imports.remove(&session);
        }
    }

    pub(super) fn leave_attachment_draft(&self) {
        let editor = self.draft.entity_id();
        self.attachment_imports
            .borrow_mut()
            .after_imports
            .retain(|_, pending| pending.editor != editor);
    }

    fn finish_attachment_send(&mut self, session: Uuid, w: &mut Window, cx: &mut Context<Self>) {
        let pending = self
            .attachment_imports
            .borrow_mut()
            .take_ready_send(session);
        let Some(pending) = pending else { return };
        let deliver = |app: &mut App, w: &mut Window, cx: &mut Context<App>| {
            if app.controller.snapshot.active_session != Some(session)
                || app.page.is_some()
                || app.draft.entity_id() != pending.editor
            {
                return;
            }
            match app.controller.repo.session(session) {
                Ok(saved) if pending.draft.matches(&app.draft.read(cx).value(), &saved) => {
                    app.submit(w, cx)
                }
                Ok(_) => {}
                Err(e) => app.report(e, w, cx),
            }
        };
        if pending.pane.entity_id() == cx.entity_id() {
            deliver(self, w, cx);
        } else {
            let _ = pending.pane.update(cx, |app, cx| deliver(app, w, cx));
        }
    }

    pub(super) fn imports_pending(&self) -> bool {
        self.controller
            .snapshot
            .active_session
            .is_some_and(|s| self.attachment_imports.borrow().sessions.contains_key(&s))
    }

    pub(super) fn has_draft_attachments(&self) -> bool {
        self.controller
            .active()
            .is_some_and(|s| !s.draft_attachments.is_empty())
    }

    pub(super) fn pending_attachments(&self) -> Vec<(Uuid, String)> {
        let pending = self.attachment_imports.borrow();
        self.controller
            .snapshot
            .active_session
            .and_then(|s| pending.sessions.get(&s))
            .into_iter()
            .flatten()
            .map(|job| (job.key, job.name.clone()))
            .collect()
    }

    pub(super) fn pending_attachment_error(&self, key: Uuid) -> Option<String> {
        let pending = self.attachment_imports.borrow();
        pending
            .sessions
            .get(&self.controller.snapshot.active_session?)?
            .iter()
            .find_map(|job| match &job.state {
                JobState::Failed(error) if job.key == key => Some(error.clone()),
                _ => None,
            })
    }

    pub(super) fn cancel_pending_attachment(&mut self, key: Uuid, cx: &mut Context<Self>) {
        if let Some(session) = self.controller.snapshot.active_session {
            let mut queues = self.attachment_imports.borrow_mut();
            queues.after_imports.remove(&session);
            queues.remove(session, key);
            cx.notify();
        }
    }

    pub(super) fn attach_paths(
        &mut self,
        paths: Vec<PathBuf>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.queue_attachments(paths.into_iter().map(Source::Path), w, cx);
    }
    pub(super) fn attach_clipboard_image(
        &mut self,
        image: Image,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.queue_attachments([Source::ClipboardImage(image)], w, cx);
    }
    pub(super) fn attach_clipboard_text(
        &mut self,
        text: String,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.queue_attachments([Source::Text(text)], w, cx);
    }

    fn queue_attachments(
        &mut self,
        sources: impl IntoIterator<Item = Source>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut sources = sources.into_iter().peekable();
        if sources.peek().is_none() {
            return;
        }
        let Some(session) = self.ensure_composer_session(w, cx) else {
            return;
        };
        let ready = self
            .controller
            .active()
            .map_or(0, |s| s.draft_attachments.len());
        let start = {
            let mut pending = self.attachment_imports.borrow_mut();
            pending.after_imports.remove(&session);
            let jobs = pending.sessions.entry(session).or_default();
            let remaining = MAX_DRAFT_ATTACHMENTS.saturating_sub(ready + jobs.len());
            jobs.extend(sources.by_ref().take(remaining).map(|source| Job {
                key: Uuid::new_v4(),
                name: source.name(),
                state: JobState::Queued(source),
            }));
            if sources.next().is_some() {
                w.push_notification(
                    Notification::info(format!(
                        "每条消息最多可添加 {MAX_DRAFT_ATTACHMENTS} 个附件"
                    )),
                    cx,
                );
            }
            if jobs.is_empty() {
                pending.sessions.remove(&session);
                false
            } else {
                pending.running.insert(session)
            }
        };
        if start {
            let owner = self.panes.host().unwrap_or_else(|| cx.weak_entity());
            w.defer(cx, move |w, cx| {
                let _ = owner.update(cx, |app, cx| app.read_next_attachment(session, w, cx));
            });
        }
        cx.notify();
    }

    fn read_next_attachment(&mut self, session: Uuid, w: &mut Window, cx: &mut Context<Self>) {
        let next = self.attachment_imports.borrow_mut().next(session);
        let Some((key, name, source)) = next else {
            self.attachment_imports
                .borrow_mut()
                .running
                .remove(&session);
            self.finish_attachment_send(session, w, cx);
            return;
        };
        let task = cx.background_spawn(async move { source.import(name) });
        cx.spawn_in(w, async move |owner, cx| {
            let result = task.await;
            let _ = owner.update_in(cx, |app, w, cx| {
                let mut queues = app.attachment_imports.borrow_mut();
                // Removing the tile while the file was being read cancels the commit.
                if let Some(job) = queues
                    .sessions
                    .get_mut(&session)
                    .and_then(|jobs| jobs.iter_mut().find(|job| job.key == key))
                {
                    match result.and_then(|mut import| {
                        import.attachment.id = key;
                        app.controller
                            .repo
                            .add_draft_attachments(session, &[import])
                    }) {
                        Ok(()) => queues.remove(session, key),
                        Err(error) => {
                            job.state = JobState::Failed(error.to_string());
                            queues.after_imports.remove(&session);
                        }
                    }
                }
                drop(queues);
                app.reload_pane(w, cx);
                app.refresh_pane_views(Some(session), false, w, cx);
                app.read_next_attachment(session, w, cx);
            });
        })
        .detach();
    }

    pub(super) fn remove_attachment(&mut self, id: Uuid, w: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.controller.snapshot.active_session else {
            return;
        };
        match self.controller.repo.remove_draft_attachment(session, id) {
            Ok(()) => {
                self.attachment_imports
                    .borrow_mut()
                    .after_imports
                    .remove(&session);
                self.reload_pane(w, cx);
                self.catalog_changed(w, cx);
            }
            Err(error) => self.report(error, w, cx),
        }
    }

    pub(super) fn load_draft_thumbnails(&self, cx: &Context<Self>) {
        for attachment in self
            .controller
            .active()
            .into_iter()
            .flat_map(|s| &s.draft_attachments)
        {
            if attachment.kind == AttachmentKind::Image {
                self.load_attachment_image(attachment.id, cx);
            }
        }
    }

    pub(super) fn attachment_image(&self, id: Uuid) -> Option<Arc<Image>> {
        self.thumbnails
            .images
            .borrow()
            .iter()
            .find(|(key, _)| *key == id)?
            .1
            .clone()
    }

    pub(super) fn load_attachment_image(&self, id: Uuid, cx: &Context<Self>) {
        let mut images = self.thumbnails.images.borrow_mut();
        if let Some(index) = images.iter().position(|(key, _)| *key == id) {
            let entry = images.remove(index).unwrap();
            images.push_back(entry);
            return;
        }
        if !self.thumbnails.reading.borrow_mut().insert(id) {
            return;
        }
        let path = data_path();
        let task = cx.background_spawn(async move {
            let bytes = Repository::open_reader(path)?.attachment_bytes(id)?;
            image_thumbnail(&bytes)
                .map(|thumb| Arc::new(Image::from_bytes(ImageFormat::Png, thumb)))
        });
        cx.spawn(async move |weak, cx| {
            let image = task.await.ok();
            let _ = weak.update(cx, |app, cx| {
                app.thumbnails.reading.borrow_mut().remove(&id);
                let mut images = app.thumbnails.images.borrow_mut();
                images.push_back((id, image));
                if images.len() > 128 {
                    images.pop_front();
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn open_attachment(
        &mut self,
        attachment: &Attachment,
        sent: Option<viewer::Place>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_attachment_at(attachment, sent, None, w, cx);
    }

    pub(super) fn open_attachment_at(
        &mut self,
        attachment: &Attachment,
        sent: Option<viewer::Place>,
        lines: Option<(usize, usize)>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if attachment.kind == AttachmentKind::File {
            let root = sent
                .as_ref()
                .and_then(|p| self.controller.repo.run_directory(p.run).ok().flatten())
                .or_else(|| self.working_directory().map(Path::to_owned));
            if let Some(root) = root
                && let Some(path) = attachment.relative_path(&root)
            {
                self.show_mentioned_file(&root, path, lines, cx);
                return;
            }
        }
        if matches!(
            attachment.kind,
            AttachmentKind::File | AttachmentKind::Directory
        ) {
            if let Some(path) = &attachment.path
                && path.exists()
            {
                cx.reveal_path(path);
            } else {
                self.report("附件路径已移动或被删除", w, cx);
            }
            return;
        }
        if attachment.kind == AttachmentKind::Image {
            viewer::open(
                &cx.weak_entity(),
                viewer::Item::Attachment(sent, attachment.clone()),
                w,
                cx,
            );
            return;
        }
        let name = attachment.name.clone();
        let draft = self
            .controller
            .active()
            .filter(|s| {
                attachment.kind == AttachmentKind::Text
                    && s.draft_attachments.iter().any(|a| a.id == attachment.id)
            })
            .map(|s| (cx.weak_entity(), s.id, attachment.id));
        let viewer = cx.new(|cx| AttachmentViewer::load(attachment.clone(), cx));
        w.open_dialog(cx, move |dialog, _, _| {
            let dialog = dialog
                .title(name.clone())
                .width(px(672.))
                .child(viewer.clone());
            if let Some((owner, session, id)) = draft.clone() {
                dialog.footer(
                    Button::new("expand-draft-text")
                        .focus_ring(false)
                        .label("将文本放回输入框")
                        .on_click(move |_, w, cx| {
                            let _ = owner.update(cx, |app, cx| {
                                if app.controller.snapshot.active_session != Some(session) {
                                    w.close_dialog(cx);
                                    return;
                                }
                                let current = app.draft.read(cx).value().to_string();
                                match app.controller.repo.expand_draft_text(session, id, current) {
                                    Ok(draft) => {
                                        app.input_history = None;
                                        w.close_dialog(cx);
                                        let content = app.restored_input(draft);
                                        app.draft.update(cx, |editor, cx| {
                                            editor.set_value(content, w, cx);
                                            editor.focus(w, cx);
                                        });
                                        app.reload_pane(w, cx);
                                        app.catalog_changed(w, cx);
                                    }
                                    Err(e) => app.report(e, w, cx),
                                }
                            });
                        }),
                )
            } else {
                dialog
            }
        });
    }
}

struct AttachmentViewer {
    text: Option<Result<SharedString, String>>,
}
impl AttachmentViewer {
    fn load(attachment: Attachment, cx: &Context<Self>) -> Self {
        let path = data_path();
        let read = cx.background_spawn(async move {
            let bytes = Repository::open_reader(path)?.attachment_bytes(attachment.id)?;
            anyhow::Ok(SharedString::from(String::from_utf8(bytes)?))
        });
        cx.spawn(async move |view, cx| {
            let text = read.await.map_err(|e| e.to_string());
            let _ = view.update(cx, |view, cx| {
                view.text = Some(text);
                cx.notify();
            });
        })
        .detach();
        Self { text: None }
    }
}
impl Render for AttachmentViewer {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        match &self.text {
            None => div().p_4().child(Spinner::new()).into_any_element(),
            Some(Err(error)) => div().p_4().child(error.clone()).into_any_element(),
            Some(Ok(text)) => div()
                .id("attachment-text-preview")
                .max_h((window.viewport_size().height * 0.65).min(px(600.)))
                .overflow_y_scroll()
                .child(gpui_kit::base::SelectableText::new(
                    "attachment-text",
                    text.clone(),
                ))
                .into_any_element(),
        }
    }
}

pub(super) fn file_size(bytes: u64) -> String {
    match bytes {
        n if n >= 1024 * 1024 => format!("{:.1} MB", n as f64 / (1024. * 1024.)),
        n if n >= 1024 => format!("{:.1} KB", n as f64 / 1024.),
        n => format!("{n} B"),
    }
}

#[cfg(test)]
mod tests {
    use super::{
        AfterImports, AttachmentDraft, ImportedAttachment, Job, JobState, Queues, Repository, Uuid,
        WeakEntity,
    };

    #[test]
    fn deferred_send_requires_the_same_persisted_text_and_files() -> anyhow::Result<()> {
        let repo = Repository::memory()?;
        let project = repo.add_project(std::env::current_dir()?)?;
        let chat = repo.create_session(project)?;
        let text = "review these files";
        repo.draft(chat, text.into())?;
        let first = ImportedAttachment::text("one", "first".into())?;
        let next = ImportedAttachment::text("two", "second".into())?;
        let draft = AttachmentDraft {
            text: text.into(),
            ids: vec![first.attachment.id, next.attachment.id],
        };
        repo.add_draft_attachments(chat, &[first])?;
        assert!(!draft.matches(text, &repo.session(chat)?));
        repo.add_draft_attachments(chat, std::slice::from_ref(&next))?;
        assert!(draft.matches(text, &repo.session(chat)?));
        assert!(!draft.matches("edited locally", &repo.session(chat)?));
        repo.draft(chat, "from another pane".into())?;
        assert!(!draft.matches(text, &repo.session(chat)?));
        repo.draft(chat, text.into())?;
        repo.remove_draft_attachment(chat, next.attachment.id)?;
        let replacement = ImportedAttachment::text("two", "second".into())?;
        repo.add_draft_attachments(chat, &[replacement])?;
        assert!(!draft.matches(text, &repo.session(chat)?));
        Ok(())
    }

    #[test]
    fn import_completion_consumes_only_the_waiting_chat_once() {
        let mut queue = Queues::default();
        let chat = Uuid::new_v4();
        let other = Uuid::new_v4();
        let file = Uuid::new_v4();
        let pending = || AfterImports {
            pane: WeakEntity::new_invalid(),
            editor: 1u64.into(),
            draft: AttachmentDraft {
                text: String::new(),
                ids: vec![file],
            },
        };
        queue.sessions.insert(
            chat,
            vec![Job {
                key: file,
                name: "one".into(),
                state: JobState::Reading,
            }],
        );
        queue.after_imports.insert(chat, pending());
        queue.after_imports.insert(other, pending());
        assert!(queue.take_ready_send(chat).is_none());
        queue.remove(chat, file);
        assert!(queue.take_ready_send(chat).is_some());
        assert!(queue.take_ready_send(chat).is_none());
        assert!(queue.after_imports.contains_key(&other));
        queue.cancel_deferred_sends();
        assert!(queue.take_ready_send(other).is_none());
    }
}
