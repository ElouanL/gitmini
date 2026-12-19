//! `worktree_add`, `worktree_remove`, `worktree_prune` and `worktree_changes`.
//!
//! Every refusal is made before git runs (the spawn count does not move), `--force` is never passed, and removing a
//! worktree cannot lose work: changes are refused or stashed, a detached HEAD that no ref holds is refused.
mod common;
mod index_support;

use std::path::{Path, PathBuf};

use gitmini_core::read::status::RepoArgs;
use gitmini_core::read::worktrees::{WorktreeChangesArgs, worktree_changes, worktree_list};
use gitmini_core::repo::{RepoOpenArgs, repo_open};
use gitmini_core::state::WriteSpec;
use gitmini_core::types::WorktreeInfo;
use gitmini_core::write::runner;
use gitmini_core::write::worktree::{
    WorktreeAddArgs, WorktreePruneArgs, WorktreeRemoveArgs, WorktreeTarget, worktree_add,
    worktree_prune, worktree_remove,
};
use index_support::{Fx, Opened, code, detail_str};

fn p(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

async fn list(o: &Opened) -> Vec<WorktreeInfo> {
    worktree_list(&o.state, RepoArgs { repo_id: o.id })
        .await
        .expect("worktree_list")
}

async fn add(
    o: &Opened,
    path: &Path,
    target: WorktreeTarget,
) -> gitmini_core::AppResult<WorktreeInfo> {
    worktree_add(
        &o.state,
        WorktreeAddArgs {
            repo_id: o.id,
            path: p(path),
            target,
        },
    )
    .await
}

fn branch(name: &str) -> WorktreeTarget {
    WorktreeTarget::Branch { name: name.into() }
}

fn new_branch(name: &str, start: Option<&str>) -> WorktreeTarget {
    WorktreeTarget::NewBranch {
        name: name.into(),
        start_point: start.map(Into::into),
    }
}

async fn remove(
    o: &Opened,
    path: &Path,
    stash: bool,
) -> gitmini_core::AppResult<gitmini_core::write::worktree::WorktreeRemoveResult> {
    worktree_remove(
        &o.state,
        WorktreeRemoveArgs {
            repo_id: o.id,
            path: p(path),
            stash_changes: stash,
        },
    )
    .await
}

/// A linked worktree made with git itself, on a new branch.
fn linked(fx: &Fx, dir: &str, new: &str) -> PathBuf {
    let wt = fx.root.join(dir);
    fx.git(&["worktree", "add", "-q", "-b", new, &p(&wt), "main"]);
    wt
}

fn g(dir: &Path, fx: &Fx, args: &[&str]) {
    let out = fx.git_raw_in(dir, args);
    assert!(out.status.success(), "git {args:?}: {out:?}");
}

/// Every git launch of this test run that touched `needle` (the spawn journal is process-wide). The folder is
/// recognised by its last two components, which hold the unique name of the test run: the rest of the path may be
/// spelled differently (8.3 short names of a Windows temp folder, `\\` or `/`).
fn spawns_with(needle: &str) -> Vec<Vec<String>> {
    let comps: Vec<String> = Path::new(needle)
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    let tail = comps[comps.len().saturating_sub(2)..].join("/");
    runner::spawn_journal()
        .into_iter()
        .filter(|r| r.argv.iter().any(|a| a.replace('\\', "/").contains(&tail)))
        .map(|r| r.argv)
        .collect()
}

/// A detached worktree whose only commit is held by nothing but its own HEAD; returns the folder and that commit.
fn lost_commit_worktree(fx: &Fx, dir: &str) -> (PathBuf, String) {
    let lost = fx.root.join(dir);
    fx.git(&["worktree", "add", "-q", "--detach", &p(&lost), "main"]);
    std::fs::write(lost.join("only-here.txt"), "x\n").unwrap();
    g(&lost, fx, &["add", "only-here.txt"]);
    g(&lost, fx, &["commit", "-q", "-m", "only here"]);
    let head = fx.git_raw_in(&lost, &["rev-parse", "HEAD"]);
    let head = String::from_utf8_lossy(&head.stdout).trim().to_string();
    (lost, head)
}

fn reason(e: &gitmini_core::AppError) -> String {
    detail_str(e, "reason").unwrap_or_default()
}

// ── add

#[tokio::test]
async fn adds_a_worktree_on_a_new_branch_from_a_start_point() {
    let fx = Fx::load("divergent");
    let o = fx.open().await;
    let dest = fx.root.join("feature-login");
    let w = add(&o, &dest, new_branch("login", Some("feature")))
        .await
        .expect("add");
    assert_eq!(w.name, "feature-login");
    assert_eq!(w.head.branch.as_deref(), Some("login"));
    assert_eq!(w.head.oid.as_deref(), Some(fx.rev("feature").as_str()));
    assert!(!w.is_main && !w.is_current && !w.missing);
    assert!(dest.join(".git").exists(), "checked out on disk");
    assert_eq!(fx.rev("login"), fx.rev("feature"));
    assert_eq!(list(&o).await.len(), 2);
}

#[tokio::test]
async fn a_new_branch_starts_from_head_when_no_start_point_is_given() {
    let fx = Fx::load("divergent");
    let o = fx.open().await;
    let w = add(&o, &fx.root.join("topic"), new_branch("topic", None))
        .await
        .unwrap();
    assert_eq!(w.head.oid.as_deref(), Some(fx.rev("HEAD").as_str()));
}

#[tokio::test]
async fn adds_a_worktree_on_an_existing_free_branch() {
    let fx = Fx::load("divergent");
    let o = fx.open().await;
    let w = add(&o, &fx.root.join("feat"), branch("feature"))
        .await
        .unwrap();
    assert_eq!(w.head.branch.as_deref(), Some("feature"));
}

#[tokio::test]
async fn adds_a_detached_worktree_on_a_commit() {
    let fx = Fx::load("divergent");
    let o = fx.open().await;
    let oid = fx.rev("feature");
    let w = add(
        &o,
        &fx.root.join("peek"),
        WorktreeTarget::Detached { oid: oid.clone() },
    )
    .await
    .unwrap();
    assert!(w.head.detached && w.head.branch.is_none());
    assert_eq!(w.head.oid.as_deref(), Some(oid.as_str()));
}

#[tokio::test]
async fn a_branch_held_by_any_worktree_is_refused_before_git() {
    let fx = Fx::load("divergent");
    let other = linked(&fx, "other", "held");
    let o = fx.open().await;
    let spawned = fx.spawn_count();

    // held by the worktree this one is opened on
    let e = add(&o, &fx.root.join("a"), branch("main"))
        .await
        .unwrap_err();
    assert_eq!(
        (code(&e), reason(&e).as_str()),
        ("INVALID_ARGUMENT", "checked-out-elsewhere")
    );
    assert!(Path::new(&detail_str(&e, "path").unwrap()).ends_with("repo"));
    assert_eq!(detail_str(&e, "name").as_deref(), Some("main"));
    // held by another one
    let e = add(&o, &fx.root.join("b"), branch("held"))
        .await
        .unwrap_err();
    assert_eq!(reason(&e), "checked-out-elsewhere");
    assert_eq!(
        detail_str(&e, "path")
            .map(PathBuf::from)
            .and_then(|x| x.canonicalize().ok()),
        other.canonicalize().ok()
    );
    assert_eq!(fx.spawn_count(), spawned, "refused before git");
    assert!(!fx.root.join("a").exists() && !fx.root.join("b").exists());
}

// Opened on a linked worktree, the main worktree (and the one this tab is on) still hold their branches.
#[tokio::test]
async fn a_branch_held_by_the_main_worktree_is_refused_before_git_from_a_linked_one() {
    let fx = Fx::load("divergent");
    let wt = linked(&fx, "other", "held");
    let o = fx.open_at(&wt).await;
    let spawned = fx.spawn_count();

    let e = add(&o, &fx.root.join("a"), branch("main"))
        .await
        .unwrap_err();
    assert_eq!(
        (code(&e), reason(&e).as_str()),
        ("INVALID_ARGUMENT", "checked-out-elsewhere")
    );
    assert!(Path::new(&detail_str(&e, "path").unwrap()).ends_with("repo"));
    // held by the worktree this one is opened on
    let e = add(&o, &fx.root.join("b"), branch("held"))
        .await
        .unwrap_err();
    assert_eq!(reason(&e), "checked-out-elsewhere");
    assert_eq!(fx.spawn_count(), spawned, "refused before git");
    assert!(!fx.root.join("a").exists() && !fx.root.join("b").exists());
}

#[tokio::test]
async fn the_destination_is_checked_before_git() {
    let fx = Fx::load("divergent");
    let o = fx.open().await;
    let taken = fx.root.join("taken");
    std::fs::create_dir(&taken).unwrap();
    std::fs::write(taken.join("file"), "x").unwrap();
    let empty = fx.root.join("empty");
    std::fs::create_dir(&empty).unwrap();
    let existing = linked(&fx, "existing", "ex");
    let spawned = fx.spawn_count();

    let relative = WorktreeAddArgs {
        repo_id: o.id,
        path: "relative/dir".into(),
        target: new_branch("n1", None),
    };
    let e = worktree_add(&o.state, relative).await.unwrap_err();
    assert_eq!(
        (code(&e), reason(&e).as_str()),
        ("INVALID_ARGUMENT", "relative")
    );

    let e = add(&o, &taken, new_branch("n2", None)).await.unwrap_err();
    assert_eq!(
        (code(&e), reason(&e).as_str()),
        ("ALREADY_EXISTS", "not-empty")
    );

    let inside_git = fx.path.join(".git/worktrees/nested");
    let e = add(&o, &inside_git, new_branch("n3", None))
        .await
        .unwrap_err();
    assert_eq!(reason(&e), "inside-git-dir");
    let e = add(
        &o,
        &fx.path.join(".git").join("x/../y"),
        new_branch("n3", None),
    )
    .await
    .unwrap_err();
    assert_eq!(reason(&e), "inside-git-dir", "`..` does not get around it");

    let e = add(&o, &existing, new_branch("n4", None))
        .await
        .unwrap_err();
    assert_eq!(code(&e), "ALREADY_EXISTS");
    assert_eq!(fx.spawn_count(), spawned, "none of them reached git");

    // an existing EMPTY folder is fine
    add(&o, &empty, new_branch("n5", None))
        .await
        .expect("empty folder");
}

#[tokio::test]
async fn the_target_is_checked_before_git() {
    let fx = Fx::load("divergent");
    let o = fx.open().await;
    let spawned = fx.spawn_count();
    let dest = fx.root.join("t");

    let e = add(&o, &dest, new_branch("bad name", None))
        .await
        .unwrap_err();
    assert_eq!(code(&e), "INVALID_ARGUMENT");
    let e = add(&o, &dest, new_branch("main", None)).await.unwrap_err();
    assert_eq!(code(&e), "ALREADY_EXISTS", "the name is taken");
    let e = add(&o, &dest, new_branch("ok", Some("no-such-ref")))
        .await
        .unwrap_err();
    assert_eq!(code(&e), "NOT_FOUND");
    let e = add(&o, &dest, new_branch("ok", Some("--upload-pack=x")))
        .await
        .unwrap_err();
    assert_eq!(
        code(&e),
        "INVALID_ARGUMENT",
        "an option is not a start point"
    );
    let e = add(&o, &dest, branch("no-such-branch")).await.unwrap_err();
    assert_eq!(code(&e), "NOT_FOUND");
    let e = add(&o, &dest, WorktreeTarget::Detached { oid: "zz".into() })
        .await
        .unwrap_err();
    assert_eq!(code(&e), "INVALID_ARGUMENT");
    assert_eq!(fx.spawn_count(), spawned);
    assert!(!dest.exists());
}

// ── remove

#[tokio::test]
async fn removes_a_clean_worktree_and_keeps_its_branch() {
    let fx = Fx::load("divergent");
    // an ignored file is not a change for git: it goes with the folder
    std::fs::write(fx.root.join("excludes"), "build/\n").unwrap();
    fx.git(&["config", "core.excludesFile", &p(&fx.root.join("excludes"))]);
    let wt = linked(&fx, "wt", "gone-soon");
    std::fs::create_dir_all(wt.join("build")).unwrap();
    std::fs::write(wt.join("build/out.o"), "o").unwrap();
    let o = fx.open().await;

    let r = remove(&o, &wt, false).await.expect("remove");
    assert!(!r.stashed);
    assert!(!wt.exists());
    assert_eq!(list(&o).await.len(), 1);
    assert_eq!(fx.rev("gone-soon"), fx.rev("main"), "the branch is kept");
    let git_calls = spawns_with(&p(&wt));
    assert!(!git_calls.is_empty());
    assert!(
        git_calls
            .iter()
            .all(|a| !a.iter().any(|x| x == "--force" || x == "-f")),
        "never forced: {git_calls:?}"
    );
}

#[tokio::test]
async fn a_worktree_with_changes_is_refused_and_untouched() {
    let fx = Fx::load("divergent");
    let wt = linked(&fx, "wt", "dirty");
    std::fs::write(wt.join("untracked.txt"), "u").unwrap();
    let tracked = std::fs::read_dir(&wt)
        .unwrap()
        .filter_map(Result::ok)
        .map(|e| e.path())
        .find(|p| {
            p.is_file()
                && p.file_name().unwrap() != ".git"
                && p.file_name().unwrap() != "untracked.txt"
        })
        .expect("a tracked file");
    std::fs::write(&tracked, "modified\n").unwrap();
    let o = fx.open().await;

    let e = remove(&o, &wt, false).await.unwrap_err();
    assert_eq!(code(&e), "DIRTY_WORKTREE");
    assert_eq!(e.detail("files").and_then(|v| v.as_u64()), Some(2));
    assert_eq!(index_support::detail_strs(&e, "paths").len(), 2);
    assert!(wt.exists(), "nothing was removed");
    assert_eq!(std::fs::read_to_string(&tracked).unwrap(), "modified\n");
    assert!(wt.join("untracked.txt").exists());
    assert!(fx.git(&["stash", "list"]).is_empty());
}

#[tokio::test]
async fn stashing_first_saves_tracked_and_untracked_changes_then_removes() {
    let fx = Fx::load("divergent");
    let wt = linked(&fx, "wt", "stash-me");
    std::fs::write(wt.join("untracked.txt"), "keep me").unwrap();
    let tracked = std::fs::read_dir(&wt)
        .unwrap()
        .filter_map(Result::ok)
        .map(|e| e.path())
        .find(|p| {
            p.is_file()
                && p.file_name().unwrap() != ".git"
                && p.file_name().unwrap() != "untracked.txt"
        })
        .unwrap();
    let tracked_name = tracked.file_name().unwrap().to_string_lossy().into_owned();
    std::fs::write(&tracked, "edited\n").unwrap();
    let o = fx.open().await;

    let r = remove(&o, &wt, true).await.expect("remove with stash");
    assert!(r.stashed);
    assert!(!wt.exists());
    let stashes = fx.git(&["stash", "list"]);
    assert!(stashes.contains("Worktree wt removed"), "{stashes}");
    // the stash holds the edit AND the untracked file (its third parent)
    assert_eq!(
        fx.git(&["show", &format!("stash@{{0}}:{tracked_name}")]),
        "edited"
    );
    assert_eq!(fx.git(&["show", "stash@{0}^3:untracked.txt"]), "keep me");
    assert_eq!(list(&o).await.len(), 1);
}

#[tokio::test]
async fn the_main_the_current_and_the_locked_worktree_are_refused() {
    let fx = Fx::load("divergent");
    let wt = linked(&fx, "wt", "w");
    let locked = linked(&fx, "locked", "l");
    fx.git(&["worktree", "lock", "--reason", "usb stick", &p(&locked)]);
    let o = fx.open().await;
    let spawned = fx.spawn_count();

    let e = remove(&o, &fx.path, false).await.unwrap_err();
    assert_eq!(
        (code(&e), reason(&e).as_str()),
        ("INVALID_ARGUMENT", "main")
    );
    let e = remove(&o, &locked, false).await.unwrap_err();
    assert_eq!(reason(&e), "locked");
    assert_eq!(detail_str(&e, "lockReason").as_deref(), Some("usb stick"));
    let e = remove(&o, &fx.root.join("elsewhere"), false)
        .await
        .unwrap_err();
    assert_eq!(code(&e), "NOT_FOUND");
    assert_eq!(fx.spawn_count(), spawned);

    // from the linked one: it can not remove itself, but it can remove the others, not the main one
    let ol = fx.open_at(&wt).await;
    let e = remove(&ol, &wt, false).await.unwrap_err();
    assert_eq!(reason(&e), "current");
    let e = remove(&ol, &fx.path, false).await.unwrap_err();
    assert_eq!(reason(&e), "main");
    assert!(wt.exists() && locked.exists());
}

#[tokio::test]
async fn a_missing_folder_is_sent_to_prune_and_an_operation_in_progress_is_refused() {
    let fx = Fx::load("divergent");
    let gone = linked(&fx, "gone", "g");
    std::fs::remove_dir_all(&gone).unwrap();

    // two branches that conflict, merged in a linked worktree
    let a = linked(&fx, "a", "ca");
    let b = linked(&fx, "b", "cb");
    for (dir, content) in [(&a, "from a\n"), (&b, "from b\n")] {
        std::fs::write(dir.join("clash.txt"), content).unwrap();
        g(dir, &fx, &["add", "clash.txt"]);
        g(dir, &fx, &["commit", "-q", "-m", "clash"]);
    }
    assert!(
        !fx.git_raw_in(&a, &["merge", "cb"]).status.success(),
        "the merge conflicts"
    );

    let o = fx.open().await;
    let gone = PathBuf::from(
        list(&o)
            .await
            .iter()
            .find(|w| Path::new(&w.path).ends_with("gone"))
            .expect("the missing worktree is listed")
            .path
            .clone(),
    );
    let spawned = fx.spawn_count();
    let e = remove(&o, &gone, false).await.unwrap_err();
    assert_eq!(reason(&e), "missing");
    let e = remove(&o, &a, false).await.unwrap_err();
    assert_eq!(
        (code(&e), reason(&e).as_str()),
        ("INVALID_ARGUMENT", "operation")
    );
    assert_eq!(fx.spawn_count(), spawned);
    assert!(a.join("clash.txt").exists());
}

#[tokio::test]
async fn a_detached_head_that_no_ref_holds_is_refused_but_one_on_a_branch_tip_is_not() {
    let fx = Fx::load("divergent");
    let held = fx.root.join("held");
    let lost = fx.root.join("lost");
    fx.git(&["worktree", "add", "-q", "--detach", &p(&held), "feature"]);
    fx.git(&["worktree", "add", "-q", "--detach", &p(&lost), "main"]);
    std::fs::write(lost.join("only-here.txt"), "x\n").unwrap();
    g(&lost, &fx, &["add", "only-here.txt"]);
    g(&lost, &fx, &["commit", "-q", "-m", "only here"]);
    let lost_head = fx.git_raw_in(&lost, &["rev-parse", "HEAD"]);
    let lost_head = String::from_utf8_lossy(&lost_head.stdout)
        .trim()
        .to_string();
    let o = fx.open().await;

    let e = remove(&o, &lost, false).await.unwrap_err();
    assert_eq!(
        (code(&e), reason(&e).as_str()),
        ("INVALID_ARGUMENT", "unreachable-head")
    );
    assert_eq!(detail_str(&e, "oid").as_deref(), Some(lost_head.as_str()));
    assert!(lost.exists());

    remove(&o, &held, false).await.expect("held by `feature`");
    assert!(!held.exists());

    // once a branch holds it, it can go
    fx.git(&["branch", "saved", &lost_head]);
    remove(&o, &lost, false).await.expect("now held by `saved`");
    assert!(!lost.exists());
}

// ── prune

#[tokio::test]
async fn prune_forgets_only_the_entries_whose_folder_is_gone() {
    let fx = Fx::load("divergent");
    let gone = linked(&fx, "gone", "g1");
    let kept = linked(&fx, "kept", "k1");
    let usb = linked(&fx, "usb", "u1");
    fx.git(&["worktree", "lock", &p(&usb)]);
    std::fs::remove_dir_all(&gone).unwrap();
    std::fs::remove_dir_all(&usb).unwrap();
    let o = fx.open().await;
    assert_eq!(list(&o).await.iter().filter(|w| w.missing).count(), 2);

    let r = worktree_prune(&o.state, WorktreePruneArgs { repo_id: o.id })
        .await
        .unwrap();
    assert_eq!(
        r.pruned.iter().map(|w| w.name.as_str()).collect::<Vec<_>>(),
        ["gone"]
    );
    let after = list(&o).await;
    let names: Vec<_> = after.iter().map(|w| w.name.as_str()).collect();
    assert_eq!(names, ["repo", "kept", "usb"], "the locked one stays");
    assert!(kept.exists());
    assert_eq!(fx.rev("g1"), fx.rev("main"), "the branch is kept");
}

#[tokio::test]
async fn prune_with_nothing_to_forget_does_not_run_git() {
    let fx = Fx::load("divergent");
    linked(&fx, "fine", "f1");
    let o = fx.open().await;
    let spawned = fx.spawn_count();
    let r = worktree_prune(&o.state, WorktreePruneArgs { repo_id: o.id })
        .await
        .unwrap();
    assert!(r.pruned.is_empty());
    assert_eq!(fx.spawn_count(), spawned);
}

#[tokio::test]
async fn prune_refuses_to_drop_a_detached_head_that_no_ref_holds() {
    let fx = Fx::load("divergent");
    let lost = fx.root.join("lost");
    fx.git(&["worktree", "add", "-q", "--detach", &p(&lost), "main"]);
    std::fs::write(lost.join("x.txt"), "x\n").unwrap();
    g(&lost, &fx, &["add", "x.txt"]);
    g(&lost, &fx, &["commit", "-q", "-m", "only here"]);
    std::fs::remove_dir_all(&lost).unwrap();
    let o = fx.open().await;

    let e = worktree_prune(&o.state, WorktreePruneArgs { repo_id: o.id })
        .await
        .unwrap_err();
    assert_eq!(reason(&e), "unreachable-head");
    assert!(
        list(&o).await.iter().any(|w| w.missing),
        "the entry, and the commit it holds, are still there"
    );
}

// What `git worktree prune` deletes is decided by git, not by the folder: an entry whose folder is still there but lost
// its `.git` file goes too, and so does one whose `gitdir` file is unreadable (the list never shows that one).
#[tokio::test]
async fn prune_checks_an_entry_whose_folder_only_lost_its_git_file() {
    let fx = Fx::load("divergent");
    let (det, _) = lost_commit_worktree(&fx, "det");
    let gone = linked(&fx, "gone", "g1");
    std::fs::remove_file(det.join(".git")).unwrap();
    std::fs::remove_dir_all(&gone).unwrap();
    let o = fx.open().await;
    let missing: Vec<_> = list(&o)
        .await
        .into_iter()
        .filter(|w| w.missing)
        .map(|w| w.name)
        .collect();
    assert_eq!(
        missing,
        ["det", "gone"],
        "the list says what git would prune"
    );

    let e = worktree_prune(&o.state, WorktreePruneArgs { repo_id: o.id })
        .await
        .unwrap_err();
    assert_eq!(reason(&e), "unreachable-head");
    let entries = fx.git_dir().join("worktrees");
    assert!(entries.join("det").exists() && entries.join("gone").exists());
    assert!(
        det.join("only-here.txt").exists(),
        "the folder was never touched"
    );
}

#[tokio::test]
async fn prune_checks_the_entries_the_list_does_not_show() {
    let fx = Fx::load("divergent");
    let (lost, _) = lost_commit_worktree(&fx, "lost");
    let gone = linked(&fx, "gone", "g1");
    // git ignores (and prunes) an entry whose `gitdir` file is empty: it has no folder to show
    std::fs::write(fx.git_dir().join("worktrees/lost/gitdir"), "\n").unwrap();
    std::fs::remove_dir_all(&gone).unwrap();
    let o = fx.open().await;
    assert!(
        list(&o).await.iter().all(|w| w.name != "lost"),
        "not listed at all"
    );

    let e = worktree_prune(&o.state, WorktreePruneArgs { repo_id: o.id })
        .await
        .unwrap_err();
    assert_eq!(reason(&e), "unreachable-head");
    assert!(fx.git_dir().join("worktrees/lost").exists());
    assert!(lost.join("only-here.txt").exists());
}

#[tokio::test]
async fn a_folder_without_its_git_file_is_pruned_and_its_files_are_left_alone() {
    let fx = Fx::load("divergent");
    let wt = linked(&fx, "wt", "b1");
    std::fs::write(wt.join("mine.txt"), "mine").unwrap();
    std::fs::remove_file(wt.join(".git")).unwrap();
    let o = fx.open().await;
    let e = remove(&o, &wt, false).await.unwrap_err();
    assert_eq!(
        reason(&e),
        "missing",
        "sent to prune, as a folder that is gone"
    );

    let r = worktree_prune(&o.state, WorktreePruneArgs { repo_id: o.id })
        .await
        .unwrap();
    assert_eq!(r.pruned.len(), 1);
    assert_eq!(
        std::fs::read_to_string(wt.join("mine.txt")).unwrap(),
        "mine"
    );
    assert_eq!(fx.rev("b1"), fx.rev("main"), "its branch is kept");
}

// ── remove: what git refuses only after the stash was made, and what goes with the folder

#[tokio::test]
async fn a_worktree_with_submodules_is_refused_before_anything_is_stashed() {
    let fx = Fx::load("divergent");
    let initialised = linked(&fx, "initialised", "i1");
    let gitlink = linked(&fx, "gitlink", "l1");
    for dir in [&initialised, &gitlink] {
        std::fs::write(dir.join("untracked.txt"), "work").unwrap();
    }
    // initialised: git keeps the submodules' repositories in `modules/`
    std::fs::create_dir_all(fx.git_dir().join("worktrees/initialised/modules")).unwrap();
    // not initialised: the index holds a gitlink
    let oid = fx.rev("main");
    g(
        &gitlink,
        &fx,
        &[
            "update-index",
            "--add",
            "--cacheinfo",
            &format!("160000,{oid},sub"),
        ],
    );
    let o = fx.open().await;

    for dir in [&initialised, &gitlink] {
        let e = remove(&o, dir, true).await.unwrap_err();
        assert_eq!(reason(&e), "submodules", "{dir:?}");
        assert!(dir.join("untracked.txt").exists());
    }
    assert!(
        fx.git(&["stash", "list"]).trim().is_empty(),
        "nothing was stashed for a removal that could not happen"
    );
}

#[tokio::test]
async fn a_worktree_that_holds_another_one_is_refused() {
    let fx = Fx::load("divergent");
    let outer = linked(&fx, "outer", "o1");
    // an ignored folder inside it, where another worktree lives: the outer one looks clean
    std::fs::create_dir_all(fx.git_dir().join("info")).unwrap();
    std::fs::write(fx.git_dir().join("info/exclude"), "nested/\n").unwrap();
    let inner = outer.join("nested/inner");
    fx.git(&["worktree", "add", "-q", "-b", "in1", &p(&inner), "main"]);
    std::fs::write(inner.join("unsaved.txt"), "work").unwrap();
    let o = fx.open().await;
    assert_eq!(
        worktree_changes(
            &o.state,
            WorktreeChangesArgs {
                repo_id: o.id,
                paths: vec![p(&outer)]
            }
        )
        .await
        .unwrap()[0]
            .files,
        0,
        "the outer worktree itself is clean"
    );

    let e = remove(&o, &outer, true).await.unwrap_err();
    assert_eq!(reason(&e), "contains-worktree");
    assert!(Path::new(&detail_str(&e, "inner").unwrap()).ends_with("nested/inner"));
    assert!(inner.join("unsaved.txt").exists());
    // the inner one can go first, and then the outer one
    remove(&o, &inner, true)
        .await
        .expect("inner, with its work stashed");
    remove(&o, &outer, false).await.expect("outer");
}

#[tokio::test]
async fn a_bisect_in_progress_is_refused() {
    let fx = Fx::load("divergent");
    let wt = linked(&fx, "wt", "b1");
    let id = fx
        .git_dir()
        .join("worktrees")
        .read_dir()
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .next()
        .unwrap();
    std::fs::write(id.join("BISECT_LOG"), "git bisect start\n").unwrap();
    let o = fx.open().await;
    let e = remove(&o, &wt, false).await.unwrap_err();
    assert_eq!(reason(&e), "operation");
    assert_eq!(detail_str(&e, "op").as_deref(), Some("bisect"));
    assert!(wt.exists());
}

#[tokio::test]
async fn a_worktree_open_in_a_tab_that_is_writing_is_not_removed_under_it() {
    let fx = Fx::load("divergent");
    let wt = linked(&fx, "wt", "b1");
    std::fs::write(wt.join("unsaved.txt"), "work").unwrap();
    let o = fx.open().await;
    // the tab on that worktree, in the same application
    let tab = repo_open(&o.state, RepoOpenArgs { path: p(&wt) })
        .await
        .expect("open the tab");
    let handle = o.state.repo(tab.id).unwrap();
    let writing = handle
        .begin_write(WriteSpec::new("commit", "Commit"))
        .unwrap();

    let e = remove(&o, &wt, true).await.unwrap_err();
    assert_eq!(code(&e), "BUSY");
    assert!(wt.join("unsaved.txt").exists());
    assert!(
        fx.git(&["stash", "list"]).trim().is_empty(),
        "nothing stashed either"
    );

    writing.finish();
    remove(&o, &wt, true).await.expect("once that write ended");
    assert!(!wt.exists());
}

#[tokio::test]
async fn changes_counts_what_the_recovery_list_of_a_worktree_holds() {
    let fx = Fx::load("divergent");
    let wt = linked(&fx, "wt", "b1");
    let dir = fx.git_dir().join("worktrees/wt/gitmini");
    std::fs::create_dir_all(&dir).unwrap();
    let oid = fx.rev("main");
    let line = |id: &str, path: &str| {
        format!(
            "{{\"id\":\"{id}\",\"path\":\"{path}\",\"oid\":\"{oid}\",\"kind\":\"file\",\"size\":1,\"time\":1700000000,\"source\":\"discard\"}}\n"
        )
    };
    std::fs::write(
        dir.join("discarded.jsonl"),
        line("a1", "a.txt") + &line("b2", "b.txt"),
    )
    .unwrap();
    let o = fx.open().await;
    let got = worktree_changes(
        &o.state,
        WorktreeChangesArgs {
            repo_id: o.id,
            paths: vec![p(&wt)],
        },
    )
    .await
    .unwrap();
    assert_eq!(got[0].discarded, 2);
}

// ── changes

#[tokio::test]
async fn changes_counts_the_files_of_worktrees_that_have_no_tab() {
    let fx = Fx::load("divergent");
    let wt = linked(&fx, "wt", "busy");
    let clean = linked(&fx, "clean", "tidy");
    let gone = linked(&fx, "gone", "g");
    std::fs::remove_dir_all(&gone).unwrap();
    std::fs::write(wt.join("new-a.txt"), "a").unwrap();
    std::fs::write(wt.join("new-b.txt"), "b").unwrap();
    std::fs::write(wt.join("staged.txt"), "s").unwrap();
    g(&wt, &fx, &["add", "staged.txt"]);
    let o = fx.open().await;
    let index_before = std::fs::read(fx.git_dir().join("worktrees/wt/index")).ok();

    let paths = vec![
        p(&wt),
        p(&clean),
        p(&gone),                      // missing: left out
        p(&fx.path),                   // the current worktree: left out (its status is live)
        p(&fx.root.join("unrelated")), // not a worktree: left out
        p(&wt.join("..").join("wt")),  // spelled with `..`: found
    ];
    let got = worktree_changes(
        &o.state,
        WorktreeChangesArgs {
            repo_id: o.id,
            paths,
        },
    )
    .await
    .unwrap();
    let by_name = |n: &str| got.iter().find(|c| Path::new(&c.path).ends_with(n));
    let busy = by_name("wt").expect("busy");
    assert_eq!(
        (busy.files, busy.staged, busy.unstaged, busy.conflicts),
        (3, 1, 2, 0)
    );
    assert!(!busy.truncated);
    assert_eq!(busy.paths.len(), 3);
    let tidy = by_name("clean").expect("clean");
    assert_eq!(tidy.files, 0);
    assert!(by_name("gone").is_none() && by_name("repo").is_none());
    assert_eq!(
        got.len(),
        3,
        "wt twice (once spelled with ..), clean: {got:?}"
    );
    assert_eq!(
        std::fs::read(fx.git_dir().join("worktrees/wt/index")).ok(),
        index_before,
        "reading the status writes nothing"
    );
}

#[tokio::test]
async fn changes_of_a_worktree_with_a_broken_git_file_is_not_the_status_of_its_parent() {
    let fx = Fx::load("divergent");
    // nested in the main worktree, so a discovery that climbs would land in the main repository
    let nested = fx.path.join("nested");
    fx.git(&["worktree", "add", "-q", "-b", "nest", &p(&nested), "main"]);
    std::fs::write(fx.path.join("main-only.txt"), "m").unwrap();
    std::fs::write(nested.join(".git"), "gitdir: /nowhere\n").unwrap();
    let o = fx.open().await;

    let got = worktree_changes(
        &o.state,
        WorktreeChangesArgs {
            repo_id: o.id,
            paths: vec![p(&nested)],
        },
    )
    .await
    .unwrap();
    assert!(
        got.is_empty(),
        "left out rather than answered with the main status: {got:?}"
    );
}
