use super::validate_leaf;
use anyhow::{Context, Result, bail};
use std::{
    collections::BTreeSet,
    fs,
    io::{BufReader, ErrorKind, Read, Seek, Write},
    path::{Path, PathBuf},
    process::Command,
};

pub(super) struct Backup {
    directory: tempfile::TempDir,
    files: Vec<(PathBuf, Original)>,
}

enum Original {
    Missing,
    Link(PathBuf),
    File(PathBuf),
}

impl Backup {
    pub(super) fn capture(root: &Path, paths: &BTreeSet<PathBuf>, git_dir: &Path) -> Result<Self> {
        let directory = tempfile::Builder::new()
            .prefix("fastvibe-discard-")
            .tempdir_in(git_dir)?;
        let mut files = Vec::new();
        for path in paths {
            let workfile = root.join(path);
            let copy = directory.path().join(path);
            fs::create_dir_all(copy.parent().context("无效的备份路径")?)?;
            let original = match fs::symlink_metadata(&workfile) {
                Ok(m) if m.is_symlink() => {
                    copy_link(&workfile, &copy)?;
                    Original::Link(copy)
                }
                Ok(m) if m.is_file() => {
                    fs::copy(workfile, &copy)
                        .with_context(|| format!("无法备份 {}", path.display()))?;
                    Original::File(copy)
                }
                Ok(_) => bail!("文件类型已改变：{}", path.display()),
                Err(e) if e.kind() == ErrorKind::NotFound => Original::Missing,
                Err(e) => return Err(e.into()),
            };
            files.push((path.clone(), original));
        }
        Ok(Self { directory, files })
    }

    pub(super) fn restore(&self, root: &Path, target: &str) -> Result<()> {
        let mut failures = vec![];
        for (relative, original) in &self.files {
            let restore = || -> Result<()> {
                validate_leaf(root, relative)?;
                let dest = root.join(relative);
                let current = match fs::symlink_metadata(&dest) {
                    Ok(meta) => Some(meta),
                    Err(e) if e.kind() == ErrorKind::NotFound => None,
                    Err(e) => return Err(e.into()),
                };
                match (original, &current) {
                    (Original::Missing, None) => return Ok(()),
                    (Original::Link(p), Some(m))
                        if m.is_symlink() && fs::read_link(&dest)? == fs::read_link(p)? =>
                    {
                        return Ok(());
                    }
                    (Original::File(p), Some(m))
                        if m.is_file()
                            && same_contents(p, &dest)?
                            && m.permissions() == fs::metadata(p)?.permissions() =>
                    {
                        return Ok(());
                    }
                    _ => {}
                }
                if current.is_some() {
                    if !is_checkout_version(root, relative, target)? {
                        bail!("文件在操作中被另行修改，已保留该版本");
                    }
                    fs::remove_file(&dest)?;
                }
                let Some(parent) = dest.parent() else {
                    bail!("缺少父目录")
                };
                if !matches!(original, Original::Missing) {
                    fs::create_dir_all(parent)?;
                }
                match original {
                    Original::File(p) => {
                        fs::copy(p, dest)?;
                    }
                    Original::Link(p) => copy_link(p, &dest)?,
                    Original::Missing => {}
                }
                Ok(())
            };
            if let Err(e) = restore() {
                failures.push(format!("{}: {e:#}", relative.display()));
            }
        }
        if !failures.is_empty() {
            bail!("{}", failures.join("\n"));
        }
        Ok(())
    }
    pub(super) fn keep(self) -> PathBuf {
        self.directory.keep()
    }
}

fn copy_link(source: &Path, dest: &Path) -> Result<()> {
    let target = fs::read_link(source)?;
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, dest)?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::{FileTypeExt, symlink_dir, symlink_file};
        if fs::symlink_metadata(source)?.file_type().is_symlink_dir() {
            symlink_dir(target, dest)?
        } else {
            symlink_file(target, dest)?
        }
    }
    Ok(())
}

// During recovery distinguish a checkout's partial results from a simultaneous
// editor save. Preserve both the editor's file and the original backup on doubt.
fn is_checkout_version(root: &Path, relative: &Path, target: &str) -> Result<bool> {
    let entry = super::stdout(
        Command::new("git")
            .current_dir(root)
            .args(["--literal-pathspecs", "ls-tree", "-z", target, "--"])
            .arg(relative)
            .output()?,
    )?;
    let Some(header) = entry
        .split(|&b| b == b'\t')
        .next()
        .and_then(|v| std::str::from_utf8(v).ok())
    else {
        return Ok(false);
    };
    let fields = header.split_whitespace().collect::<Vec<_>>();
    let [mode, "blob", oid] = fields.as_slice() else {
        return Ok(false);
    };
    let path = root.join(relative);
    let meta = fs::symlink_metadata(&path)?;
    let mut hash = Command::new("git");
    hash.current_dir(root).arg("hash-object");
    if meta.is_symlink() && *mode == "120000" {
        let mut input = tempfile::tempfile()?;
        input.write_all(fs::read_link(path)?.as_os_str().as_encoded_bytes())?;
        input.rewind()?;
        hash.arg("--stdin").stdin(input);
    } else if meta.is_file() && mode.starts_with("100") {
        let mut arg = std::ffi::OsString::from("--path=");
        arg.push(relative);
        hash.arg(arg).arg("--").arg(relative);
    } else {
        return Ok(false);
    }
    Ok(super::stdout(hash.output()?)? == oid.as_bytes())
}

fn same_contents(a: &Path, b: &Path) -> Result<bool> {
    if fs::metadata(a)?.len() != fs::metadata(b)?.len() {
        return Ok(false);
    }
    let mut a = BufReader::new(fs::File::open(a)?);
    let mut b = BufReader::new(fs::File::open(b)?);
    let (mut a_buf, mut b_buf) = ([0; 16384], [0; 16384]);
    loop {
        let n = a.read(&mut a_buf)?;
        if n == 0 {
            return Ok(true);
        }
        b.read_exact(&mut b_buf[..n])?;
        if a_buf[..n] != b_buf[..n] {
            return Ok(false);
        }
    }
}
