//! Copy local project files and run an explicitly configured command in the new checkout.
use super::{browser::raw_path, draft::Checkout, git, settings::include_path, stdout};
use anyhow::{Context, Result, ensure};
use std::{
    collections::HashSet,
    ffi::OsStr,
    io,
    path::{Component, Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{io::AsyncReadExt, process::Command};

use cap_std::fs::{Dir, OpenOptions};

fn contains_metadata(path: &Path) -> bool {
    path.components()
        .any(|c| c.as_os_str().eq_ignore_ascii_case(".git"))
}

// Return an open parent, so concurrent activity cannot redirect the next write via a link.
fn target_directory(root: &Dir, rel: &Path) -> io::Result<Option<Dir>> {
    let mut dir = root.try_clone()?;
    for part in rel.iter() {
        match dir.create_dir(part) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                if !dir.symlink_metadata(part)?.is_dir() {
                    return Ok(None);
                }
            }
            Err(e) => return Err(e),
        }
        dir = dir.open_dir(part)?;
    }
    Ok(Some(dir))
}

fn safe_link(rel: &Path, text: &Path) -> bool {
    let mut target = rel.parent().unwrap_or(Path::new("")).to_owned();
    for component in text.components() {
        match component {
            Component::Normal(part) if !part.eq_ignore_ascii_case(".git") => target.push(part),
            Component::CurDir => {}
            Component::ParentDir if target.pop() => {}
            _ => return false,
        }
    }
    true
}

fn copy_link(parent: &Dir, name: &OsStr, text: &Path, _directory: bool) -> io::Result<()> {
    #[cfg(not(windows))]
    let result = parent.symlink(text, name);
    #[cfg(windows)]
    let result = if _directory {
        parent.symlink_dir(text, name)
    } else {
        parent.symlink_file(text, name)
    };
    match result {
        Err(e)
            if e.kind() == io::ErrorKind::AlreadyExists
                || cfg!(windows) && e.kind() == io::ErrorKind::PermissionDenied =>
        {
            Ok(())
        }
        result => result,
    }
}

fn copy_new(
    source: &Dir,
    rel: &Path,
    parent: &Dir,
    name: &OsStr,
    stopped: &mut impl FnMut() -> Result<bool>,
) -> Result<()> {
    use std::io::{Read, Write};
    let mut from = source.open(rel)?;
    let permissions = from.metadata()?.permissions();
    let temp_name = format!(".fastvibe-copy-{}", uuid::Uuid::new_v4());
    let mut options = OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use cap_std::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut temp = parent.open_with(&temp_name, &options)?;
    let result: Result<()> = (|| {
        let mut buffer = vec![0; 64 * 1024];
        loop {
            if stopped()? {
                return Ok(());
            }
            let count = from.read(&mut buffer)?;
            if count == 0 {
                break;
            }
            temp.write_all(&buffer[..count])?;
        }
        temp.set_permissions(permissions.clone())?;
        drop(temp);
        match parent.hard_link(&temp_name, parent, name) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            // FAT and some shared filesystems have no hard links. Exclusive creation
            // preserves another writer's destination on these volumes as well.
            Err(_) => match parent.open_with(name, &options) {
                Ok(mut dest) => {
                    let mut complete = parent.open(&temp_name)?;
                    let publish = io::copy(&mut complete, &mut dest)
                        .and_then(|_| dest.set_permissions(permissions));
                    if let Err(e) = publish {
                        // Remove only the file we just created, under the pinned parent.
                        let ours = same_file::Handle::from_file(dest.into_std())?;
                        if parent
                            .open(name)
                            .and_then(|f| same_file::Handle::from_file(f.into_std()))
                            .is_ok_and(|current| current == ours)
                        {
                            let _ = parent.remove_file(name);
                        }
                        return Err(e.into());
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e.into()),
            },
        }
        Ok(())
    })();
    let cleanup = parent.remove_file(&temp_name);
    result?;
    Ok(cleanup?)
}

fn resolved_source(root: &Dir, rel: &Path) -> io::Result<Option<PathBuf>> {
    match root.canonicalize(rel) {
        Ok(path) => Ok((!contains_metadata(&path)).then_some(path)),
        Err(e)
            if e.kind() == io::ErrorKind::NotFound
                || rel
                    .ancestors()
                    .any(|p| root.symlink_metadata(p).is_ok_and(|m| m.is_symlink())) =>
        {
            Ok(None)
        }
        Err(e) => Err(e),
    }
}

pub(crate) fn copy_files(
    tree: &Checkout,
    extra: &[String],
    mut stopped: impl FnMut() -> Result<bool>,
) -> Result<()> {
    let source = Dir::open_ambient_dir(&tree.source, cap_std::ambient_authority())?;
    let mut entries = Vec::new();
    if let Some(file) = resolved_source(&source, Path::new(".worktreeinclude"))?
        && source.metadata(&file)?.is_file()
    {
        entries.extend(
            source
                .read_to_string(file)?
                .lines()
                .map(str::trim)
                .filter(|s| !s.is_empty() && !s.starts_with('#'))
                .map(str::to_owned),
        );
    }
    entries.extend_from_slice(extra);
    let mut pending: Vec<_> = entries
        .iter()
        .filter_map(|e| include_path(e).ok())
        .collect();
    if pending.is_empty() {
        return Ok(());
    }
    let target = Dir::open_ambient_dir(&tree.path, cap_std::ambient_authority())?;
    let files = stdout(git(&tree.source, &["ls-files", "--cached", "-z"])?)?;
    let tracked: HashSet<_> = files
        .split(|&b| b == 0)
        .filter(|b| !b.is_empty())
        .map(raw_path)
        .collect();
    let mut seen = HashSet::new();
    while let Some(rel) = pending.pop() {
        if stopped()? {
            break;
        }
        if !seen.insert(rel.clone()) || tracked.contains(&rel) {
            continue;
        }
        let Some(real) = resolved_source(&source, &rel)? else {
            continue;
        };
        let meta = source.symlink_metadata(&rel)?;
        if meta.is_dir() {
            if target_directory(&target, &rel)?.is_some() {
                for child in source.read_dir(&real)? {
                    let name = child?.file_name();
                    if !name.eq_ignore_ascii_case(".git") {
                        pending.push(rel.join(name));
                    }
                }
            }
            continue;
        }
        let Some(parent) = target_directory(&target, rel.parent().context("复制路径无效")?)?
        else {
            continue;
        };
        let name = rel.file_name().context("复制路径无效")?;
        if parent.symlink_metadata(name).is_ok() {
            continue;
        }
        if meta.is_symlink() {
            let text = source.read_link(&rel)?;
            if safe_link(&rel, &text) {
                copy_link(&parent, name, &text, source.metadata(&real)?.is_dir())?;
            }
        } else if meta.is_file() {
            copy_new(&source, &real, &parent, name, &mut stopped)?;
        }
    }
    Ok(())
}

#[cfg(unix)]
fn shell(script: &str) -> Command {
    let shell = std::env::var_os("SHELL")
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "/bin/sh".into());
    let mut cmd = Command::new(&shell);
    if !matches!(
        Path::new(&shell).file_name().and_then(OsStr::to_str),
        Some("csh" | "tcsh")
    ) {
        cmd.arg("-l");
    }
    cmd.args(["-c", script]).process_group(0);
    cmd
}
#[cfg(windows)]
fn shell(script: &str) -> Command {
    let mut cmd = Command::new(std::env::var_os("COMSPEC").unwrap_or_else(|| "cmd.exe".into()));
    cmd.args(["/d", "/s", "/c"])
        .raw_arg(format!("\"{script}\""));
    cmd
}

async fn stop_command(child: &mut tokio::process::Child) {
    #[cfg(unix)]
    if let Some(pid) = child.id() {
        // The shell has its own process group. Let its children release files and locks first.
        let group = -(pid as i32);
        unsafe {
            libc::kill(group, libc::SIGTERM);
        }
        let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
        loop {
            let _ = child.try_wait();
            if unsafe { libc::kill(group, 0) } < 0
                && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
            {
                return;
            }
            if tokio::time::Instant::now() >= deadline {
                break;
            }
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
        unsafe {
            libc::kill(group, libc::SIGKILL);
        }
    }
    #[cfg(windows)]
    if let Some(pid) = child.id() {
        let _ = Command::new("taskkill")
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .output()
            .await;
    }
    let _ = child.kill().await;
}

pub(crate) fn run_setup(
    tree: &Checkout,
    script: &str,
    mut stopped: impl FnMut() -> Result<bool>,
    mut publish: impl FnMut(&str) -> Result<()>,
) -> Result<()> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    rt.block_on(async {
        let mut command = shell(script);
        command
            .current_dir(&tree.path)
            .env("FASTVIBE_PROJECT_PATH", &tree.source)
            .env("FASTVIBE_WORKTREE_PATH", &tree.path)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let mut child = command.spawn().context("无法启动初始化命令")?;
        let mut out = child.stdout.take().context("无法读取初始化输出")?;
        let mut err = child.stderr.take().context("无法读取初始化错误")?;
        let (mut a, mut b) = ([0u8; 8192], [0u8; 8192]);
        let (mut out_done, mut err_done) = (false, false);
        let mut log = Vec::new();
        let mut changed = false;
        let mut status = None;
        let mut deadline = tokio::time::Instant::now() + Duration::from_secs(600);
        let mut flush = tokio::time::interval(Duration::from_millis(250));
        while status.is_none() || !out_done || !err_done {
            let chunk: &[u8] = tokio::select! {
                count = out.read(&mut a), if !out_done => { let n=count?; out_done=n==0; &a[..n] }
                count = err.read(&mut b), if !err_done => { let n=count?; err_done=n==0; &b[..n] }
                exit = child.wait(), if status.is_none() => {
                    status=Some(exit?);
                    // A background program can retain the shell's stdout after the shell exits.
                    deadline=tokio::time::Instant::now()+Duration::from_millis(300);
                    continue;
                }
                _ = tokio::time::sleep_until(deadline) => {
                    if status.is_some() { break; }
                    stop_command(&mut child).await;
                    publish(&String::from_utf8_lossy(&log))?;
                    anyhow::bail!("初始化命令超时（10 分钟）");
                }
                _ = flush.tick() => {
                    if stopped()? {
                        if status.is_none() {stop_command(&mut child).await;}
                        publish(&String::from_utf8_lossy(&log))?;
                        return Ok(());
                    }
                    if changed { publish(&String::from_utf8_lossy(&log))?; changed=false; }
                    continue;
                }
            };
            if !chunk.is_empty() {
                log.extend_from_slice(chunk);
                const LIMIT: usize = 256 * 1024;
                if log.len() > LIMIT {
                    log.drain(..log.len() - LIMIT);
                }
                changed = true;
            }
        }
        publish(&String::from_utf8_lossy(&log))?;
        let exit = status.context("初始化命令已停止")?;
        ensure!(exit.success(), "初始化命令退出：{exit}");
        Ok(())
    })
}
