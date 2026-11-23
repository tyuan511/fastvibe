use super::*;

struct Repo(tempfile::TempDir);
impl Repo {
    fn new() -> Self {
        let repo = Self(tempfile::tempdir().unwrap());
        repo.run(&["init", "-q", "--template=", "-b", "main"]);
        repo.run(&["config", "user.name", "Test"]);
        repo.run(&["config", "user.email", "test@example.invalid"]);
        repo.run(&["config", "commit.gpgsign", "false"]);
        repo.run(&["config", "core.autocrlf", "false"]);
        repo
    }
    fn root(&self) -> &Path {
        self.0.path()
    }
    fn run(&self, args: &[&str]) -> String {
        String::from_utf8(stdout(git(self.root(), args).unwrap()).unwrap()).unwrap()
    }
    fn put(&self, path: &str, data: &str) {
        fs::write(self.root().join(path), data).unwrap();
    }
    fn revision(&self) -> Revision {
        browser::changes(self.root()).unwrap().unwrap().revision
    }
    fn base(&self) {
        for p in ["one", "two", "three"] {
            self.put(p, &format!("{p}\n"));
        }
        self.run(&["add", "-A"]);
        self.run(&["commit", "-qm", "base"]);
    }
}
fn paths(names: &[&str]) -> Vec<PathBuf> {
    names.iter().map(PathBuf::from).collect()
}

#[test]
fn selected_current_contents_commit_preserves_other_index_entries_and_literal_paths() {
    let repo = Repo::new();
    repo.base();
    repo.put("one", "one staged\n");
    repo.run(&["add", "one"]);
    repo.put("one", "latest one\n");
    repo.put("two", "precious staged\n");
    repo.run(&["add", "two"]);
    repo.put("two", "unrelated working\n");
    let literal = ":(glob) shell [a]\tline\n2";
    repo.put(literal, "literal\n");
    let selection = paths(&["one", literal]);
    let rev = repo.revision();
    assert_eq!(rev.branch(), Some("main"));
    commit_changes(repo.root(), &selection, "selected\n\nbody", &rev).unwrap();
    assert_eq!(repo.run(&["show", "HEAD:one"]), "latest one");
    assert_eq!(repo.run(&["show", &format!("HEAD:{literal}")]), "literal");
    assert_eq!(repo.run(&["show", "HEAD:two"]), "two");
    assert_eq!(repo.run(&["show", ":two"]), "precious staged");
    assert_eq!(repo.run(&["diff", "--cached", "--name-only"]), "two");
    assert_eq!(
        fs::read_to_string(repo.root().join("two")).unwrap(),
        "unrelated working\n"
    );
    assert!(commit_changes(repo.root(), &selection, "again", &rev).is_err());
}

#[test]
fn rename_is_selected_by_either_name_and_restored_or_committed_as_a_unit() {
    let repo = Repo::new();
    repo.base();
    repo.run(&["mv", "one", "new name"]);
    repo.put("new name", "more\n");
    discard_changes(repo.root(), &paths(&["new name"]), &repo.revision()).unwrap();
    assert_eq!(repo.run(&["status", "--short"]), "");
    assert_eq!(
        fs::read_to_string(repo.root().join("one")).unwrap(),
        "one\n"
    );
    repo.run(&["mv", "one", "new name"]);
    repo.put("new name", "latest\n");
    commit_changes(repo.root(), &paths(&["one"]), "rename", &repo.revision()).unwrap();
    assert_eq!(repo.run(&["show", "HEAD:new name"]), "latest");
    assert_eq!(repo.run(&["status", "--short"]), "");
    assert!(
        !git(repo.root(), &["cat-file", "-e", "HEAD:one"])
            .unwrap()
            .status
            .success()
    );
}

#[test]
fn discard_restores_head_in_both_layers_and_unlinks_only_selected_new_files() {
    let repo = Repo::new();
    repo.base();
    repo.put("one", "staged");
    repo.run(&["add", "one"]);
    repo.put("one", "also working");
    repo.put("two", "unrelated");
    repo.run(&["add", "two"]);
    repo.put("two", "latest other");
    repo.put("added", "added");
    repo.run(&["add", "added"]);
    repo.put("added", "newer");
    repo.put("untracked", "#");
    repo.put("leave", "leave");
    repo.run(&["rm", "three"]);
    discard_changes(
        repo.root(),
        &paths(&["one", "three", "added", "untracked"]),
        &repo.revision(),
    )
    .unwrap();
    assert_eq!(repo.run(&["show", ":one"]), "one");
    assert_eq!(
        fs::read_to_string(repo.root().join("one")).unwrap(),
        "one\n"
    );
    assert_eq!(
        fs::read_to_string(repo.root().join("three")).unwrap(),
        "three\n"
    );
    for p in ["added", "untracked"] {
        assert!(!repo.root().join(p).exists());
    }
    assert_eq!(repo.run(&["show", ":two"]), "unrelated");
    assert_eq!(
        fs::read_to_string(repo.root().join("two")).unwrap(),
        "latest other"
    );
    assert!(repo.root().join("leave").exists());
}

#[test]
fn unborn_and_detached_heads_and_preflight_refusal() {
    let repo = Repo::new();
    repo.put("x", "x");
    repo.put("y", "y");
    repo.run(&["add", "y"]);
    let unborn = repo.revision();
    assert_eq!(unborn.oid(), None);
    discard_changes(repo.root(), &paths(&["y"]), &unborn).unwrap();
    assert!(!repo.root().join("y").exists());
    commit_changes(repo.root(), &paths(&["x"]), "first", &unborn).unwrap();
    let initial = repo.revision();
    repo.run(&["switch", "-qc", "other"]);
    repo.put("x", "edit");
    repo.put("untracked", "u");
    assert!(discard_changes(repo.root(), &paths(&["x"]), &initial).is_err());
    let current = repo.revision();
    assert!(discard_changes(repo.root(), &paths(&["untracked", "unknown"]), &current).is_err());
    assert!(discard_changes(repo.root(), &paths(&["../outside"]), &current).is_err());
    repo.run(&["switch", "--detach", "-q"]);
    assert_eq!(repo.revision().branch(), None);
    assert!(discard_changes(repo.root(), &paths(&["x"]), &current).is_err());
    commit_changes(repo.root(), &paths(&["x"]), "detached", &repo.revision()).unwrap();
    assert_eq!(repo.run(&["show", "HEAD:x"]), "edit");
    assert!(repo.root().join("untracked").exists());
}

#[test]
fn git_lock_operation_or_conflict_prevents_partial_changes() {
    let repo = Repo::new();
    repo.base();
    repo.put("one", "pending");
    repo.put("tmp", "t");
    let rev = repo.revision();
    let guard = begin_write(repo.root()).unwrap();
    assert!(discard_changes(repo.root(), &paths(&["one"]), &rev).is_err());
    assert!(begin_write(repo.root()).is_err());
    drop(guard);
    for marker in ["index.lock", "MERGE_HEAD"] {
        let p = repo.root().join(".git").join(marker);
        fs::write(&p, "").unwrap();
        assert!(commit_changes(repo.root(), &paths(&["tmp"]), "no", &rev).is_err());
        assert!(discard_changes(repo.root(), &paths(&["one"]), &rev).is_err());
        fs::remove_file(p).unwrap();
    }
    assert_eq!(repo.run(&["diff", "--cached", "--name-only"]), "");
    assert!(repo.root().join("tmp").exists());
    repo.run(&["restore", "one"]);
    repo.run(&["switch", "-qc", "other"]);
    repo.put("one", "side");
    repo.run(&["commit", "-qam", "side"]);
    repo.run(&["switch", "-q", "main"]);
    repo.put("one", "main");
    repo.run(&["commit", "-qam", "main"]);
    assert!(
        !git(repo.root(), &["merge", "other"])
            .unwrap()
            .status
            .success()
    );
    assert!(discard_changes(repo.root(), &paths(&["tmp"]), &repo.revision()).is_err());
    assert!(repo.root().join("tmp").exists());
}

#[cfg(unix)]
#[test]
fn hook_failure_and_locked_worktree_do_not_leak_temporary_staging() {
    use std::os::unix::fs::PermissionsExt;
    let repo = Repo::new();
    repo.base();
    repo.put("two", "previously staged");
    repo.run(&["add", "two"]);
    repo.put("two", "still working");
    repo.put("from clipboard", "new");
    let hooks = repo.root().join(".git/hooks");
    fs::create_dir_all(&hooks).unwrap();
    repo.run(&["config", "core.hooksPath", hooks.to_str().unwrap()]);
    let hook = hooks.join("pre-commit");
    fs::write(&hook, "#!/bin/sh\necho hook-refused >&2\nexit 1\n").unwrap();
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o700)).unwrap();
    let index = repo.root().join(".git/index");
    let prior = fs::read(&index).unwrap();
    let rev = repo.revision();
    let err = commit_changes(repo.root(), &paths(&["from clipboard"]), "fail", &rev).unwrap_err();
    assert!(err.to_string().contains("hook-refused"));
    assert_eq!(fs::read(index).unwrap(), prior);
    assert_eq!(repo.revision(), rev);
    assert_eq!(repo.run(&["show", ":two"]), "previously staged");
    assert!(!repo.root().join(".git/index.lock").exists());
}

#[cfg(unix)]
#[test]
fn dropping_symlinks_does_not_follow_them_and_directories_are_never_cleaned() {
    let repo = Repo::new();
    repo.base();
    let outside = tempfile::tempdir().unwrap();
    let important = outside.path().join("keep");
    fs::write(&important, b"keep").unwrap();
    std::os::unix::fs::symlink(&important, repo.root().join("link")).unwrap();
    fs::create_dir(repo.root().join("dir")).unwrap();
    repo.put("dir/new", "keep");
    let rev = repo.revision();
    assert!(discard_changes(repo.root(), &paths(&["dir"]), &rev).is_err());
    discard_changes(repo.root(), &paths(&["link"]), &rev).unwrap();
    assert_eq!(fs::read(important).unwrap(), b"keep");
    assert!(repo.root().join("dir/new").exists());
}

#[cfg(unix)]
#[test]
fn failed_checkout_filter_restores_selected_workfiles_and_index() {
    let repo = Repo::new();
    repo.put(".gitattributes", "z filter=block\n");
    repo.put("a", "original a\n");
    repo.put("z", "original z\n");
    repo.run(&["add", "-A"]);
    repo.run(&["commit", "-qm", "base"]);
    repo.put("a", "staged a");
    repo.run(&["add", "a"]);
    repo.put("a", "working a");
    repo.put("z", "working z");
    repo.put("new file", "private");
    repo.run(&["config", "filter.block.clean", "cat"]);
    repo.run(&["config", "filter.block.smudge", "false"]);
    repo.run(&["config", "filter.block.required", "true"]);
    let index = repo.root().join(".git/index");
    let rev = repo.revision();
    let prior = fs::read(&index).unwrap();
    assert!(discard_changes(repo.root(), &paths(&["a", "z", "new file"]), &rev).is_err());
    assert_eq!(fs::read(index).unwrap(), prior);
    assert_eq!(
        fs::read_to_string(repo.root().join("a")).unwrap(),
        "working a"
    );
    assert_eq!(
        fs::read_to_string(repo.root().join("z")).unwrap(),
        "working z"
    );
    assert_eq!(
        fs::read_to_string(repo.root().join("new file")).unwrap(),
        "private"
    );
}

#[test]
fn submodule_removed_from_worktree_and_index_is_still_protected() {
    let repo = Repo::new();
    repo.base();
    let nested = Repo::new();
    nested.base();
    repo.run(&[
        "-c",
        "protocol.file.allow=always",
        "submodule",
        "add",
        "-q",
        nested.root().to_str().unwrap(),
        "nested",
    ]);
    repo.run(&["commit", "-qm", "module"]);
    repo.run(&["rm", "-f", "nested"]);
    let before = repo.run(&["diff", "--cached", "--raw"]);
    let revision = repo.revision();
    for result in [
        commit_changes(repo.root(), &paths(&["nested"]), "no", &revision),
        discard_changes(repo.root(), &paths(&["nested"]), &revision),
    ] {
        assert!(result.unwrap_err().to_string().contains("子仓库"));
    }
    assert_eq!(repo.run(&["diff", "--cached", "--raw"]), before);
}

#[cfg(unix)]
#[test]
fn concurrent_writes_share_the_lock_across_subdirectories_but_not_linked_worktrees() {
    use std::{
        os::unix::fs::PermissionsExt,
        time::{Duration, Instant},
    };
    let repo = Repo::new();
    repo.base();
    repo.put("one", "changed");
    repo.put("keep", "new");
    let peer = tempfile::tempdir().unwrap();
    let linked = peer.path().join("linked");
    repo.run(&[
        "worktree",
        "add",
        "-q",
        "-b",
        "side",
        linked.to_str().unwrap(),
    ]);
    let hooks = repo.root().join(".git/hooks");
    fs::create_dir_all(&hooks).unwrap();
    repo.run(&["config", "core.hooksPath", hooks.to_str().unwrap()]);
    let hook = hooks.join("pre-commit");
    fs::write(&hook,"#!/bin/sh\ntouch .git/busy-test\ni=0\nwhile test ! -e .git/release-test; do i=$((i+1)); test $i -lt 200 || exit 1; sleep 0.05; done\n").unwrap();
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o700)).unwrap();
    let cwd = repo.root().to_owned();
    let rev = repo.revision();
    std::thread::scope(|scope| {
        let first = scope.spawn(|| commit_changes(&cwd, &paths(&["one"]), "commit", &rev));
        let deadline = Instant::now() + Duration::from_secs(8);
        while !cwd.join(".git/busy-test").exists() {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(10));
        }
        fs::create_dir(cwd.join("dir")).unwrap();
        assert!(discard_changes(&cwd.join("dir"), &paths(&["keep"]), &rev).is_err());
        let parallel = begin_write(&linked).unwrap();
        drop(parallel);
        fs::write(cwd.join(".git/release-test"), []).unwrap();
        first.join().unwrap().unwrap();
    });
    assert_eq!(repo.run(&["show", "HEAD:one"]), "changed");
    assert!(repo.root().join("keep").exists());
}

#[test]
fn two_detached_worktrees_at_the_same_commit_cannot_reuse_a_review_revision() {
    let repo = Repo::new();
    repo.base();
    repo.run(&["switch", "--detach", "-q"]);
    let peer = tempfile::tempdir().unwrap();
    let linked = peer.path().join("separate");
    repo.run(&[
        "worktree",
        "add",
        "-q",
        "--detach",
        linked.to_str().unwrap(),
    ]);
    fs::write(linked.join("one"), "other user edit").unwrap();
    let revision = repo.revision();
    let other = Revision::read(&linked).unwrap();
    assert_eq!(other.oid(), revision.oid());
    assert_eq!(other.branch(), revision.branch());
    assert!(discard_changes(&linked, &paths(&["one"]), &revision).is_err());
    assert_eq!(
        fs::read_to_string(linked.join("one")).unwrap(),
        "other user edit"
    );
}

#[test]
fn renames_do_not_overwrite_a_reused_old_name_even_if_git_ignores_it() {
    let repo = Repo::new();
    repo.base();
    repo.run(&["mv", "one", "renamed"]);
    repo.put("one", "new unrelated content");
    let rev = repo.revision();
    for ignore in [false, true] {
        if ignore {
            repo.put(".gitignore", "/one\n");
        }
        assert!(discard_changes(repo.root(), &paths(&["renamed"]), &rev).is_err());
        assert!(commit_changes(repo.root(), &paths(&["renamed"]), "no", &rev).is_err());
        assert_eq!(
            fs::read_to_string(repo.root().join("one")).unwrap(),
            "new unrelated content"
        );
    }
    discard_changes(repo.root(), &paths(&["one", "renamed"]), &rev).unwrap();
    assert_eq!(
        fs::read_to_string(repo.root().join("one")).unwrap(),
        "one\n"
    );
}

#[cfg(unix)]
#[test]
fn rollback_preserves_editor_writes_that_differ_from_both_git_versions() {
    let repo = Repo::new();
    repo.put(".gitattributes", "z filter=race\n");
    repo.put("a", "HEAD a");
    repo.put("z", "HEAD z");
    repo.run(&["add", "-A"]);
    repo.run(&["commit", "-qm", "base"]);
    repo.put("a", "draft before discard");
    repo.put("z", "edited z");
    repo.run(&["config", "filter.race.clean", "cat"]);
    repo.run(&[
        "config",
        "filter.race.smudge",
        "printf 'parallel save' > a; exit 1",
    ]);
    repo.run(&["config", "filter.race.required", "true"]);
    let err = discard_changes(repo.root(), &paths(&["a", "z"]), &repo.revision())
        .unwrap_err()
        .to_string();
    assert!(err.contains("备份保存在"), "{err}");
    assert_eq!(
        fs::read_to_string(repo.root().join("a")).unwrap(),
        "parallel save"
    );
    let backup = fs::read_dir(repo.root().join(".git"))
        .unwrap()
        .filter_map(Result::ok)
        .find(|e| {
            e.file_name()
                .to_string_lossy()
                .starts_with("fastvibe-discard-")
        })
        .unwrap();
    assert_eq!(
        fs::read_to_string(backup.path().join("a")).unwrap(),
        "draft before discard"
    );
}
