//! Some Claude CLI releases omit the cache-write buckets from stdout. Look
//! up only the bound session, and read at most the last MiB of its transcript.
use super::written_ttl;
use serde_json::Value;
use std::{
    fs::{self, File},
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};

const LIMIT: u64 = 1 << 20;

fn recorded_ttl(path: &Path, session: &str) -> Option<u64> {
    if !fs::symlink_metadata(path).ok()?.is_file() {
        return None;
    }
    let mut file = File::open(path).ok()?;
    let start = file.metadata().ok()?.len().saturating_sub(LIMIT);
    file.seek(SeekFrom::Start(start.saturating_sub(1))).ok()?;
    let mut tail = Vec::new();
    file.take(LIMIT + 1).read_to_end(&mut tail).ok()?;
    let tail = if start > 0 {
        &tail[tail.iter().position(|b| *b == b'\n')? + 1..]
    } else {
        &tail
    };
    tail.rsplit(|b| *b == b'\n').find_map(|line| {
        if !line.windows(10).any(|s| s == b"ephemeral_") {
            return None;
        }
        let row: Value = serde_json::from_slice(line).ok()?;
        if row["type"] != "assistant"
            || row["isSidechain"] == true
            || !row["agent_id"].is_null()
            || row["isApiErrorMessage"] == true
            || !row["parent_tool_use_id"].is_null()
            || row["message"]["model"] == "<synthetic>"
            || row["sessionId"].as_str().is_some_and(|id| id != session)
        {
            return None;
        }
        written_ttl(&row["message"]["usage"])
    })
}

fn in_projects(projects: &Path, cwd: &Path, session: &str) -> Option<u64> {
    if session.is_empty()
        || !session
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
    {
        return None;
    }
    let name = format!("{session}.jsonl");
    let dir = fs::canonicalize(cwd).unwrap_or_else(|_| cwd.to_owned());
    let folder = dir
        .to_string_lossy()
        .replace(|c: char| !c.is_ascii_alphanumeric(), "-");
    let direct = projects.join(folder);
    if !fs::symlink_metadata(&direct).is_ok_and(|m| m.is_symlink()) && direct.join(&name).is_file()
    {
        return recorded_ttl(&direct.join(&name), session);
    }
    // Includes renamed, Unicode-normalized, and hash-shortened project directories.
    fs::read_dir(projects)
        .ok()?
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()) && e.path() != direct)
        .find_map(|e| recorded_ttl(&e.path().join(&name), session))
}

fn configured_projects() -> Option<PathBuf> {
    std::env::var_os("CLAUDE_CONFIG_DIR")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::home_dir().map(|p| p.join(".claude")))
        .map(|p| p.join("projects"))
}

pub(in crate::harness) async fn transcript_ttl(cwd: PathBuf, id: String) -> Option<u64> {
    tokio::task::spawn_blocking(move || in_projects(&configured_projects()?, &cwd, &id))
        .await
        .ok()
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::io::Write;

    #[test]
    fn only_complete_main_thread_lines_of_the_bound_file_supply_a_ttl() {
        let tmp = tempfile::tempdir().unwrap();
        let proj = tmp.path().join("renamed-project");
        fs::create_dir(&proj).unwrap();
        let path = proj.join("my-session.jsonl");
        let mut out = File::create(&path).unwrap();
        let mut row = json!({"type":"assistant","sessionId":"my-session","message":{
            "usage":{"cache_creation":{"ephemeral_1h_input_tokens":9}}}});
        writeln!(out, "{row}").unwrap();
        row["message"]["usage"]["cache_creation"]["ephemeral_5m_input_tokens"] = json!(17);
        row["sessionId"] = json!("another");
        writeln!(out, "{row}").unwrap();
        row["sessionId"] = json!("my-session");
        row["isSidechain"] = json!(true);
        writeln!(out, "{row}").unwrap();
        let read = |id| in_projects(tmp.path(), &proj, id);
        assert_eq!(read("my-session"), Some(super::super::HOUR));
        assert_eq!(read("../my-session"), None);
        assert_eq!(read("missing"), None);
        // A clipped line in the tail is never eligible.
        row["isSidechain"] = json!(false);
        row["padding"] = json!("x".repeat(LIMIT as usize));
        writeln!(out, "{row}").unwrap();
        assert_eq!(read("my-session"), None);
    }
}
