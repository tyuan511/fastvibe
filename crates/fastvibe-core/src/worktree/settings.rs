//! Project-owned settings for naming and preparing a session's worktree.
use super::sync::valid_branch_name;
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::path::{Component, Path, PathBuf};

pub const DEFAULT_TEMPLATE: &str = "fastvibe/{slug}";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingField {
    Branch,
    Copy,
    Setup,
}
impl std::fmt::Display for SettingField {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Branch => "分支模板无效",
            Self::Copy => "复制路径无效",
            Self::Setup => "初始化命令无效",
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub branch_template: String,
    pub copy: Vec<String>,
    pub setup: Option<String>,
    pub wait: bool,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            branch_template: DEFAULT_TEMPLATE.into(),
            copy: Vec::new(),
            setup: None,
            wait: true,
        }
    }
}
impl Settings {
    pub(crate) fn is_default(&self) -> bool {
        self == &Self::default()
    }

    pub fn normalized(mut self) -> Result<Self> {
        self.branch_template = self.branch_template.trim().to_owned();
        if self.branch_template.is_empty() {
            self.branch_template = DEFAULT_TEMPLATE.into();
        }
        self.check_template().context(SettingField::Branch)?;
        self.copy = copy_paths(self.copy).context(SettingField::Copy)?;
        self.setup = self
            .setup
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        if self
            .setup
            .as_ref()
            .is_some_and(|cmd| cmd.encode_utf16().count() > 8192 || cmd.contains('\0'))
        {
            return Err(anyhow::anyhow!("初始化命令不能含有空字符，长度最多为 8192")
                .context(SettingField::Setup));
        }
        Ok(self)
    }
    fn check_template(&self) -> Result<()> {
        ensure!(
            self.branch_template.encode_utf16().count() <= 200,
            "分支模板最多 200 个字符"
        );
        for part in self.branch_template.split_inclusive('}') {
            if let Some((_, placeholder)) = part.strip_suffix('}').and_then(|p| p.rsplit_once('{'))
            {
                ensure!(
                    matches!(placeholder, "slug" | "type" | "issue"),
                    "分支模板中出现了未知占位符 {{{placeholder}}}"
                );
            }
        }
        for issue in [None, Some("1")] {
            checked_branch(self.fill("slug", issue))?;
        }
        Ok(())
    }
    fn fill(&self, slug: &str, issue: Option<&str>) -> String {
        let template = match issue {
            Some(issue) => self.branch_template.replace("{issue}", issue),
            None => self
                .branch_template
                .replace("{issue}-", "")
                .replace("-{issue}", "")
                .replace("{issue}", ""),
        };
        template.replace("{type}", "feat").replace("{slug}", slug)
    }

    pub fn name_frame(&self, slug: &str) -> (String, String) {
        let frame = self.fill("\0", None);
        frame
            .split_once('\0')
            .map_or_else(Default::default, |(before, after)| {
                (before.into(), after.replace('\0', slug))
            })
    }
    pub fn named_branch(&self, slug: &str) -> Result<String> {
        let (before, after) = self.name_frame(slug);
        checked_branch(format!("{before}{slug}{after}"))
    }
    pub(super) fn automatic_branch(&self, slug: &str) -> Result<String> {
        checked_branch(self.fill(slug, None))
    }
}

fn copy_paths(entries: Vec<String>) -> Result<Vec<String>> {
    ensure!(entries.len() <= 100, "最多可指定 100 个复制路径");
    let mut paths = Vec::new();
    for raw in entries {
        let path = include_path(raw.trim())?;
        let normalized = path.to_string_lossy().into_owned();
        if !paths.contains(&normalized) {
            paths.push(normalized);
        }
    }
    Ok(paths)
}

fn checked_branch(branch: String) -> Result<String> {
    ensure!(
        branch.encode_utf16().count() <= 100 && valid_branch_name(&branch),
        "Git 不接受这个分支名"
    );
    Ok(branch)
}

pub(super) fn include_path(entry: &str) -> Result<PathBuf> {
    ensure!(
        entry.encode_utf16().count() <= 1024 && !entry.contains(['\0', '*', '?', '[']),
        "复制路径无效：{entry}"
    );
    let mut path = PathBuf::new();
    for part in Path::new(entry).components() {
        match part {
            Component::CurDir => {}
            Component::Normal(name) if !name.eq_ignore_ascii_case(".git") => {
                #[cfg(windows)]
                ensure!(
                    !name.to_string_lossy().contains(':'),
                    "复制路径无效：{entry}"
                );
                path.push(name);
            }
            _ => anyhow::bail!("复制路径必须位于项目内，不能包含 .git 或 ..：{entry}"),
        }
    }
    ensure!(
        !path.as_os_str().is_empty(),
        "复制路径不能为空或指向项目根目录"
    );
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn template_matches_the_preview_for_custom_repeated_and_absent_slugs() {
        let settings = Settings {
            branch_template: "{type}/{issue}-{slug}-{slug}".into(),
            ..Settings::default()
        }
        .normalized()
        .unwrap();
        assert_eq!(settings.automatic_branch("fix").unwrap(), "feat/fix-fix");
        assert_eq!(settings.fill("fix", Some("42")), "feat/42-fix-fix");
        assert_eq!(settings.name_frame("fix"), ("feat/".into(), "-fix".into()));
        assert_eq!(settings.named_branch("fix").unwrap(), "feat/fix-fix");
        let literal = Settings {
            branch_template: "sandbox".into(),
            ..settings.clone()
        };
        assert_eq!(literal.automatic_branch("add-docs").unwrap(), "sandbox");
        assert_eq!(literal.named_branch("chosen").unwrap(), "chosen");
        for bad in ["{other}/{slug}", "{slug}/..", "a {slug}", "{issue}/{slug}"] {
            assert!(
                Settings {
                    branch_template: bad.into(),
                    ..Settings::default()
                }
                .normalized()
                .is_err(),
                "{bad}"
            );
        }
        for bad in [".", "../file", "nested/.git/config", "dir/*", "/tmp/test"] {
            assert!(
                Settings {
                    copy: vec![bad.into()],
                    ..Default::default()
                }
                .normalized()
                .is_err(),
                "{bad}"
            );
        }
        assert_eq!(
            Settings {
                copy: vec!["./.env".into(), ".env".into()],
                ..Default::default()
            }
            .normalized()
            .unwrap()
            .copy,
            [".env"]
        );
    }
}
