//! Gallery order follows the same projected rows and content-block boundaries as the transcript.
use super::*;
use fastvibe_app::presentation::{
    MessagePart, StepItem, display_message_blocks,
    pictures::{MarkdownPictures, NamedPreview, ToolPictures, block_picture, carried_positions},
};
use fastvibe_core::{
    Role,
    attachment::AttachmentKind,
    harness::model::{ContentBlock, Resource, ResourceSource, ViewState},
    repository::{RunView, ViewCursor},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::ui) enum Entry {
    Prompt(MessagePart),
    Message(MessagePart),
    Tool(usize),
    Output(usize),
    Thought(MessagePart),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::ui) struct Place {
    pub run: Uuid,
    pub entry: Entry,
    blocks: Vec<usize>,
}
impl Place {
    pub(in crate::ui) fn new(run: Uuid, entry: Entry) -> Self {
        Self {
            run,
            entry,
            blocks: vec![],
        }
    }
    pub(in crate::ui) fn child(&self, index: usize) -> Self {
        let mut child = self.clone();
        child.blocks.push(index);
        child
    }
    /// Markdown file links keep their identity when streaming inserts another image before them.
    /// The source path distinguishes files in the same block. Embedded images keep their ordinal.
    pub(in crate::ui) fn markdown(&self, index: usize, picture: &Picture) -> Self {
        if matches!(picture.source, PictureSource::File(_)) {
            self.clone()
        } else {
            self.child(index)
        }
    }
    pub(in crate::ui) fn is_prose(&self) -> bool {
        matches!(
            self.entry,
            Entry::Prompt(_) | Entry::Message(_) | Entry::Thought(_)
        )
    }
    pub(in crate::ui) fn positions(
        &self,
        pictures: Vec<(Vec<usize>, Picture)>,
    ) -> Vec<(Place, Picture)> {
        pictures
            .into_iter()
            .map(|(path, picture)| {
                let mut place = self.clone();
                place.blocks.extend(path);
                (place, picture)
            })
            .collect()
    }
}

/// Folded thumbnails use the exact same locations as the corresponding expanded tool results.
pub(in crate::ui) fn step_pictures(view: &ViewState, item: &StepItem) -> Vec<(Place, Picture)> {
    let run = item.run_id();
    match item {
        StepItem::Tool { index, .. } => Place::new(run, Entry::Tool(*index))
            .positions(ToolPictures::positions(&view.tools[*index].value).pictures),
        StepItem::ToolOutput { index, .. } => Place::new(run, Entry::Output(*index))
            .positions(carried_positions(&view.messages[*index].value.blocks)),
        _ => vec![],
    }
}

enum Pending {
    Media(Item),
    Markdown(Place, String, bool),
    Prompt(Place, Vec<ContentBlock>, bool),
}
#[derive(Default)]
pub(super) struct Turn(Vec<Pending>);

impl Turn {
    pub fn capture(run: &RunView, rows: &[DisplayRow]) -> Self {
        let mut turn = Self::default();
        let view = &run.view;
        for row in rows {
            match row {
                DisplayRow::Message { parts, .. } => {
                    for group in parts.chunk_by(|a, b| a.shares_message(b, view)) {
                        let first = group[0];
                        let message = &view.messages[first.message].value;
                        if !group.iter().any(|p| {
                            may_show_picture(&view.messages[p.message].value.blocks[p.block])
                        }) {
                            continue;
                        }
                        let blocks = display_message_blocks(view, group);
                        if message.role == Role::User {
                            turn.0.push(Pending::Prompt(
                                Place::new(run.run_id, Entry::Prompt(first)),
                                blocks,
                                first.message == 0 || message.id.starts_with("fastvibe-steer:"),
                            ));
                        } else {
                            let live = !view.messages[group.last().unwrap().message].value.final_;
                            turn.blocks(
                                &Place::new(run.run_id, Entry::Message(first)),
                                &blocks,
                                live,
                            );
                        }
                    }
                }
                DisplayRow::StepGroup { items, .. } => {
                    for item in items {
                        turn.step(view, item);
                    }
                }
                DisplayRow::Interaction {
                    tool: Some(index), ..
                } => {
                    turn.step(
                        view,
                        &StepItem::Tool {
                            run_id: run.run_id,
                            index: *index,
                        },
                    );
                }
                _ => {}
            }
        }
        turn
    }

    fn blocks(&mut self, parent: &Place, blocks: &[ContentBlock], live: bool) {
        visit_blocks(parent, blocks, &mut |place, block| {
            if let ContentBlock::Text { text, .. } = block {
                if place.is_prose() {
                    self.0.push(Pending::Markdown(place, text.clone(), live));
                }
            } else if let Some(page) = carried_item(place, block) {
                self.0.push(Pending::Media(page));
            }
        });
    }
    fn step(&mut self, view: &ViewState, item: &StepItem) {
        let run = item.run_id();
        match item {
            StepItem::ForwardedPrompt { part, .. } => {
                let m = &view.messages[part.message].value;
                self.blocks(
                    &Place::new(run, Entry::Message(*part)),
                    std::slice::from_ref(&m.blocks[part.block]),
                    !m.final_,
                );
            }
            StepItem::Thinking {
                message_index,
                block_index,
                ..
            } => {
                let m = &view.messages[*message_index].value;
                if let ContentBlock::Thinking { text, .. } = &m.blocks[*block_index]
                    && MarkdownPictures::may_contain(text)
                {
                    let place = Place::new(
                        run,
                        Entry::Thought(MessagePart {
                            message: *message_index,
                            block: *block_index,
                        }),
                    );
                    self.0
                        .push(Pending::Markdown(place, text.clone(), !m.final_));
                }
            }
            StepItem::Tool { index, .. } => {
                let place = Place::new(run, Entry::Tool(*index));
                let tool = &view.tools[*index].value;
                self.blocks(&place, &tool.output, false);
                let pictures = ToolPictures::positions(tool);
                let located = place.positions(pictures.pictures);
                for preview in pictures.previews {
                    let page = match preview {
                        NamedPreview::Picture(i) => {
                            let (p, picture) = &located[i];
                            Item::Reply(p.clone(), picture.clone())
                        }
                        NamedPreview::Playable(
                            path,
                            kind @ fastvibe_app::presentation::pictures::PlaybackKind::Video,
                        ) => Item::Video(place.clone(), Clip::file(path, kind)),
                        NamedPreview::Playable(..) => continue,
                    };
                    self.0.push(Pending::Media(page));
                }
            }
            StepItem::ToolOutput { index, .. } => {
                self.blocks(
                    &Place::new(run, Entry::Output(*index)),
                    &view.messages[*index].value.blocks,
                    false,
                );
            }
            _ => {}
        }
    }

    /// Local paths are checked by metadata on a worker. Loading image bytes waits for selection.
    pub fn resolve(self, repo: &Repository, run: Uuid) -> anyhow::Result<Vec<Item>> {
        let mut pages = vec![];
        let mut sent = None;
        for pending in self.0 {
            match pending {
                Pending::Media(item) => pages.push(item),
                Pending::Markdown(place, text, live) => {
                    let source = transcript::picture_markdown_source(&text, live, true);
                    let document = MarkdownPictures::collect(&source);
                    for item in document.viewer_items {
                        match item {
                            NamedPreview::Picture(i) => {
                                let p = &document.pictures[i];
                                pages.push(Item::Reply(place.markdown(i, p), p.clone()));
                            }
                            NamedPreview::Playable(path, kind) => {
                                pages.push(Item::Video(place.clone(), Clip::file(path, kind)))
                            }
                        }
                    }
                }
                Pending::Prompt(place, mut blocks, eligible) => {
                    if eligible
                        && blocks
                            .iter()
                            .any(|b| transcript::attachment_id(b).is_some())
                    {
                        if sent.is_none() {
                            sent = Some(repo.sent_attachments(run)?);
                        }
                        let tiles = transcript::take_sent_attachments(
                            &mut blocks,
                            sent.as_deref().unwrap_or_default(),
                        );
                        pages.extend(
                            tiles
                                .into_iter()
                                .filter(|a| a.kind == AttachmentKind::Image)
                                .map(|a| Item::Attachment(Some(place.clone()), a)),
                        );
                    }
                    visit_blocks(&place, &blocks, &mut |at, block| {
                        if let Some(page) = carried_item(at, block) {
                            pages.push(page);
                        }
                    });
                }
            }
        }
        let relative = pages.iter().any(|page| {
            page.file()
                .is_some_and(|(p, run)| run.is_some() && p.is_relative())
        });
        let directory = if relative {
            repo.run_directory(run)?
        } else {
            None
        };
        pages.retain(|page| match page {
            Item::Reply(_, p) => p.source.available(directory.as_deref()),
            Item::Video(_, c) => c.available(directory.as_deref()),
            Item::Attachment(..) => true,
        });
        Ok(pages)
    }
}
fn visit_blocks(
    parent: &Place,
    blocks: &[ContentBlock],
    visit: &mut impl FnMut(Place, &ContentBlock),
) {
    for (i, block) in blocks.iter().enumerate() {
        if !may_show_picture(block) {
            continue;
        }
        let at = parent.child(i);
        if let ContentBlock::File(Resource {
            source: ResourceSource::Content(children),
            ..
        }) = block
        {
            visit_blocks(&at, children, visit);
        } else {
            visit(at, block);
        }
    }
}

fn carried_item(place: Place, block: &ContentBlock) -> Option<Item> {
    if let Some(picture) = block_picture(block) {
        return Some(Item::Reply(place, picture));
    }
    if let Some(clip) = Clip::video_block(block) {
        return Some(Item::Video(place, clip));
    }
    None
}

fn may_show_picture(block: &ContentBlock) -> bool {
    match block {
        ContentBlock::Text { text, .. } => MarkdownPictures::may_contain(text),
        ContentBlock::Image(_) | ContentBlock::File(_) => true,
        _ => false,
    }
}

#[derive(Default)]
pub(super) struct ThreadIndex {
    cursor: Option<ViewCursor>,
    turns: HashMap<Uuid, (Option<i64>, Vec<Item>)>,
    draft: Vec<Attachment>,
}
pub(super) struct Update {
    cursor: ViewCursor,
    order: Vec<Uuid>,
    changed: Vec<(Uuid, Option<i64>, Turn)>,
    draft: Vec<Attachment>,
}
impl ThreadIndex {
    pub fn changes(
        &self,
        controller: &Controller,
        rows: &[DisplayRow],
        session: Uuid,
    ) -> Option<Update> {
        let chat = controller.active().filter(|s| s.id == session)?;
        let view = controller
            .view
            .as_ref()
            .filter(|v| v.cursor.session_id == session)?;
        let draft: Vec<_> = chat
            .draft_attachments
            .iter()
            .filter(|a| a.kind == AttachmentKind::Image)
            .cloned()
            .collect();
        if self.cursor == Some(view.cursor) && self.draft == draft {
            return None;
        }
        let mut remaining = rows;
        let mut changed = vec![];
        for run in &view.runs {
            let count = remaining
                .iter()
                .take_while(|r| r.run_id() == run.run_id)
                .count();
            let (turn_rows, rest) = remaining.split_at(count);
            remaining = rest;
            let revision = controller.turn_revision(run.run_id);
            if self
                .turns
                .get(&run.run_id)
                .is_none_or(|(cached, _)| *cached != revision)
            {
                changed.push((run.run_id, revision, Turn::capture(run, turn_rows)));
            }
        }
        Some(Update {
            cursor: view.cursor,
            order: view.runs.iter().map(|r| r.run_id).collect(),
            changed,
            draft,
        })
    }

    pub fn apply(&mut self, update: Resolved, selected: &Item) -> (Vec<Item>, usize) {
        self.cursor = Some(update.cursor);
        self.draft = update.draft;
        self.turns.extend(update.turns);
        let keep: HashSet<_> = update.order.iter().copied().collect();
        self.turns.retain(|id, _| keep.contains(id));
        let mut pages: Vec<_> = update
            .order
            .iter()
            .filter_map(|id| self.turns.get(id))
            .flat_map(|(_, pages)| pages.iter().cloned())
            .collect();
        pages.extend(
            self.draft
                .iter()
                .cloned()
                .map(|a| Item::Attachment(None, a)),
        );
        let index = pages
            .iter()
            .position(|item| item.same_page(selected))
            .unwrap_or_else(|| {
                pages.push(selected.clone());
                pages.len() - 1
            });
        (pages, index)
    }
}
pub(super) struct Resolved {
    cursor: ViewCursor,
    order: Vec<Uuid>,
    turns: HashMap<Uuid, (Option<i64>, Vec<Item>)>,
    draft: Vec<Attachment>,
}
impl Update {
    pub fn resolve(self, repo: &Repository) -> anyhow::Result<Resolved> {
        let mut turns = HashMap::new();
        for (run, revision, turn) in self.changed {
            turns.insert(run, (revision, turn.resolve(repo, run)?));
        }
        Ok(Resolved {
            cursor: self.cursor,
            order: self.order,
            turns,
            draft: self.draft,
        })
    }
}

#[cfg(test)]
mod tests;
