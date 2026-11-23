//! Read-only project browser and local Git inspection.
use super::git;
#[cfg(test)]
use super::stdout;
use anyhow::{Context, Result, ensure};
use std::{
    collections::HashMap,
    ffi::{OsStr, OsString},
    fs,
    io::Read,
    path::{Component, Path, PathBuf},
    process::{Command, Stdio},
};

const PREVIEW_BYTES: usize = 128 * 1024;

#[derive(Clone, Debug)]
pub struct Entry {
    pub path: PathBuf,
    pub directory: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Source {
    Working,
    Index,
    Untracked,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub path: PathBuf,
    pub old_path: Option<PathBuf>,
    pub status: char,
    pub source: Source,
}

#[derive(Debug)]
pub struct Changes {
    pub root: PathBuf,
    pub revision: super::actions::Revision,
    pub files: Vec<Change>,
    pub line_counts: HashMap<(Source, PathBuf), (u64, u64)>,
}

#[derive(Debug)]
pub enum Preview {
    Text { value: String, truncated: bool },
    Binary,
    Link(PathBuf),
}

fn local(root: &Path, path: &Path) -> Result<PathBuf> {
    ensure!(
        path.components().all(|c| matches!(c, Component::Normal(_))),
        "路径不在工作目录中"
    );
    let root = root.canonicalize()?;
    if path.as_os_str().is_empty() {
        return Ok(root);
    }
    let parent = root
        .join(path.parent().unwrap_or(Path::new("")))
        .canonicalize()?;
    ensure!(parent.starts_with(&root), "路径不在工作目录中");
    Ok(parent.join(path.file_name().context("文件名无效")?))
}

pub fn entries(root: &Path, relative: &Path) -> Result<Vec<Entry>> {
    let full = local(root, relative)?;
    ensure!(
        fs::symlink_metadata(&full)?.is_dir(),
        "仅可展开工作目录中的文件夹"
    );
    let mut result = vec![];
    for item in fs::read_dir(full)? {
        let item = item?;
        if item.file_name() == ".git" {
            continue;
        }
        result.push(Entry {
            path: relative.join(item.file_name()),
            directory: item.file_type()?.is_dir(),
        });
    }
    result.sort_by(|a, b| {
        b.directory
            .cmp(&a.directory)
            .then_with(|| a.path.cmp(&b.path))
    });
    Ok(result)
}

fn display(bytes: Vec<u8>) -> Preview {
    if bytes.contains(&0) {
        return Preview::Binary;
    }
    let truncated = bytes.len() > PREVIEW_BYTES;
    let prefix = &bytes[..bytes.len().min(PREVIEW_BYTES)];
    match std::str::from_utf8(prefix) {
        Ok(s) => Preview::Text {
            value: s.to_owned(),
            truncated,
        },
        Err(e) if truncated && e.error_len().is_none() => Preview::Text {
            value: String::from_utf8_lossy(&prefix[..e.valid_up_to()]).into_owned(),
            truncated,
        },
        Err(_) => Preview::Binary,
    }
}

pub fn file(root: &Path, relative: &Path) -> Result<Preview> {
    let path = local(root, relative)?;
    let meta = fs::symlink_metadata(&path)?;
    if meta.is_symlink() {
        return Ok(Preview::Link(fs::read_link(path)?));
    }
    ensure!(meta.is_file(), "此项目不支持文本预览");
    let mut bytes = vec![];
    fs::File::open(path)?
        .take(PREVIEW_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    Ok(display(bytes))
}

#[cfg(unix)]
pub(super) fn raw_path(bytes: &[u8]) -> PathBuf {
    use std::os::unix::ffi::OsStringExt;
    OsString::from_vec(bytes.to_vec()).into()
}
#[cfg(not(unix))]
pub(super) fn raw_path(bytes: &[u8]) -> PathBuf {
    String::from_utf8_lossy(bytes).into_owned().into()
}

pub fn status_files(root: &Path) -> Result<Vec<Change>> {
    let output = git(
        root,
        &[
            "--no-optional-locks",
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=all",
        ],
    )?;
    ensure!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    let mut fields = output.stdout.split(|b| *b == 0);
    let mut files = vec![];
    while let Some(field) = fields.next().filter(|s| !s.is_empty()) {
        ensure!(
            field.len() >= 4 && field[2] == b' ',
            "无法解析 Git 工作树状态"
        );
        let (x, y) = (field[0] as char, field[1] as char);
        let path = raw_path(&field[3..]);
        let old_path = if matches!(x, 'R' | 'C') || matches!(y, 'R' | 'C') {
            Some(raw_path(fields.next().context("Git 未返回原路径")?))
        } else {
            None
        };
        if (x, y) == ('?', '?') {
            files.push(Change {
                path,
                old_path,
                status: '?',
                source: Source::Untracked,
            });
            continue;
        }
        if matches!(
            (x, y),
            ('D', 'D')
                | ('A', 'U')
                | ('U', 'D')
                | ('U', 'A')
                | ('D', 'U')
                | ('A', 'A')
                | ('U', 'U')
        ) {
            files.push(Change {
                path,
                old_path,
                status: 'U',
                source: Source::Working,
            });
            continue;
        }
        if x != ' ' {
            files.push(Change {
                path: path.clone(),
                old_path: old_path.clone(),
                status: x,
                source: Source::Index,
            });
        }
        if y != ' ' {
            files.push(Change {
                path,
                old_path,
                status: y,
                source: Source::Working,
            });
        }
    }
    Ok(files)
}

/// Git -z leaves path bytes untouched; a rename carries both paths after an empty field.
pub(super) fn numstat(bytes: &[u8]) -> HashMap<PathBuf, (u64, u64)> {
    let mut counts = HashMap::new();
    let mut records = bytes.split(|&b| b == 0);
    while let Some(record) = records.next() {
        let mut fields = record.splitn(3, |&b| b == b'\t');
        let (Some(added), Some(removed), Some(path)) =
            (fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        let path = if path.is_empty() {
            let _old = records.next();
            let Some(path) = records.next() else { break };
            path
        } else {
            path
        };
        let count = |s: &[u8]| std::str::from_utf8(s).ok()?.parse::<u64>().ok();
        if let (Some(added), Some(removed)) = (count(added), count(removed)) {
            counts.insert(raw_path(path), (added, removed));
        }
    }
    counts
}

pub fn changes(cwd: &Path) -> Result<Option<Changes>> {
    let Some(root) = super::repository_root(cwd)? else {
        return Ok(None);
    };
    let revision = super::actions::Revision::read(&root)?;
    let files = status_files(&root)?;
    let mut line_counts = HashMap::new();
    for source in [Source::Index, Source::Working] {
        if !files.iter().any(|file| file.source == source) {
            continue;
        }
        let mut args = vec![
            "--no-optional-locks",
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--numstat",
            "-z",
            "-M",
        ];
        if source == Source::Index {
            args.push("--cached");
        }
        let output = git(&root, &args)?;
        for (path, counts) in numstat(&output.stdout) {
            line_counts.insert((source, path), counts);
        }
    }
    Ok(Some(Changes {
        root,
        revision,
        files,
        line_counts,
    }))
}

pub fn patch(root: &Path, change: &Change) -> Result<Preview> {
    if change.source == Source::Untracked {
        return Ok(match file(root, &change.path)? {
            Preview::Text { value, truncated } => {
                let mut patch = format!("@@ -0,0 +1,{} @@\n", value.lines().count());
                for line in value.lines() {
                    patch.push('+');
                    patch.push_str(line);
                    patch.push('\n');
                }
                Preview::Text {
                    value: patch,
                    truncated,
                }
            }
            other => other,
        });
    }
    let mut git = Command::new("git");
    git.current_dir(root).env("LC_ALL", "C").args([
        "--no-pager",
        "--literal-pathspecs",
        "diff",
        "--no-ext-diff",
        "--no-color",
        "--no-textconv",
    ]);
    if change.source == Source::Index {
        git.arg("--cached");
    }
    git.arg("--");
    if let Some(old) = &change.old_path {
        git.arg(old);
    }
    git.arg(&change.path);
    patch_preview(&mut git)
}

pub(super) fn patch_preview(command: &mut Command) -> Result<Preview> {
    let preview = git_preview(command)?;
    if let Preview::Text { value, .. } = &preview
        && value
            .lines()
            .take_while(|line| !line.starts_with("@@"))
            .any(|line| line.starts_with("Binary files ") && line.ends_with(" differ"))
    {
        return Ok(Preview::Binary);
    }
    Ok(preview)
}

/// Return the index version for a staged change even when the working copy
/// has been edited again since staging.
pub fn changed_file(root: &Path, change: &Change) -> Result<Preview> {
    if change.source != Source::Index {
        return file(root, &change.path);
    }
    let mut blob = OsString::from(":");
    blob.push(&change.path);
    let mut git = Command::new("git");
    git.current_dir(root)
        .env("LC_ALL", "C")
        .args(["cat-file", "blob"])
        .arg(blob);
    git_preview(&mut git)
}

pub(super) fn git_preview(git: &mut Command) -> Result<Preview> {
    let mut child = git.stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?;
    let mut bytes = vec![];
    let read = child
        .stdout
        .take()
        .unwrap()
        .take(PREVIEW_BYTES as u64 + 1)
        .read_to_end(&mut bytes);
    let capped = bytes.len() > PREVIEW_BYTES;
    if capped || read.is_err() {
        let _ = child.kill();
    }
    let status = child.wait()?;
    read?;
    ensure!(capped || status.success(), "Git 内容读取失败");
    Ok(display(bytes))
}

pub fn filename(path: &Path) -> String {
    path.file_name()
        .unwrap_or_else(|| OsStr::new(""))
        .to_string_lossy()
        .into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tree_and_status_handle_two_revisions_renames_and_untracked_literal_paths() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let run = |args: &[&str]| {
            stdout(git(root, args).unwrap()).unwrap();
        };
        run(&["init", "-q"]);
        fs::create_dir(root.join("folder")).unwrap();
        fs::write(root.join("old"), "one\n").unwrap();
        run(&["add", "old"]);
        run(&[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-qm",
            "base",
        ]);
        run(&["mv", "old", "new name"]);
        fs::write(root.join("new name"), "working\n").unwrap();
        fs::write(root.join("folder/[draft]"), "new file\n").unwrap();
        let list = entries(root, Path::new("")).unwrap();
        assert!(list[0].directory);
        assert_eq!(
            entries(root, Path::new("folder")).unwrap()[0].path,
            Path::new("folder/[draft]")
        );
        assert!(file(root, Path::new("../outside")).is_err());
        let status = changes(&root.join("folder")).unwrap().unwrap();
        assert_eq!(status.files.len(), 3);
        assert_eq!(
            status.line_counts.get(&(Source::Index, "new name".into())),
            Some(&(0, 0))
        );
        assert_eq!(
            status
                .line_counts
                .get(&(Source::Working, "new name".into())),
            Some(&(1, 1))
        );
        assert!(
            !status
                .line_counts
                .contains_key(&(Source::Untracked, "folder/[draft]".into()))
        );
        let staged = status
            .files
            .iter()
            .find(|c| c.source == Source::Index)
            .unwrap();
        let working = status
            .files
            .iter()
            .find(|c| c.source == Source::Working)
            .unwrap();
        assert!(
            matches!(changed_file(&status.root,staged).unwrap(),Preview::Text{value,..} if value=="one\n")
        );
        assert!(
            matches!(changed_file(&status.root,working).unwrap(),Preview::Text{value,..} if value=="working\n")
        );
        for (source, expected) in [
            (Source::Working, "+working"),
            (Source::Index, "rename from old"),
            (Source::Untracked, "+new file"),
        ] {
            let entry = status.files.iter().find(|e| e.source == source).unwrap();
            assert!(
                matches!(patch(&status.root,entry).unwrap(), Preview::Text{value,..} if value.contains(expected))
            );
        }
    }

    #[test]
    fn unborn_index_stats_preserve_literal_paths_and_exclude_binary_files() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let name = "two\tcolumns\nand lines";
        assert!(git(root, &["init", "-q"]).unwrap().status.success());
        fs::write(root.join(name), "first\nsecond\n").unwrap();
        fs::write(root.join("binary"), [0, 1, 255]).unwrap();
        assert!(
            git(root, &["add", "--", name, "binary"])
                .unwrap()
                .status
                .success()
        );
        fs::write(root.join(name), "first\nthird\nfourth\n").unwrap();
        let list = changes(root).unwrap().unwrap();
        assert_eq!(
            list.line_counts.get(&(Source::Index, name.into())),
            Some(&(2, 0))
        );
        assert_eq!(
            list.line_counts.get(&(Source::Working, name.into())),
            Some(&(2, 1))
        );
        assert!(
            !list
                .line_counts
                .contains_key(&(Source::Index, "binary".into()))
        );
        let binary = list
            .files
            .iter()
            .find(|c| c.path == Path::new("binary"))
            .unwrap();
        assert!(matches!(patch(root, binary).unwrap(), Preview::Binary));
    }

    #[cfg(unix)]
    #[test]
    fn symlink_and_binary_previews_do_not_follow_external_targets() {
        let dir = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink("/tmp", dir.path().join("link")).unwrap();
        assert!(matches!(
            file(dir.path(), Path::new("link")).unwrap(),
            Preview::Link(_)
        ));
        assert!(entries(dir.path(), Path::new("link")).is_err());
        fs::write(dir.path().join("image"), b"a\0b").unwrap();
        assert!(matches!(
            file(dir.path(), Path::new("image")).unwrap(),
            Preview::Binary
        ));
        fs::write(dir.path().join("long"), vec![b'a'; PREVIEW_BYTES + 100]).unwrap();
        assert!(
            matches!(file(dir.path(),Path::new("long")).unwrap(),Preview::Text{value,truncated:true} if value.len()==PREVIEW_BYTES)
        );
    }
}
