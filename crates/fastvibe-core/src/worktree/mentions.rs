//! Project-relative source paths offered by the composer. Listing reads names only.
use super::{git, stdout};
use anyhow::{Context, Result, ensure};
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};

const FILE_LIMIT: usize = 50_000;

#[derive(Default)]
pub struct ProjectPaths {
    pub files: Vec<String>,
    pub folders: Vec<String>,
}

pub fn project_paths(cwd: &Path) -> Result<ProjectPaths> {
    ensure!(cwd.is_dir(), "工作目录不存在");
    let mut files = BTreeSet::new();
    match git(
        cwd,
        &[
            "ls-files",
            "-z",
            "--cached",
            "--others",
            "--exclude-standard",
            "--",
            ".",
        ],
    ) {
        Ok(result) if result.status.success() => {
            let gone = stdout(git(cwd, &["ls-files", "-z", "--deleted", "--", "."])?)?;
            let deleted: std::collections::HashSet<_> = gone.split(|b| *b == 0).collect();
            for bytes in result
                .stdout
                .split(|b| *b == 0)
                .filter(|b| !b.is_empty() && !deleted.contains(b))
            {
                if let Ok(path) = std::str::from_utf8(bytes)
                    && !path.ends_with('/')
                {
                    files.insert(path.to_owned());
                    if files.len() >= FILE_LIMIT {
                        break;
                    }
                }
            }
        }
        Ok(result) if !String::from_utf8_lossy(&result.stderr).contains("not a git repository") => {
            anyhow::bail!("{}", String::from_utf8_lossy(&result.stderr).trim());
        }
        _ => {
            let mut pending = vec![(PathBuf::new(), 0)];
            while let Some((dir, depth)) = pending.pop() {
                let list = match fs::read_dir(cwd.join(&dir)) {
                    Ok(list) => list,
                    Err(e) if dir.as_os_str().is_empty() => {
                        return Err(e).context("无法读取工作目录");
                    }
                    Err(_) => continue,
                };
                for item in list.flatten() {
                    let Ok(kind) = item.file_type() else { continue };
                    let name = item.file_name();
                    let path = dir.join(&name);
                    if kind.is_dir() {
                        if depth < 20 && name != ".git" && name != "node_modules" {
                            pending.push((path, depth + 1));
                        }
                    } else if (kind.is_file() || kind.is_symlink())
                        && let Some(path) = path.to_str()
                    {
                        files.insert(path.replace(std::path::MAIN_SEPARATOR, "/"));
                        if files.len() >= FILE_LIMIT {
                            break;
                        }
                    }
                }
                if files.len() >= FILE_LIMIT {
                    break;
                }
            }
        }
    }
    let mut folders = BTreeSet::new();
    for file in &files {
        let mut path = file.as_str();
        while let Some((parent, _)) = path.rsplit_once('/') {
            if !folders.insert(format!("{parent}/")) {
                break;
            }
            path = parent;
        }
    }
    Ok(ProjectPaths {
        files: files.into_iter().collect(),
        folders: folders.into_iter().collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn git_lists_current_relative_paths_and_skips_ignored_and_deleted_files() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        git(root, &["init", "-q"]).unwrap();
        fs::create_dir(root.join("src")).unwrap();
        for f in [
            "src/kept",
            "src/gone",
            "src/新 file",
            "src/cache",
            "outside",
        ] {
            fs::write(root.join(f), "").unwrap();
        }
        fs::write(root.join(".gitignore"), "cache\n").unwrap();
        assert!(
            git(root, &["add", "src/kept", "src/gone"])
                .unwrap()
                .status
                .success()
        );
        fs::remove_file(root.join("src/gone")).unwrap();
        let list = project_paths(root).unwrap();
        assert_eq!(list.folders, ["src/"]);
        assert_eq!(
            project_paths(&root.join("src")).unwrap().files,
            ["kept", "新 file"]
        );
    }
}
