//! Reading positions and literal in-chat search over the visible conversation.
use super::{DisplayRow, MessagePart, StepItem, TerminalReport};
use fastvibe_core::{
    Role,
    harness::model::{ContentBlock, MessageView, Scoped},
    repository::{ConversationDocument, ConversationRun, RunView, SessionView, ViewCursor},
};
use icu_normalizer::DecomposingNormalizerBorrowed;
use icu_properties::{
    CodePointMapData,
    props::{GeneralCategory, GeneralCategoryGroup},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    ops::Range,
};
use uuid::Uuid;

const MATCH_LIMIT: usize = 500;
const HIGHLIGHT_LIMIT: usize = 2000;

/// Stable across regrouping and scrolling. Native message ids are scoped to their run and owner.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct OutlineId {
    pub run_id: Uuid,
    pub message_id: String,
    session: Option<String>,
    agent: Option<String>,
    parent: Option<String>,
    user: bool,
}
impl OutlineId {
    pub fn of(run_id: Uuid, scoped: &Scoped<MessageView>) -> Self {
        let s = &scoped.scope;
        let m = &scoped.value;
        let user = m.role == Role::User;
        // Claude streams separate content blocks under one native message. Codex
        // and older snapshots may only carry an item id in the normalized message.
        let id = if user {
            &m.id
        } else {
            s.message_id.as_ref().unwrap_or(&m.id)
        };
        Self {
            run_id,
            message_id: id.clone(),
            user,
            session: s.session_id.clone(),
            agent: s
                .agent_id
                .as_ref()
                .filter(|id| Some(*id) != s.session_id.as_ref())
                .cloned(),
            parent: s.parent_tool_use_id.clone(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutlineEntry {
    pub id: OutlineId,
    pub row: usize,
    pub message_index: usize,
    pub recallable: bool,
    pub label: String,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutlineMatch {
    pub id: OutlineId,
    pub row: usize,
    pub role: Role,
    pub message_index: usize,
    pub block_index: usize,
    pub in_steps: bool,
    pub snippet: String,
    /// UTF-8 byte ranges in the snippet, including its optional leading ellipsis.
    pub highlights: Vec<Range<usize>>,
    pub group: Option<usize>,
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OutlineGroup {
    pub count: usize,
    pub first_match: Option<usize>,
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OutlineSearch {
    pub matches: Vec<OutlineMatch>,
    pub groups: Vec<OutlineGroup>,
    pub capped: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OutlineQuery {
    words: Vec<String>,
}
impl OutlineQuery {
    pub fn new(input: &str) -> Self {
        Self {
            words: fold(input, None)
                .split_whitespace()
                .map(str::to_owned)
                .collect(),
        }
    }
    pub fn is_searchable(&self) -> bool {
        self.words.iter().flat_map(|w| w.chars()).take(2).count() >= 2
    }

    pub fn is_empty(&self) -> bool {
        self.words.is_empty()
    }

    pub fn words(&self) -> &[String] {
        &self.words
    }

    pub fn snippet(&self, text: &str) -> Option<String> {
        let at = fold(text, None).find(self.words.first()?)?;
        Some(matching_excerpt(text, original_offset(text, at)))
    }

    pub fn matches_folded(&self, text: &str) -> bool {
        self.words.iter().all(|word| text.contains(word))
    }

    /// Match individual terms within the rendered text of an already matching
    /// message. A theme can directly style these sorted, disjoint byte ranges.
    pub fn ranges(&self, text: &str) -> Vec<Range<usize>> {
        if self.is_empty() || text.is_empty() {
            return Vec::new();
        }
        let mut source = Vec::new();
        let folded = if text.is_ascii() {
            text.to_ascii_lowercase()
        } else {
            fold(text, Some(&mut source))
        };
        let mut ranges = Vec::new();
        for word in &self.words {
            for (start, matched) in folded.match_indices(word) {
                let range = if source.is_empty() {
                    start..start + matched.len()
                } else {
                    let last = source[start + matched.len() - 1];
                    let next = source.partition_point(|&at| at <= last);
                    source[start]..source[next]
                };
                ranges.push(range);
                if ranges.len() == HIGHLIGHT_LIMIT {
                    break;
                }
            }
            if ranges.len() == HIGHLIGHT_LIMIT {
                break;
            }
        }
        ranges.sort_unstable_by_key(|r| (r.start, r.end));
        let mut merged: Vec<Range<usize>> = Vec::with_capacity(ranges.len());
        for r in ranges {
            if let Some(last) = merged.last_mut()
                && last.end >= r.start
            {
                last.end = last.end.max(r.end);
            } else {
                merged.push(r);
            }
        }
        merged
    }
}

// Keep an original UTF-8 offset for each normalized byte when mapping highlights.
// Skipped combining marks remain attached to their preceding letter's range.
fn fold(input: &str, mut offsets: Option<&mut Vec<usize>>) -> String {
    if offsets.is_none() && input.is_ascii() {
        return input.to_ascii_lowercase();
    }
    let norm = DecomposingNormalizerBorrowed::new_nfd();
    let category = CodePointMapData::<GeneralCategory>::new();
    let mut folded = String::with_capacity(input.len());
    for (position, c) in input.char_indices() {
        let previous = folded.len();
        if c.is_ascii() {
            folded.push(c.to_ascii_lowercase());
        } else {
            for chr in norm.normalize_iter(std::iter::once(c)) {
                if !GeneralCategoryGroup::Mark.contains(category.get(chr)) {
                    folded.extend(chr.to_lowercase());
                }
            }
        }
        if let Some(map) = offsets.as_deref_mut() {
            map.resize(map.len() + folded.len() - previous, position);
        }
    }
    if let Some(map) = offsets {
        map.push(input.len());
    }
    folded
}

pub fn fold_search_text(input: &str) -> String {
    fold(input, None)
}

fn first_units(text: &str, units: usize) -> &str {
    let mut used = 0;
    for (off, c) in text.char_indices() {
        used += c.len_utf16();
        if used > units {
            return &text[..off];
        }
    }
    text
}

fn label(message: &MessageView) -> String {
    // Only the first 500 UTF-16 units of prompt text contribute to the first-line label.
    let mut prefix = String::new();
    let mut left = 500;
    let mut text_parts = 0;
    for b in &message.blocks {
        if let ContentBlock::Text { text, .. } = b {
            if text_parts > 0 {
                prefix.push('\n');
                left -= 1;
            }
            text_parts += 1;
            let part = first_units(text, left);
            prefix.push_str(part);
            left -= part.encode_utf16().count();
            if left == 0 || part.len() < text.len() {
                break;
            }
        }
    }
    if prefix.is_empty() {
        prefix = message
            .blocks
            .iter()
            .filter_map(|b| match b {
                ContentBlock::Image(r) | ContentBlock::File(r) | ContentBlock::Audio(r) => {
                    r.name.as_deref()
                }
                _ => None,
            })
            .collect::<Vec<_>>()
            .join(", ");
    }
    prefix
        .lines()
        .map(str::trim)
        .find(|s| !s.is_empty())
        .unwrap_or("")
        .chars()
        .take(120)
        .collect()
}

#[derive(Clone, Copy, Debug)]
struct Location {
    row: usize,
    part: MessagePart,
    in_steps: bool,
}
fn visit_parts(
    view: &SessionView,
    rows: &[DisplayRow],
    include_steps: bool,
    mut visit: impl FnMut(&RunView, Location),
) {
    let runs: HashMap<_, _> = view.runs.iter().map(|r| (r.run_id, r)).collect();
    for (row, display) in rows.iter().enumerate() {
        let Some(run) = runs.get(&display.run_id()) else {
            continue;
        };
        match display {
            DisplayRow::Message { parts, .. } => {
                for &part in parts {
                    visit(
                        run,
                        Location {
                            row,
                            part,
                            in_steps: false,
                        },
                    );
                }
            }
            DisplayRow::StepGroup { items, .. } if include_steps => {
                for step in items {
                    if let StepItem::ForwardedPrompt { part, .. } = step {
                        visit(
                            run,
                            Location {
                                row,
                                part: *part,
                                in_steps: true,
                            },
                        );
                    }
                }
            }
            _ => {}
        }
    }
}

/// The idle rail does not need to build or fold any assistant message bodies.
pub fn entries(view: &SessionView, rows: &[DisplayRow]) -> Vec<OutlineEntry> {
    let mut entries = Vec::new();
    update_entries(&mut entries, view, rows, 0);
    entries
}

/// Update the outline starting at the first changed turn. Returns true if its
/// newest user message has just appeared, including an accepted mid-turn follow-up.
pub fn update_entries(
    entries: &mut Vec<OutlineEntry>,
    view: &SessionView,
    rows: &[DisplayRow],
    keep: usize,
) -> bool {
    let mut from = keep.min(rows.len());
    let Some(first) = rows.get(from).map(DisplayRow::run_id) else {
        entries.truncate(entries.partition_point(|e| e.row < from));
        return false;
    };
    while from > 0 && rows[from - 1].run_id() == first {
        from -= 1;
    }
    let mut suffix = Vec::new();
    let mut seen = HashSet::new();
    visit_parts(view, &rows[from..], false, |run, loc| {
        let Some(m) = run.view.messages.get(loc.part.message) else {
            return;
        };
        if m.value.role != Role::User
            || !m.scope.is_root(run.view.remote_session_id.as_deref())
            || !seen.insert((run.run_id, loc.part.message))
        {
            return;
        }
        let report = TerminalReport::from_blocks(&m.value.blocks);
        suffix.push(OutlineEntry {
            id: OutlineId::of(run.run_id, m),
            row: from + loc.row,
            message_index: loc.part.message,
            recallable: report.is_none() && m.value.blocks.iter().any(
                |block| matches!(block, ContentBlock::Text { text, .. } if !text.trim().is_empty()),
            ),
            label: report.map_or_else(|| label(&m.value), |r| r.label().chars().take(120).collect()),
        });
    });
    let unchanged = entries.partition_point(|e| e.row < from);
    let sent = suffix.last().is_some_and(|last| {
        !entries[unchanged..]
            .iter()
            .rev()
            .any(|old| old.id.run_id == last.id.run_id && old.message_index == last.message_index)
    });
    entries.truncate(unchanged);
    entries.extend(suffix);
    sent
}

#[derive(Debug)]
struct Document {
    id: OutlineId,
    role: Role,
    group: Option<usize>,
    text: String,
    folded: String,
    final_: bool,
    parts: Vec<(usize, Location)>,
}
#[derive(Debug, Default)]
pub struct OutlineIndex {
    pub entries: Vec<OutlineEntry>,
    documents: Vec<Document>,
}
/// Only the displayed message text and locations cross into the indexing task.
pub struct OutlineDocuments {
    entries: Vec<OutlineEntry>,
    documents: Vec<Document>,
}

impl OutlineDocuments {
    pub fn collect(view: &SessionView, rows: &[DisplayRow]) -> Self {
        let entries = entries(view, rows);
        let groups: HashMap<_, _> = entries
            .iter()
            .enumerate()
            .map(|(i, e)| (&e.id, i))
            .collect();
        let mut current = None;
        let mut ids = HashMap::<OutlineId, usize>::new();
        let mut documents = Vec::<Document>::new();
        visit_parts(view, rows, true, |run, location| {
            let part = location.part;
            let Some(scoped) = run.view.messages.get(part.message) else {
                return;
            };
            let m = &scoped.value;
            if m.role == Role::Tool {
                return;
            }
            let id = OutlineId::of(run.run_id, scoped);
            if let Some(&group) = groups.get(&id) {
                current = Some(group);
            }
            let Some(ContentBlock::Text { text, .. }) = m.blocks.get(part.block) else {
                return;
            };
            let ix = *ids.entry(id.clone()).or_insert_with(|| {
                let ix = documents.len();
                documents.push(Document {
                    id,
                    role: m.role,
                    group: current,
                    text: String::new(),
                    folded: String::new(),
                    final_: true,
                    parts: Vec::new(),
                });
                ix
            });
            let doc = &mut documents[ix];
            if m.role == Role::User && !doc.parts.is_empty() {
                doc.text.push('\n');
            }
            doc.parts.push((doc.text.len(), location));
            if m.role == Role::User
                && let Some(report) = TerminalReport::from_blocks(&m.blocks)
            {
                doc.text.push_str(&report.label());
            } else if m.role == Role::Assistant {
                doc.text.push_str(&super::file_refs::citation_labels(text));
            } else {
                doc.text.push_str(text);
            }
            doc.final_ &= m.role == Role::User || m.final_;
        });
        documents.retain(|d| d.final_ && !d.text.trim().is_empty());
        Self { entries, documents }
    }

    pub fn index(mut self) -> OutlineIndex {
        for doc in &mut self.documents {
            doc.folded = fold(&doc.text, None);
        }
        OutlineIndex {
            entries: self.entries,
            documents: self.documents,
        }
    }
}

/// Index only the text the conversation actually presents, using the same projection as Find.
pub fn conversation_documents(
    session: Uuid,
    source: ConversationRun,
) -> anyhow::Result<Vec<ConversationDocument>> {
    let mut order = Vec::new();
    for event in &source.events {
        super::record_event_order(&mut order, &source.view, event);
    }
    let view = SessionView {
        cursor: ViewCursor {
            session_id: session,
            sequence: 0,
        },
        runs: vec![source.view],
    };
    let rows = super::project_display_rows(&order, Some(&view));
    OutlineDocuments::collect(&view, &rows)
        .documents
        .into_iter()
        .map(|document| {
            Ok(ConversationDocument {
                anchor: serde_json::to_string(&document.id)?,
                folded: fold_search_text(&document.text),
                body: document.text,
            })
        })
        .collect()
}

impl OutlineIndex {
    pub fn new(view: &SessionView, rows: &[DisplayRow]) -> Self {
        OutlineDocuments::collect(view, rows).index()
    }

    pub fn search(&self, input: &str) -> OutlineSearch {
        self.find(&OutlineQuery::new(input))
    }
    pub fn find(&self, query: &OutlineQuery) -> OutlineSearch {
        let mut result = OutlineSearch {
            groups: vec![OutlineGroup::default(); self.entries.len()],
            ..Default::default()
        };
        if !query.is_searchable() {
            return result;
        }
        // The most recent 500 matching messages are returned in reading order.
        for doc in self.documents.iter().rev() {
            if !query.words.iter().all(|w| doc.folded.contains(w)) {
                continue;
            }
            if result.matches.len() == MATCH_LIMIT {
                result.capped = true;
                break;
            }
            let first = original_offset(&doc.text, doc.folded.find(&query.words[0]).unwrap_or(0));
            let location = doc.parts[doc
                .parts
                .partition_point(|(at, _)| *at <= first)
                .saturating_sub(1)]
            .1;
            let snippet = matching_excerpt(&doc.text, first);
            result.matches.push(OutlineMatch {
                id: doc.id.clone(),
                role: doc.role,
                group: doc.group,
                row: location.row,
                message_index: location.part.message,
                block_index: location.part.block,
                in_steps: location.in_steps,
                highlights: query.ranges(&snippet),
                snippet,
            });
        }
        result.matches.reverse();
        for (ix, found) in result.matches.iter().enumerate() {
            if let Some(i) = found.group {
                let g = &mut result.groups[i];
                g.count += 1;
                g.first_match.get_or_insert(ix);
            }
        }
        result
    }
}

fn original_offset(text: &str, folded_offset: usize) -> usize {
    if text.is_ascii() {
        folded_offset
    } else {
        let mut source = Vec::new();
        fold(text, Some(&mut source));
        source[folded_offset]
    }
}

fn matching_excerpt(text: &str, first: usize) -> String {
    let trimmed = text.trim_start();
    excerpt(
        trimmed.trim_end(),
        first.saturating_sub(text.len() - trimmed.len()),
    )
}

fn excerpt(text: &str, at: usize) -> String {
    let mut start = at;
    let mut left = 24;
    for (i, c) in text[..at].char_indices().rev() {
        if c.len_utf16() > left {
            break;
        }
        left -= c.len_utf16();
        start = i;
    }
    let end = at + first_units(&text[at..], 160).len();
    let body = text[start..end]
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    format!(
        "{}{body}{}",
        if start > 0 { "…" } else { "" },
        if end < text.len() { "…" } else { "" }
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::presentation::{RowKind, TimelineEntry, project_display_rows};
    use fastvibe_core::{
        harness::{
            HarnessId, RunState,
            model::{MessagePhase, Resource, ResourceSource, Scope, ViewState},
        },
        repository::ViewCursor,
    };

    fn message(id: &str, role: Role, text: &str) -> Scoped<MessageView> {
        Scoped {
            scope: Scope::default(),
            value: MessageView {
                phase: None,
                id: id.into(),
                role,
                blocks: vec![ContentBlock::text(text)],
                state: RunState::Completed,
                final_: true,
            },
        }
    }
    fn run(messages: Vec<Scoped<MessageView>>) -> RunView {
        RunView {
            directory: None,
            requested_model: "default".into(),
            started_ms: None,
            assistant_ms: None,
            finished_ms: None,
            run_id: Uuid::new_v4(),
            harness: HarnessId::Codex,
            view: ViewState {
                messages,
                state: Some(RunState::Completed),
                ..Default::default()
            },
        }
    }
    fn index(runs: Vec<RunView>) -> (SessionView, Vec<DisplayRow>, OutlineIndex) {
        let view = SessionView {
            cursor: ViewCursor {
                session_id: Uuid::new_v4(),
                sequence: 40,
            },
            runs,
        };
        let timeline = view
            .runs
            .iter()
            .flat_map(|run| {
                (0..run.view.messages.len()).map(|index| TimelineEntry {
                    run_id: run.run_id,
                    kind: RowKind::Message,
                    index,
                })
            })
            .collect::<Vec<_>>();
        let rows = project_display_rows(&timeline, Some(&view));
        let idx = OutlineIndex::new(&view, &rows);
        assert_eq!(entries(&view, &rows), idx.entries);
        (view, rows, idx)
    }

    #[test]
    fn streaming_reuses_the_earlier_outline_and_only_a_new_user_message_signals_a_send() {
        let older = run(vec![message("first", Role::User, "earlier chat")]);
        let current = run(vec![
            message("second", Role::User, "current turn"),
            message("reply", Role::Assistant, "typing"),
        ]);
        let (view, rows, _) = index(vec![older.clone(), current.clone()]);
        let mut outline = entries(&view, &rows);
        let keep = rows
            .iter()
            .position(|r| r.run_id() == current.run_id)
            .unwrap();
        let first_label = outline[0].label.as_ptr();
        let mut streamed = current;
        streamed.view.messages[1].value.blocks = vec![ContentBlock::text("more assistant output")];
        let mut forwarded = message("child", Role::User, "delegated work");
        forwarded.scope.parent_tool_use_id = Some("tool".into());
        streamed.view.messages.push(forwarded);
        let (view, rows, _) = index(vec![older.clone(), streamed.clone()]);
        assert!(!update_entries(&mut outline, &view, &rows, keep));
        assert_eq!(outline, entries(&view, &rows));
        assert_eq!(outline[0].label.as_ptr(), first_label);
        streamed
            .view
            .messages
            .push(message("next", Role::User, "follow-up"));
        let (view, rows, _) = index(vec![older, streamed]);
        assert!(update_entries(&mut outline, &view, &rows, keep));
        assert_eq!(outline, entries(&view, &rows));
        assert!(!update_entries(&mut outline, &view, &rows, keep));
    }

    #[test]
    fn unaccented_case_insensitive_and_terms_return_safe_visible_ranges() {
        let q = OutlineQuery::new(" CAFÉ  蓝 ");
        assert!(q.is_searchable());
        let text = "😀Cafe\u{301} / 蓝 / café";
        assert_eq!(
            q.ranges(text)
                .into_iter()
                .map(|r| &text[r])
                .collect::<Vec<_>>(),
            ["Cafe\u{301}", "蓝", "café"]
        );
        let korean = "쌀밥";
        let q = OutlineQuery::new("싸"); // A substring of one decomposed Hangul syllable.
        assert_eq!(
            q.ranges(korean)
                .iter()
                .map(|r| &korean[r.clone()])
                .collect::<Vec<_>>(),
            ["쌀"]
        );
        for short in ["", "  ", "é", "😀", "\u{301}"] {
            assert!(!OutlineQuery::new(short).is_searchable());
        }
        let repeats = OutlineQuery::new("a a").ranges("aaaa");
        assert_eq!(repeats.len(), 1);
        assert_eq!(repeats[0], 0..4);
    }

    #[test]
    fn prompts_outline_names_and_labels_without_searching_attachment_payloads() {
        let mut file = message("attach", Role::User, "");
        file.value.blocks = vec![
            ContentBlock::Image(Resource {
                source: ResourceSource::Inline {
                    media_type: "image/png".into(),
                    data: "not-visible-data".into(),
                },
                name: Some("résumé.png".into()),
                media_type: None,
                inline_text: None,
            }),
            ContentBlock::File(Resource {
                source: ResourceSource::Path("/hidden/import".into()),
                name: Some("计划.md".into()),
                media_type: None,
                inline_text: None,
            }),
        ];
        let mut forwarded = message("forward", Role::User, "forwarded text");
        forwarded.scope.parent_tool_use_id = Some("child".into());
        let user = message(
            "prompt",
            Role::User,
            &format!("\n   {} \n second line", "🚄".repeat(130)),
        );
        let (_, _, idx) = index(vec![run(vec![file, forwarded, user])]);
        assert_eq!(idx.entries.len(), 2);
        assert!(!idx.entries[0].recallable);
        assert!(idx.entries[1].recallable);
        assert_eq!(idx.entries[1].message_index, 2);
        assert_eq!(idx.entries[0].label, "résumé.png, 计划.md");
        assert_eq!(idx.entries[1].label, "🚄".repeat(120));
        for hidden in ["resume", "hidden", "visible-data", "计划"] {
            assert!(idx.search(hidden).matches.is_empty());
        }
        let found = idx.search("forward");
        assert_eq!(found.groups[0].count, 1);
        assert_eq!(found.matches[0].group, Some(0));
        assert!(found.matches[0].in_steps);
    }

    #[test]
    fn streamed_whitespace_belongs_to_its_message_and_keeps_search_and_copy_in_sync() {
        use crate::presentation::{display_message_blocks, reply_text};
        let fragment = |id, text| {
            let mut part = message(id, Role::Assistant, text);
            part.scope.message_id = Some("answer".into());
            part
        };
        let (chat, rows, outline) = index(vec![run(vec![
            message("tool-a", Role::Tool, "first result"),
            message("blank", Role::Assistant, " \n"),
            message("tool-b", Role::Tool, "second result"),
            fragment("indent", "  "),
            fragment("a", "First line"),
            fragment("break", "\n"),
            message("empty-update", Role::Assistant, "\t"),
            fragment("b", "second line"),
            fragment("trailing", "\n"),
        ])]);
        let [
            DisplayRow::StepGroup { items, .. },
            DisplayRow::Message { parts, run_id },
        ] = &rows[..]
        else {
            panic!("unexpected rows {rows:?}");
        };
        assert_eq!(items.len(), 2);
        let view = &chat.runs[0].view;
        assert_eq!(
            display_message_blocks(view, parts),
            [ContentBlock::text("  First line\nsecond line\n")]
        );
        assert_eq!(reply_text(&rows, *run_id, view), "First line\nsecond line");
        let hits = outline.search("second line");
        assert_eq!(hits.matches.len(), 1);
        assert_eq!(hits.matches[0].row, 1);
        assert_eq!(hits.matches[0].message_index, 7);
    }

    #[test]
    fn selection_and_copy_share_native_message_boundaries_across_stream_fragments() {
        use crate::presentation::display_message_blocks;
        let mut first = message("a-0", Role::Assistant, "Hello ");
        first.scope.message_id = Some("a".into());
        let mut next = message("a-1", Role::Assistant, "there");
        next.scope = first.scope.clone();
        let mut other = message("a-0", Role::Assistant, "separate");
        other.scope.message_id = first.scope.message_id.clone();
        other.scope.parent_tool_use_id = Some("different owner".into());
        let last = message("b", Role::Assistant, "new message");
        let view = run(vec![first, next, other, last]).view;
        let parts = (0..4)
            .map(|message| MessagePart { message, block: 0 })
            .collect::<Vec<_>>();
        let groups = parts
            .chunk_by(|a, b| a.shares_message(b, &view))
            .map(|g| display_message_blocks(&view, g))
            .collect::<Vec<_>>();
        assert_eq!(
            groups,
            ["Hello there", "separate", "new message"].map(|s| vec![ContentBlock::text(s)])
        );
        assert_eq!(
            display_message_blocks(&view, &parts),
            [ContentBlock::text("Hello there\n\nseparate\n\nnew message")]
        );
    }

    #[test]
    fn hello_has_the_same_prompt_and_reply_for_codex_legacy_and_claude() {
        for harness in [HarnessId::Codex, HarnessId::ClaudeCode] {
            let mut reply = message(
                "answer",
                Role::Assistant,
                "Hi! What would you like to work on?",
            );
            reply.scope.session_id = Some("top-level-thread".into());
            if harness == HarnessId::Codex {
                reply.scope.agent_id = reply.scope.session_id.clone();
            }
            let mut run = run(vec![message("prompt", Role::User, "hello"), reply]);
            run.harness = harness;
            run.view.remote_session_id = Some("top-level-thread".into());
            let (view, rows, idx) = index(vec![run]);
            assert!(
                matches!(&rows[..], [DisplayRow::Message{parts:user,..}, DisplayRow::Message{parts:answer,..}] if user[0].message == 0 && answer[0].message == 1)
            );
            assert_eq!(idx.entries.len(), 1);
            assert_eq!(
                crate::presentation::reply_text(&rows, view.runs[0].run_id, &view.runs[0].view),
                "Hi! What would you like to work on?"
            );
        }
    }

    #[test]
    fn assistant_notes_keep_their_row_and_cross_block_native_message_position() {
        let user = message("user", Role::User, "Scan café");
        let mut a = message("part-a", Role::Assistant, "Checking ");
        a.value.phase = Some(MessagePhase::Commentary);
        a.scope.message_id = Some("native-comment".into());
        let mut b = message("part-b", Role::Assistant, "the café");
        b.value.phase = Some(MessagePhase::Commentary);
        b.scope.message_id = a.scope.message_id.clone();
        let mut answer = message("answer", Role::Assistant, "Result at café");
        answer.value.phase = Some(MessagePhase::FinalAnswer);
        let mut pending = message("draft", Role::Assistant, "Streaming café");
        pending.value.final_ = false;
        let (view, rows, idx) = index(vec![
            run(vec![user, a, b, answer]),
            run(vec![
                message("user", Role::User, "other"),
                pending,
                message("tool", Role::Tool, "café tool"),
            ]),
        ]);
        let found = idx.search("cafe");
        assert_eq!(found.matches.len(), 3);
        assert_eq!(
            found.groups,
            vec![
                OutlineGroup {
                    count: 3,
                    first_match: Some(0)
                },
                OutlineGroup::default()
            ]
        );
        let comment = &found.matches[1];
        assert!(!comment.in_steps);
        assert!(matches!(rows[comment.row], DisplayRow::Message { .. }));
        assert_eq!((comment.message_index, comment.block_index), (2, 0));
        assert_eq!(comment.id.message_id, "native-comment");
        assert_eq!(comment.snippet, "Checking the café");
        let both = idx.search("cafe checking");
        assert_eq!(both.matches.len(), 1);
        assert!(idx.search("result checking").matches.is_empty());
        assert_ne!(idx.entries[0].id, idx.entries[1].id);
        let reordered = rows.iter().cloned().rev().collect::<Vec<_>>();
        let rebuilt = entries(&view, &reordered);
        assert_eq!(idx.entries[0].id, rebuilt[1].id);
    }

    #[test]
    fn newest_five_hundred_are_presented_oldest_first_and_counted_once_per_message() {
        let mut messages = vec![message("prompt", Role::User, "Find hits")];
        for i in 0..503 {
            messages.push(message(
                &format!("answer-{i}"),
                Role::Assistant,
                "match match",
            ));
        }
        let (_, _, idx) = index(vec![run(messages)]);
        let found = idx.search("match");
        assert!(found.capped);
        assert_eq!(found.matches.len(), 500);
        assert_eq!(found.matches.first().unwrap().id.message_id, "answer-3");
        assert_eq!(found.matches.last().unwrap().id.message_id, "answer-502");
        assert_eq!(
            found.groups[0],
            OutlineGroup {
                count: 500,
                first_match: Some(0)
            }
        );
    }

    #[test]
    fn snippet_uses_the_first_query_term_and_shrinks_whitespace_and_long_context() {
        let text = format!(
            "needle {}  Résumé\n\tcomplete {}",
            "x".repeat(80),
            "y".repeat(180)
        );
        let (_, _, idx) = index(vec![run(vec![message("a", Role::Assistant, &text)])]);
        let found = idx.search("resume needle");
        let hit = &found.matches[0];
        assert_eq!(hit.group, None);
        assert!(hit.snippet.starts_with('…') && hit.snippet.ends_with('…'));
        assert!(hit.snippet.contains("Résumé complete"));
        assert!(!hit.snippet.contains("needle"));
        assert_eq!(
            hit.highlights
                .iter()
                .map(|r| &hit.snippet[r.clone()])
                .collect::<Vec<_>>(),
            ["Résumé"]
        );
        let padded = format!("{}word{}", " ".repeat(60), "\n".repeat(160));
        let (_, _, idx) = index(vec![run(vec![message("padded", Role::Assistant, &padded)])]);
        assert_eq!(idx.search("word").matches[0].snippet, "word");
    }
}
