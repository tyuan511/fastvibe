//! Discover installed Agent Skills and browse their publishers' public catalogs.
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use std::{
    collections::HashSet,
    env, fs,
    io::{BufRead, BufReader, Read},
    path::{Component, Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstalledSkill {
    pub name: String,
    pub description: String,
    pub directory: PathBuf,
    pub scope: String,
}

#[derive(Default)]
pub struct Inventory {
    pub skills: Vec<InstalledSkill>,
    pub errors: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SkillPublisher {
    OpenAI,
    Anthropic,
}

impl SkillPublisher {
    pub const ALL: [Self; 2] = [Self::OpenAI, Self::Anthropic];
    pub fn title(self) -> &'static str {
        match self {
            Self::OpenAI => "OpenAI",
            Self::Anthropic => "Anthropic",
        }
    }
    fn repository(self) -> &'static str {
        match self {
            Self::OpenAI => "openai/skills",
            Self::Anthropic => "anthropics/skills",
        }
    }
    fn path(self) -> &'static str {
        match self {
            Self::OpenAI => "skills/.curated",
            Self::Anthropic => "skills",
        }
    }
    pub fn catalog_url(self) -> String {
        format!(
            "https://github.com/{}/tree/main/{}",
            self.repository(),
            self.path()
        )
    }

    pub fn catalog(self) -> Result<Vec<PublishedSkill>> {
        #[derive(Deserialize)]
        struct Entry {
            name: String,
            #[serde(rename = "type")]
            kind: String,
        }
        let url = format!(
            "https://api.github.com/repos/{}/contents/{}?ref=main",
            self.repository(),
            self.path()
        );
        let data = https_text(&url)?;
        let entries: Vec<Entry> = serde_json::from_str(&data)?;
        let mut skills: Vec<_> = entries
            .into_iter()
            .filter(|e| e.kind == "dir" && valid_name(&e.name))
            .map(|e| PublishedSkill {
                publisher: self,
                name: e.name,
            })
            .collect();
        skills.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(skills)
    }
}

fn https_text(url: &str) -> Result<String> {
    let agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(15)))
        .build()
        .new_agent();
    Ok(agent
        .get(url)
        .header("User-Agent", "FastVibe")
        .call()?
        .body_mut()
        .with_config()
        .limit(4 * 1024 * 1024)
        .read_to_string()?)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PublishedSkill {
    pub publisher: SkillPublisher,
    pub name: String,
}

impl PublishedSkill {
    pub fn web_url(&self) -> String {
        format!("{}/{}", self.publisher.catalog_url(), self.name)
    }
    pub fn description(&self) -> Result<String> {
        ensure!(valid_name(&self.name), "无效的技能目录名称");
        let url = format!(
            "https://raw.githubusercontent.com/{}/refs/heads/main/{}/{}/SKILL.md",
            self.publisher.repository(),
            self.publisher.path(),
            self.name
        );
        Ok(read_manifest(https_text(&url)?.as_bytes())?.description)
    }
    pub fn install(&self, target: SkillTarget) -> Result<PathBuf> {
        ensure!(valid_name(&self.name), "无效的技能目录名称");
        let temp = tempfile::tempdir()?;
        let destination = temp.path().join("source");
        let remote = format!("https://github.com/{}.git", self.publisher.repository());
        let directory = format!("{}/{}", self.publisher.path(), self.name);
        run_git(
            temp.path(),
            &[
                "clone",
                "--depth=1",
                "--filter=blob:none",
                "--sparse",
                "--single-branch",
                "--branch",
                "main",
                &remote,
                "source",
            ],
        )?;
        run_git(&destination, &["sparse-checkout", "set", "--", &directory])?;
        install_local(&destination.join(directory), target)
    }
}

fn run_git(cwd: &Path, args: &[&str]) -> Result<()> {
    let output = Command::new("git")
        .args(args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .context("无法运行 Git")?;
    ensure!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    Ok(())
}

#[derive(Clone, Copy)]
pub enum SkillTarget {
    Codex,
    Claude,
    Gemini,
    OpenCode,
}
impl SkillTarget {
    pub const ALL: [Self; 4] = [Self::Codex, Self::Claude, Self::Gemini, Self::OpenCode];
    pub fn title(self) -> &'static str {
        match self {
            Self::Codex => "Codex",
            Self::Claude => "Claude Code",
            Self::Gemini => "Gemini CLI",
            Self::OpenCode => "OpenCode",
        }
    }
    fn root(self, home: &Path) -> PathBuf {
        match self {
            Self::Codex => home.join(".agents/skills"),
            Self::Claude => home.join(".claude/skills"),
            Self::Gemini => home.join(".gemini/skills"),
            Self::OpenCode => env::var_os("XDG_CONFIG_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join(".config"))
                .join("opencode/skills"),
        }
    }
}

fn home() -> Result<PathBuf> {
    std::env::home_dir().context("无法确定主目录")
}

fn valid_name(s: &str) -> bool {
    !s.is_empty()
        && !s.starts_with('.')
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

#[derive(Deserialize)]
struct Manifest {
    name: String,
    #[serde(default)]
    description: String,
}

fn read_manifest(reader: impl Read) -> Result<Manifest> {
    let mut frontmatter = String::new();
    let mut lines = BufReader::new(reader.take(128 * 1024)).lines();
    if !lines
        .next()
        .transpose()?
        .is_some_and(|line| line.trim_start_matches('\u{feff}').trim() == "---")
    {
        bail!("SKILL.md 缺少 YAML 元数据");
    }
    for line in lines {
        let line = line?;
        if line == "---" || line == "..." {
            return serde_saphyr::from_str(&frontmatter).context("无效的 SKILL.md 元数据");
        }
        frontmatter.push_str(&line);
        frontmatter.push('\n');
    }
    bail!("SKILL.md 缺少元数据结束标记")
}

pub fn discover(projects: Vec<(String, PathBuf)>) -> Result<Inventory> {
    let home = home()?;
    let codex = env::var_os("CODEX_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".codex"))
        .join("skills");
    let mut roots = vec![
        ("Codex".into(), codex.clone()),
        ("Codex".into(), codex.join(".system")),
    ];
    roots.extend(SkillTarget::ALL.map(|target| (target.title().to_string(), target.root(&home))));
    for (name, path) in projects {
        for relative in [
            ".agents/skills",
            ".claude/skills",
            ".codex/skills",
            ".gemini/skills",
            ".opencode/skills",
        ] {
            roots.push((name.clone(), path.join(relative)));
        }
    }
    Ok(scan_roots(roots))
}

fn scan_roots(roots: Vec<(String, PathBuf)>) -> Inventory {
    let mut inventory = Inventory::default();
    let mut seen = HashSet::new();
    for (scope, root) in roots {
        if !root.exists() {
            continue;
        }
        let entries = match fs::read_dir(&root) {
            Ok(it) => it,
            Err(e) => {
                inventory.errors.push(format!("{} · {e}", root.display()));
                continue;
            }
        };
        for entry in entries {
            let result = (|| -> Result<Option<InstalledSkill>> {
                let entry = entry?;
                let dir = entry.path();
                if entry.file_name().to_string_lossy().starts_with('.') {
                    return Ok(None);
                }
                let file = dir.join("SKILL.md");
                if !file.is_file() || !seen.insert(fs::canonicalize(&file)?) {
                    return Ok(None);
                }
                let manifest = read_manifest(fs::File::open(&file)?)
                    .with_context(|| file.display().to_string())?;
                Ok(Some(InstalledSkill {
                    name: manifest.name,
                    description: manifest.description,
                    directory: dir,
                    scope: scope.clone(),
                }))
            })();
            match result {
                Ok(Some(skill)) => inventory.skills.push(skill),
                Err(e) => inventory.errors.push(format!("{e:#}")),
                _ => {}
            }
        }
    }
    inventory.skills.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then(a.directory.cmp(&b.directory))
    });
    inventory
}

pub fn install_local(source: &Path, target: SkillTarget) -> Result<PathBuf> {
    install_into(source, &target.root(&home()?))
}

fn install_into(source: &Path, root: &Path) -> Result<PathBuf> {
    let source = fs::canonicalize(source)?;
    let manifest =
        read_manifest(fs::File::open(source.join("SKILL.md")).context("文件夹中未找到 SKILL.md")?)?;
    ensure!(
        valid_name(&manifest.name)
            && Path::new(&manifest.name)
                .components()
                .all(|c| matches!(c, Component::Normal(_))),
        "无效的技能名称"
    );
    fs::create_dir_all(root)?;
    let root = fs::canonicalize(root)?;
    ensure!(!root.starts_with(&source), "请选择单个技能文件夹");
    let dest = root.join(manifest.name);
    ensure!(!dest.try_exists()?, "技能已安装在 {}", dest.display());
    // Stage in the same filesystem so discovery only sees a complete manifest and its resources.
    let stage = tempfile::Builder::new()
        .prefix(".fastvibe-skill-")
        .tempdir_in(&root)?;
    copy_tree(&source, stage.path())?;
    fs::rename(stage.path(), &dest).context("无法完成安装")?;
    Ok(dest)
}

fn copy_tree(source: &Path, destination: &Path) -> Result<()> {
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        if entry.file_name() == ".git" {
            continue;
        }
        let path = entry.path();
        let dst = destination.join(entry.file_name());
        let kind = entry.file_type()?;
        if kind.is_file() {
            fs::copy(&path, &dst)?;
        } else if kind.is_dir() {
            fs::create_dir(&dst)?;
            copy_tree(&path, &dst)?;
        } else {
            bail!("技能包含不能复制的文件类型：{}", path.display());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn installation_is_complete_and_repeated_installs_preserve_existing_files() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("source");
        let root = temp.path().join("installed");
        fs::create_dir_all(source.join("assets")).unwrap();
        fs::write(
            source.join("SKILL.md"),
            "---\nname: demo\ndescription: >-\n  folded\n  text\n---\ninstructions",
        )
        .unwrap();
        fs::write(source.join("assets/note"), "original").unwrap();
        let dest = install_into(&source, &root).unwrap();
        fs::write(source.join("assets/note"), "modified").unwrap();
        assert!(install_into(&source, &root).is_err());
        assert_eq!(
            fs::read_to_string(dest.join("assets/note")).unwrap(),
            "original"
        );
        let inventory = scan_roots(vec![
            ("test".into(), root.clone()),
            ("duplicate".into(), root),
        ]);
        assert_eq!(inventory.skills.len(), 1);
        assert_eq!(inventory.skills[0].description, "folded text");
        assert!(inventory.errors.is_empty());
    }
}
