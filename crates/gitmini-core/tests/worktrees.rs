//! `worktree_list` (read side, no subprocess) and the "checked out in another worktree" refusal (`branch_delete`) that shares its
//! enumeration: main + linked worktrees, detached / locked / missing / mid-operation ones, a bare repository whose
//! own `HEAD` checks nothing out, and `gitdir` files stored relative (`--relative-paths`).
mod common;
mod index_support;

use std::path::Path;

use gitmini_core::read::status::RepoArgs;
use gitmini_core::read::worktrees::worktree_list;
use gitmini_core::types::{OpKind, WorktreeInfo};
use gitmini_core::write::branch::{BranchDeleteArgs, branch_delete};
use index_support::{Fx, Opened, code, detail_str};

async fn list(o: &Opened) -> Vec<WorktreeInfo> {
    worktree_list(&o.state, RepoArgs { repo_id: o.id })
        .await
        .expect("worktree_list")
}

fn delete(o: &Opened, branch: &str) -> BranchDeleteArgs {
    BranchDeleteArgs {
        repo_id: o.id,
        name: branch.into(),
        force: true,
    }
}

fn names(list: &[WorktreeInfo]) -> Vec<&str> {
    list.iter().map(|w| w.name.as_str()).collect()
}

fn add(fx: &Fx, dir: &str, branch: &str) -> std::path::PathBuf {
    let wt = fx.root.join(dir);
    fx.git(&["worktree", "add", "-q", &wt.to_string_lossy(), branch]);
    wt
}

#[tokio::test]
async fn a_repository_without_linked_worktree_lists_only_its_main_one() {
    let fx = Fx::load("divergent");
    let o = fx.open().await;
    let spawned = fx.spawn_count();
    let wts = list(&o).await;
    assert_eq!(wts.len(), 1);
    let main = &wts[0];
    assert!(main.is_main && main.is_current);
    assert_eq!(main.name, "repo");
    assert_eq!(main.head.branch.as_deref(), Some("main"));
    assert_eq!(main.head.oid.as_deref(), Some(fx.rev("main").as_str()));
    assert!(!main.head.detached && !main.head.unborn);
    assert!(main.locked.is_none() && !main.missing && main.op.is_none());
    assert_eq!(fx.spawn_count(), spawned, "read from files, no git process");
}

#[tokio::test]
async fn lists_the_main_worktree_first_then_the_linked_ones_from_either_side() {
    let fx = Fx::load("divergent");
    let zed = add(&fx, "zed", "feature");
    let alpha = fx.root.join("Alpha");
    fx.git(&[
        "worktree",
        "add",
        "-q",
        "-b",
        "topic",
        &alpha.to_string_lossy(),
        "main",
    ]);

    let o = fx.open().await;
    let wts = list(&o).await;
    assert_eq!(names(&wts), ["repo", "Alpha", "zed"], "main, then by name");
    assert_eq!(
        wts.iter().map(|w| w.is_current).collect::<Vec<_>>(),
        [true, false, false]
    );
    assert_eq!(wts[1].head.branch.as_deref(), Some("topic"));
    assert_eq!(wts[2].head.branch.as_deref(), Some("feature"));
    assert_eq!(wts[2].head.oid.as_deref(), Some(fx.rev("feature").as_str()));
    assert!(Path::new(&wts[2].path).ends_with("zed"), "{}", wts[2].path);

    // Opened on a linked one, the same list comes back with the current flag moved.
    let w = fx.open_at(&zed).await;
    let wts = list(&w).await;
    assert_eq!(names(&wts), ["repo", "Alpha", "zed"]);
    assert_eq!(
        wts.iter().map(|w| w.is_current).collect::<Vec<_>>(),
        [false, false, true]
    );
    assert!(wts[0].is_main);
}

#[tokio::test]
async fn tells_detached_locked_missing_and_mid_merge_worktrees() {
    let fx = Fx::load("divergent");
    let det = fx.root.join("det");
    fx.git(&[
        "worktree",
        "add",
        "-q",
        "--detach",
        &det.to_string_lossy(),
        "feature",
    ]);
    let locked = add(&fx, "locked", "feature-ff");
    fx.git(&[
        "worktree",
        "lock",
        "--reason",
        "on a usb stick",
        &locked.to_string_lossy(),
    ]);
    let gone = fx.root.join("gone");
    fx.git(&[
        "worktree",
        "add",
        "-q",
        "-b",
        "gone",
        &gone.to_string_lossy(),
        "main",
    ]);
    std::fs::remove_dir_all(&gone).unwrap();
    let merging = fx.root.join("merging");
    fx.git(&[
        "worktree",
        "add",
        "-q",
        "-b",
        "merging",
        &merging.to_string_lossy(),
        "main",
    ]);
    assert!(
        fx.git_raw_in(&merging, &["merge", "--no-commit", "--no-ff", "feature"])
            .status
            .success()
    );

    let wts = list(&fx.open().await).await;
    let by = |n: &str| {
        wts.iter()
            .find(|w| w.name == n)
            .unwrap_or_else(|| panic!("{n}"))
    };

    let d = by("det");
    assert!(d.head.detached && d.head.branch.is_none());
    assert_eq!(d.head.oid.as_deref(), Some(fx.rev("feature").as_str()));

    assert_eq!(by("locked").locked.as_deref(), Some("on a usb stick"));
    assert!(by("det").locked.is_none());

    let g = by("gone");
    assert!(g.missing, "the folder was deleted");
    assert_eq!(g.head.branch.as_deref(), Some("gone"));
    assert!(g.op.is_none());

    assert_eq!(by("merging").op, Some(OpKind::Merge));
    assert!(by("repo").op.is_none());
}

#[tokio::test]
async fn a_lock_without_reason_is_an_empty_string() {
    let fx = Fx::load("divergent");
    let wt = add(&fx, "wt", "feature");
    fx.git(&["worktree", "lock", &wt.to_string_lossy()]);
    let wts = list(&fx.open().await).await;
    assert_eq!(wts[1].locked.as_deref(), Some(""));
}

// A bare repository holds no checkout: its own `HEAD` (pointing at `main`) does not make `main` "checked out".
#[tokio::test]
async fn a_bare_repository_checks_nothing_out_and_has_no_main_worktree() {
    let fx = Fx::load("divergent");
    let bare = fx.root.join("bare.git");
    fx.git(&[
        "clone",
        "-q",
        "--bare",
        &fx.path.to_string_lossy(),
        &bare.to_string_lossy(),
    ]);
    let feature = fx.root.join("w-feature");
    let x = fx.root.join("w-x");
    let run = |args: &[&str]| {
        let r = fx.git_raw_in(&bare, args);
        assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
    };
    run(&[
        "worktree",
        "add",
        "-q",
        feature.to_str().unwrap(),
        "feature",
    ]);
    run(&[
        "worktree",
        "add",
        "-q",
        "-b",
        "x",
        x.to_str().unwrap(),
        "feature-ff",
    ]);
    assert_eq!(
        fx.git_raw_in(&bare, &["symbolic-ref", "HEAD"]).stdout,
        b"refs/heads/main\n",
        "the bare HEAD names main, which no worktree has checked out"
    );

    let w = fx.open_at(&x).await;
    assert_eq!(
        names(&list(&w).await),
        ["w-feature", "w-x"],
        "no main entry"
    );

    // `feature` really is taken, by the other linked worktree.
    let e = branch_delete(&w.state, delete(&w, "feature"))
        .await
        .unwrap_err();
    assert_eq!(code(&e), "INVALID_ARGUMENT");
    assert_eq!(
        detail_str(&e, "reason").as_deref(),
        Some("checked-out-elsewhere")
    );
    assert!(Path::new(&detail_str(&e, "path").unwrap()).ends_with("w-feature"));
    // `main` is free: the bare HEAD that names it must not turn this into a refusal (nor name the bare folder's parent).
    branch_delete(&w.state, delete(&w, "main"))
        .await
        .expect("main is not checked out anywhere");
}

// `git worktree add --relative-paths` (git ≥ 2.48) writes `gitdir` relative to its own folder.
#[tokio::test]
async fn a_relative_gitdir_resolves_to_an_absolute_folder_in_the_refusal_and_the_list() {
    let fx = Fx::load("divergent");
    let wt = fx.root.join("wt");
    let r = fx.git_raw(&[
        "worktree",
        "add",
        "-q",
        "--relative-paths",
        &wt.to_string_lossy(),
        "feature",
    ]);
    if !r.status.success() {
        eprintln!("skipped: this git has no `worktree add --relative-paths`");
        return;
    }
    let gitdir = std::fs::read_to_string(fx.git_dir().join("worktrees/wt/gitdir")).unwrap();
    assert!(!Path::new(gitdir.trim()).is_absolute(), "setup: {gitdir}");

    let o = fx.open().await;
    let wts = list(&o).await;
    assert_eq!(names(&wts), ["repo", "wt"]);
    assert!(Path::new(&wts[1].path).is_absolute(), "{}", wts[1].path);
    assert!(!wts[1].missing, "{}", wts[1].path);

    let e = branch_delete(&o.state, delete(&o, "feature"))
        .await
        .unwrap_err();
    let path = detail_str(&e, "path").unwrap();
    assert!(
        Path::new(&path).is_absolute() && Path::new(&path).ends_with("wt"),
        "{path}"
    );
}

// Opened on a linked worktree, `repo.common_dir()` comes back as `<git_dir>/../..`: the main worktree must still be found.
#[tokio::test]
async fn deleting_the_branch_the_main_worktree_holds_is_refused_from_a_linked_one() {
    let fx = Fx::load("divergent");
    let wt = add(&fx, "wt", "feature");
    let w = fx.open_at(&wt).await;
    let spawned = fx.spawn_count();
    let e = branch_delete(&w.state, delete(&w, "main"))
        .await
        .unwrap_err();
    assert_eq!(code(&e), "INVALID_ARGUMENT");
    assert_eq!(
        detail_str(&e, "reason").as_deref(),
        Some("checked-out-elsewhere")
    );
    let path = detail_str(&e, "path").unwrap();
    assert!(Path::new(&path).ends_with("repo"), "{path}");
    assert_eq!(
        fx.spawn_count(),
        spawned,
        "refused before git, not by its stderr"
    );
}
