//! Turn-level file reviews. Native turn patches and successful edit tools both
//! describe writes. Keep a combined patch when available, and otherwise keep
//! each distinct edit so a second edit to the same file is still reviewable.
use fastvibe_core::harness::{ToolStatus, model::*};
use std::path::Path;

#[derive(Clone, Debug)]
pub struct ReviewedFile {
    pub path: String,
    pub changes: Vec<FileChange>,
    pub unnamed: bool,
}

pub fn has_turn_changes(view: &ViewState) -> bool {
    view.diffs
        .iter()
        .any(|d| !d.value.diff.trim().is_empty() || !d.value.files.is_empty())
        || view
            .tools
            .iter()
            .any(|t| t.value.status == ToolStatus::Completed && !t.value.files.is_empty())
}

pub fn reviewed_files(view: &ViewState) -> Vec<ReviewedFile> {
    TurnEdits::capture(view).files(None, None)
}

/// Only the file events are needed by the background diff worker.
pub struct TurnEdits {
    tools: Vec<(usize, ToolStatus, Vec<FileChange>)>,
    diffs: Vec<DiffView>,
}
impl TurnEdits {
    pub fn capture(view: &ViewState) -> Self {
        Self {
            tools: view
                .tools
                .iter()
                .enumerate()
                .filter(|(_, t)| !t.value.files.is_empty())
                .map(|(i, t)| (i, t.value.status, t.value.files.clone()))
                .collect(),
            diffs: view.diffs.iter().map(|d| d.value.clone()).collect(),
        }
    }

    /// The same off-thread edit comparison feeds the step summary and inline patch.
    pub fn measure_tools(&mut self) -> std::collections::HashMap<(usize, usize), (usize, usize)> {
        let mut counts = std::collections::HashMap::new();
        for (tool, _, files) in &mut self.tools {
            for (i, change) in files.iter_mut().enumerate() {
                prepare_patch(change);
                if let Some(lines) = super::file_change_counts(change) {
                    counts.insert((*tool, i), lines);
                }
            }
        }
        for diff in &mut self.diffs {
            for file in &mut diff.files {
                prepare_patch(file);
            }
        }
        counts
    }

    /// Tool paths belong to the original cwd. Git patch headers belong to the
    /// repository root, including when the session ran in a subdirectory.
    pub fn files(self, cwd: Option<&Path>, root: Option<&Path>) -> Vec<ReviewedFile> {
        let mut result = Vec::new();
        let mut combined_paths = std::collections::HashSet::new();
        for (_, status, files) in self.tools {
            if status == ToolStatus::Completed {
                for file in files {
                    add_change(&mut result, resolve(file, cwd), false);
                }
            }
        }
        for diff in self.diffs {
            for file in diff.files {
                add_change(&mut result, resolve(file, cwd), false);
            }
            let patch = diff.diff.as_str();
            if patch.trim().is_empty() {
                continue;
            }
            // A git section header starts in column zero. Lines *inside* a hunk
            // have a leading space, plus or minus, including header-like content.
            let mut starts: Vec<usize> = patch
                .match_indices("\ndiff --git ")
                .map(|(offset, _)| offset + 1)
                .collect();
            starts.insert(0, 0);
            starts.push(patch.len());
            for pair in starts.windows(2) {
                let section = &patch[pair[0]..pair[1]];
                let header: Vec<_> = section
                    .lines()
                    .take_while(|l| !l.starts_with("@@"))
                    .collect();
                let path = |prefix: &str, side: &str| {
                    header.iter().find_map(|l| {
                        let name = l.strip_prefix(prefix)?.split('\t').next()?;
                        if name == "/dev/null" {
                            return None;
                        }
                        let name = git_path(name)?;
                        Some(name.strip_prefix(side).unwrap_or(&name).to_owned())
                    })
                };
                let before = path("--- ", "a/").or_else(|| path("rename from ", ""));
                let after = path("+++ ", "b/").or_else(|| path("rename to ", ""));
                let same = header
                    .first()
                    .and_then(|h| h.strip_prefix("diff --git "))
                    .and_then(same_git_path);
                let kind = match (&before, &after) {
                    (None, None) if header.iter().any(|h| h.starts_with("new file mode ")) => {
                        FileChangeKind::Add
                    }
                    (None, None) if header.iter().any(|h| h.starts_with("deleted file mode ")) => {
                        FileChangeKind::Delete
                    }
                    (Some(a), Some(b)) if a != b => FileChangeKind::Move,
                    (Some(_), None) => FileChangeKind::Delete,
                    (None, Some(_)) => FileChangeKind::Add,
                    _ => FileChangeKind::Update,
                };
                let name = after.or_else(|| before.clone()).or(same);
                let unnamed = name.is_none();
                let file = FileChange {
                    path: name.unwrap_or_else(|| "本轮补丁".into()),
                    old_path: if kind == FileChangeKind::Move {
                        before
                    } else {
                        None
                    },
                    kind,
                    diff: Some(section.into()),
                    before: None,
                    after: None,
                };
                let file = if unnamed { file } else { resolve(file, root) };
                // Aggregate patches are the final state. The original operations
                // remain individually reviewable in their execution steps.
                if !unnamed
                    && combined_paths.insert(file.path.clone())
                    && let Some(existing) = result
                        .iter_mut()
                        .find(|f| !f.unnamed && f.path == file.path)
                {
                    existing.changes.clear();
                }
                if !unnamed
                    || !result
                        .iter()
                        .any(|f| f.changes.iter().any(|c| c.diff.as_deref() == Some(section)))
                {
                    add_change(&mut result, file, unnamed);
                }
            }
        }
        result
    }
}

// Git quotes tabs, quotes and non-ASCII path bytes when core.quotePath is on.
fn git_path(raw: &str) -> Option<String> {
    if !raw.starts_with('"') {
        return Some(raw.to_owned());
    }
    let mut source = raw.strip_prefix('"')?.strip_suffix('"')?.bytes();
    let mut result = Vec::new();
    while let Some(byte) = source.next() {
        result.push(if byte != b'\\' {
            byte
        } else {
            match source.next()? {
                b'a' => 7,
                b'b' => 8,
                b't' => 9,
                b'n' => 10,
                b'v' => 11,
                b'f' => 12,
                b'r' => 13,
                q @ (b'"' | b'\\') => q,
                a @ b'0'..=b'3' => {
                    let b = source.next()?.checked_sub(b'0').filter(|d| *d < 8)?;
                    let c = source.next()?.checked_sub(b'0').filter(|d| *d < 8)?;
                    (a - b'0') * 64 + b * 8 + c
                }
                _ => return None,
            }
        });
    }
    String::from_utf8(result).ok()
}

// Mode-only, empty and binary changes can have only a "diff --git" header.
// Paths with spaces are not necessarily quoted. Both sides must agree.
fn same_git_path(header: &str) -> Option<String> {
    header.match_indices(' ').find_map(|(i, _)| {
        let right = &header[i + 1..];
        if !right.starts_with("b/") && !right.starts_with("\"b/") {
            return None;
        }
        let a = git_path(&header[..i])?;
        let b = git_path(right)?;
        let path = b.strip_prefix("b/")?;
        (a.strip_prefix("a/")? == path).then(|| path.to_owned())
    })
}

fn prepare_patch(change: &mut FileChange) {
    if change.diff.as_ref().is_none_or(String::is_empty)
        && let (Some(before), Some(after)) = (&change.before, &change.after)
        && before != after
    {
        change.diff = Some(super::synthesize_edit_diff(before, after));
        change.before = None;
        change.after = None;
    }
}

fn resolve(mut file: FileChange, base: Option<&Path>) -> FileChange {
    if let Some(base) = base {
        file.path = base.join(file.path).to_string_lossy().into_owned();
        file.old_path = file
            .old_path
            .map(|p| base.join(p).to_string_lossy().into_owned());
    }
    file
}

impl ReviewedFile {
    pub fn counts(&self) -> Option<(usize, usize)> {
        self.changes
            .iter()
            .try_fold((0, 0), |(added, removed), file| {
                let (a, d) = super::file_change_counts(file)?;
                Some((added + a, removed + d))
            })
    }

    /// Only resolved paths inside the active worktree can select real Git changes.
    pub fn tracked_path<'a>(&'a self, root: &Path) -> Option<&'a Path> {
        let path = Path::new(&self.path).strip_prefix(root).ok()?;
        (!self.unnamed
            && !path.as_os_str().is_empty()
            && path
                .components()
                .all(|part| matches!(part, std::path::Component::Normal(_))))
        .then_some(path)
    }
}

fn add_change(files: &mut Vec<ReviewedFile>, change: FileChange, unnamed: bool) {
    if let Some(file) = files
        .iter_mut()
        .find(|f| f.path == change.path && f.unnamed == unnamed)
    {
        if !file.changes.contains(&change) {
            file.changes.push(change);
        }
    } else {
        files.push(ReviewedFile {
            path: change.path.clone(),
            changes: vec![change],
            unnamed,
        });
    }
}
