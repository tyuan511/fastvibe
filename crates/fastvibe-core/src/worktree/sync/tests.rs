use super::*;
use std::fs;
use tempfile::TempDir;

fn repo(parent: &Path, name: &str) -> Result<PathBuf> {
    let root = parent.join(name);
    fs::create_dir(&root)?;
    line(&root, &["init", "-b", "main"])?;
    for (key, value) in [
        ("user.name", "FastVibe Test"),
        ("user.email", "test@example.invalid"),
        ("commit.gpgsign", "false"),
    ] {
        line(&root, &["config", key, value])?;
    }
    Ok(root)
}
fn commit(root: &Path, name: &str, text: &str) -> Result<String> {
    fs::write(root.join(name), text)?;
    line(root, &["--literal-pathspecs", "add", "--", name])?;
    line(root, &["commit", "-m", text])?;
    line(root, &["rev-parse", "HEAD"])
}
#[test]
fn branch_picker_follows_checked_out_folders_and_guards_the_seen_head() -> Result<()> {
    let tmp = TempDir::new()?;
    let root = repo(tmp.path(), "one")?;
    let empty = status(&root)?.unwrap();
    assert!(empty.unborn && empty.commits.is_empty());
    commit(&root, "readme", "first")?;
    let initial = status(&root)?.unwrap();
    assert!(!initial.unborn);
    assert_eq!(initial.commits[0].subject, "first");
    assert_eq!(initial.default_branch.as_deref(), Some("main"));
    assert!(checkout(&root, "should-not-exist", true, &empty.changes.revision).is_err());
    checkout(&root, "feature/ui", true, &initial.changes.revision)?;
    commit(&root, "local", "feature work")?;
    let feature = status(&root)?.unwrap();
    assert_eq!(feature.commits.len(), 1);
    assert_eq!(feature.commits[0].subject, "feature work");
    let nested = tmp.path().join("linked\n目录");
    let args = ["worktree", "add", nested.to_str().unwrap(), "main"];
    line(&root, &args)?;
    let tree = status(&root)?.unwrap();
    assert_eq!(
        tree.branches
            .iter()
            .find(|b| b.name == "main")
            .unwrap()
            .worktree
            .as_ref(),
        Some(&nested.canonicalize()?)
    );
    assert!(checkout(&root, "main", false, &tree.changes.revision).is_err());
    assert_eq!(current_branch(&root)?.as_deref(), Some("feature/ui"));
    for bad in [
        "", "HEAD", "-bad", "a..b", "a@{b", "a/.b", "a.lock", "ends.", "@", "x/y/", "~bad", "a\\b",
        "a b",
    ] {
        assert!(!valid_branch_name(bad), "{bad}");
    }
    assert!(valid_branch_name("功能/界面"));
    Ok(())
}

#[test]
fn publish_fetch_and_pull_use_the_selected_local_remote_and_never_force_a_divergence() -> Result<()>
{
    let tmp = TempDir::new()?;
    let root = repo(tmp.path(), "local")?;
    let remote = tmp.path().join("remote.git");
    line(
        tmp.path(),
        &["init", "--bare", "-b", "main", remote.to_str().unwrap()],
    )?;
    commit(&root, "main", "one")?;
    line(
        &root,
        &["remote", "add", "origin", remote.to_str().unwrap()],
    )?;
    let publishing = tracking(&root)?.unwrap().push_target.unwrap();
    assert_eq!(
        publishing,
        PushTarget {
            remote: "origin".into(),
            branch: "main".into(),
            publish: true
        }
    );
    push_to(&root, "main", &publishing)?;
    let clean = tracking(&root)?.unwrap();
    assert_eq!(clean.ahead.zip(clean.behind), Some((0, 0)));
    assert!(clean.pushable);
    assert!(push_to(&root, "main", &publishing).is_err());
    commit(&root, "feature", "two")?;
    assert_eq!(tracking(&root)?.unwrap().ahead, Some(1));
    push(&root, "main")?;
    let peer = repo(tmp.path(), "peer")?;
    line(
        &peer,
        &["remote", "add", "origin", remote.to_str().unwrap()],
    )?;
    fetch(&peer, "origin")?;
    line(&peer, &["switch", "-C", "main", "--track", "origin/main"])?;
    commit(&peer, "other", "remote change")?;
    push(&peer, "main")?;
    fetch(&root, "origin")?;
    assert_eq!(tracking(&root)?.unwrap().behind, Some(1));
    assert!(pull(&root, "wrong", "origin/main").is_err());
    pull(&root, "main", "origin/main")?;
    assert_eq!(fs::read_to_string(root.join("other"))?, "remote change");
    commit(&root, "local", "unpublished")?;
    commit(&peer, "another", "remote only")?;
    push(&peer, "main")?;
    fetch(&root, "origin")?;
    let before = line(&root, &["rev-parse", "HEAD"])?;
    assert_eq!(
        tracking(&root)?
            .unwrap()
            .ahead
            .zip(tracking(&root)?.unwrap().behind),
        Some((1, 1))
    );
    assert!(pull(&root, "main", "origin/main").is_err());
    assert!(push(&root, "main").is_err());
    assert_eq!(line(&root, &["rev-parse", "HEAD"])?, before);
    Ok(())
}

#[test]
fn push_respects_explicit_target_and_detects_a_changed_remote_or_branch() -> Result<()> {
    let tmp = TempDir::new()?;
    let root = repo(tmp.path(), "local")?;
    commit(&root, "root", "initial")?;
    for remote in ["origin", "fork"] {
        let bare = tmp.path().join(remote);
        line(tmp.path(), &["init", "--bare", bare.to_str().unwrap()])?;
        line(&root, &["remote", "add", remote, bare.to_str().unwrap()])?;
    }
    line(&root, &["config", "branch.main.remote", "origin"])?;
    line(&root, &["config", "branch.main.merge", "refs/heads/trunk"])?;
    assert!(tracking(&root)?.unwrap().push_target.is_none());
    line(&root, &["config", "push.default", "upstream"])?;
    let upstream = tracking(&root)?.unwrap().push_target.unwrap();
    assert_eq!(upstream.branch, "trunk");
    line(&root, &["config", "branch.main.pushRemote", "fork"])?;
    assert!(push_to(&root, "main", &upstream).is_err());
    let target = tracking(&root)?.unwrap().push_target.unwrap();
    assert_eq!(target.branch, "main");
    assert_eq!(target.remote, "fork");
    push_to(&root, "main", &target)?;
    assert!(
        git(
            &tmp.path().join("fork"),
            &["show-ref", "--verify", "refs/heads/main"]
        )?
        .status
        .success()
    );
    assert!(
        !git(
            &tmp.path().join("origin"),
            &["show-ref", "--verify", "refs/heads/trunk"]
        )?
        .status
        .success()
    );
    line(&root, &["switch", "-c", "elsewhere"])?;
    assert!(push_to(&root, "main", &target).is_err());
    Ok(())
}

#[test]
fn commit_details_and_patch_describe_that_revision_after_the_file_changes_again() -> Result<()> {
    let tmp = TempDir::new()?;
    let root = repo(tmp.path(), "local")?;
    let old = commit(&root, "prior name", "initial content")?;
    let start = commit_details(&root, &old)?;
    assert_eq!(start.files[0].status, 'A');
    assert_eq!(start.files[0].line_counts, Some((1, 0)));
    line(&root, &["mv", "prior name", "new\n名称"])?;
    line(
        &root,
        &[
            "commit",
            "-m",
            "move recorded",
            "-m",
            "Why the path changed.\nKeep the history.",
        ],
    )?;
    let oid = line(&root, &["rev-parse", "HEAD"])?;
    fs::write(root.join("new\n名称"), "later local edit")?;
    let details = commit_details(&root, &oid)?;
    assert_eq!(details.author, "FastVibe Test");
    assert_eq!(
        details.body,
        "move recorded\n\nWhy the path changed.\nKeep the history."
    );
    assert_eq!(
        details.description,
        "Why the path changed.\nKeep the history."
    );
    assert_eq!(details.files.len(), 1);
    assert_eq!(
        details.files[0].previous.as_deref(),
        Some(Path::new("prior name"))
    );
    assert_eq!(details.files[0].path, Path::new("new\n名称"));
    assert_eq!(details.files[0].line_counts, Some((0, 0)));
    let browser::Preview::Text {
        value,
        truncated: false,
    } = commit_patch(&root, &oid, &details.files[0])?
    else {
        panic!("missing recorded patch")
    };
    assert!(value.contains("similarity index 100%"));
    assert!(!value.contains("later local edit"));
    assert!(commit_details(&root, "--all").is_err());
    fs::write(root.join("image"), [0, 1, 0, 2])?;
    line(&root, &["add", "image"])?;
    line(&root, &["commit", "-m", "binary file"])?;
    let oid = line(&root, &["rev-parse", "HEAD"])?;
    let details = commit_details(&root, &oid)?;
    assert_eq!(details.files[0].line_counts, None);
    assert!(matches!(
        commit_patch(&root, &oid, &details.files[0])?,
        browser::Preview::Binary
    ));
    Ok(())
}

#[test]
#[cfg(unix)]
fn remote_timeout_stops_helpers_before_they_write() -> Result<()> {
    use std::{process::Command, time::Duration};
    let tmp = TempDir::new()?;
    let mut command = Command::new("sh");
    command
        .current_dir(tmp.path())
        .args(["-c", "(sleep 0.2 && touch late) & wait"]);
    let error = run_remote(command, Duration::from_millis(35)).unwrap_err();
    assert!(error.to_string().contains("超时"));
    std::thread::sleep(Duration::from_millis(300));
    assert!(!tmp.path().join("late").exists());
    Ok(())
}

#[test]
fn only_commits_on_the_selected_remote_upstream_have_a_web_target() -> Result<()> {
    let tmp = TempDir::new()?;
    let root = repo(tmp.path(), "checkout")?;
    commit(&root, "base", "main")?;
    line(
        &root,
        &[
            "remote",
            "add",
            "origin",
            "git@github.com:Example/Project.git",
        ],
    )?;
    line(&root, &["switch", "-c", "feature"])?;
    let published = commit(&root, "a", "published")?;
    line(
        &root,
        &["update-ref", "refs/remotes/origin/feature", &published],
    )?;
    line(&root, &["branch", "--set-upstream-to", "origin/feature"])?;
    assert!(status(&root)?.unwrap().commits[0].pushed);

    let local = commit(&root, "b", "local")?;
    line(&root, &["update-ref", "refs/remotes/origin/other", &local])?;
    let flags = |s: Status| {
        s.commits
            .into_iter()
            .map(|c| (c.oid, c.pushed))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        flags(status(&root)?.unwrap()),
        vec![(local.clone(), false), (published.clone(), true)]
    );
    line(&root, &["update-ref", "-d", "refs/remotes/origin/feature"])?;
    assert!(status(&root)?.unwrap().commits.iter().all(|c| !c.pushed));

    line(&root, &["branch", "local-upstream", &published])?;
    line(&root, &["branch", "--set-upstream-to", "local-upstream"])?;
    assert!(status(&root)?.unwrap().commits.iter().all(|c| !c.pushed));
    Ok(())
}

#[test]
fn branch_status_resolves_linked_head_operation_and_web_target_from_git() -> Result<()> {
    let tmp = TempDir::new()?;
    let root = repo(tmp.path(), "main checkout")?;
    let oid = commit(&root, "a", "first")?;
    let linked = tmp.path().join("linked");
    line(
        &root,
        &[
            "worktree",
            "add",
            "--detach",
            linked.to_str().unwrap(),
            "HEAD",
        ],
    )?;
    line(
        &root,
        &[
            "remote",
            "add",
            "origin",
            "git@github.com:Example/Project.git",
        ],
    )?;
    let main = status(&root)?.unwrap();
    let other = status(&linked)?.unwrap();
    assert_eq!(
        main.github_repository.as_deref(),
        Some("https://github.com/Example/Project")
    );
    assert_eq!(project_github_repository(&root), main.github_repository);
    assert_eq!(project_github_repository(&linked), main.github_repository);
    assert!(!main.tree.linked);
    assert!(other.tree.linked && other.tree.branch.is_none());
    assert_eq!(other.tree.oid, Some(oid.clone()));

    // Let Git make its own rebase bookkeeping and conflicts in the linked checkout.
    line(&linked, &["switch", "-c", "feature"])?;
    commit(&linked, "a", "feature change")?;
    commit(&root, "a", "base change")?;
    assert!(!git(&linked, &["rebase", "main"])?.status.success());
    let conflict = inspect(&linked)?.unwrap();
    assert_eq!(conflict.operation, Some("变基"));
    assert_eq!(conflict.operation_step, Some((1, 1)));
    assert_eq!(conflict.conflicts, 1);
    assert_eq!(inspect(&root)?.unwrap().operation, None);
    line(&linked, &["rebase", "--abort"])?;
    assert_eq!(inspect(&linked)?.unwrap().operation_step, None);
    for url in [
        "ssh://git@ssh.github.com:443/Example/Project.git",
        "https://demo@www.github.com/Example/Project/",
    ] {
        assert_eq!(github_repository(url), main.github_repository);
    }
    for url in [
        "https://example.org/Example/Project",
        "github.com.bad:Example/Project",
        "file:///tmp/repo",
        "git@github.com:a/../b",
        "git@github.com:../b",
    ] {
        assert!(github_repository(url).is_none());
    }
    line(
        &root,
        &[
            "remote",
            "set-url",
            "origin",
            "https://example.org/Example/Project",
        ],
    )?;
    line(
        &root,
        &[
            "remote",
            "add",
            "upstream",
            "git@github.com:Upstream/Source.git",
        ],
    )?;
    assert_eq!(project_github_repository(&root), None);
    line(&root, &["config", "branch.main.remote", "upstream"])?;
    assert_eq!(
        project_github_repository(&root).as_deref(),
        Some("https://github.com/Upstream/Source")
    );
    assert_eq!(project_github_repository(&linked), None);
    Ok(())
}
