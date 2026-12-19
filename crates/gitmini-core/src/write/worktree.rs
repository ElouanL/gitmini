//! `worktree_add`, `worktree_remove`, `worktree_prune`.
//!
//! Every refusal that can be known is made before git runs, from the files of `<common_dir>` (see `read::worktrees`):
//! git's own wording changed between its versions, and the front needs a stable `reason` to explain a refusal.
//!
//! Removing a worktree is the one destructive move here, and `git worktree remove` has two ways to lose work that
//! this module closes:
//! - `--force` throws uncommitted work away, and the trash of discarded files (`trash.rs`) lives in the worktree's own
//!   `git_dir`, which the removal deletes. So `--force` is never passed: a worktree with changes is refused
//!   (`DIRTY_WORKTREE`), unless the caller asks for them to be stashed first (`stash_changes`). The stash lives in the
//!   common dir and survives the removal.
//! - Deleting `worktrees/<id>` deletes the only reference to a detached HEAD, and with it the commits no branch,
//!   tag or remote branch holds. A worktree in that state is refused (`unreachable-head`), and so is a prune that
//!   would drop such an entry.
//!
//! Ignored files (`node_modules`, `.env`) are not changes for git: they go with the folder.
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::json;
use specta::Type;

use super::branch::{
    check_name_free, head_branch, local_branches, parse_oid, resolve_commit, stash_oid,
    validate_branch_name,
};
use super::runner::{RunOpts, run};
use crate::error::{AppError, AppResult, ErrorCode};
use crate::events::ChangeKindEv;
use crate::read::refs::fresh_repo;
use crate::read::worktrees::{
    RawHead, RawWorktree, canon, changes_of, find_worktree, folder_name, normalize,
    prunable_entries, raw_worktrees, worktrees_blocking,
};
use crate::state::{AppState, RepoHandle, WriteSpec};
use crate::types::{Oid, RepoId, WorktreeInfo};

/// What the new worktree starts on.
#[derive(Debug, Clone, Deserialize, Type)]
#[serde(
    tag = "kind",
    rename_all = "kebab-case",
    rename_all_fields = "camelCase"
)]
pub enum WorktreeTarget {
    /// A local branch that no worktree has checked out.
    Branch { name: String },
    /// A new branch, from `start_point` (a ref or a commit; HEAD of the opened worktree when omitted).
    NewBranch {
        name: String,
        start_point: Option<String>,
    },
    /// No branch: a commit.
    Detached { oid: Oid },
}

#[derive(Debug, Clone, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeAddArgs {
    pub repo_id: RepoId,
    /// Absolute path of the new folder: it does not exist yet, or it is empty.
    pub path: String,
    pub target: WorktreeTarget,
}

#[derive(Debug, Clone, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeRemoveArgs {
    pub repo_id: RepoId,
    /// Root of the linked worktree, as `worktree_list` gives it.
    pub path: String,
    /// When it has changes (tracked or untracked), save them to a stash first instead of refusing.
    pub stash_changes: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeRemoveResult {
    /// Its changes were saved to the stash (`stash@{0}`) before the removal.
    pub stashed: bool,
}

#[derive(Debug, Clone, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct WorktreePruneArgs {
    pub repo_id: RepoId,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct WorktreePruneResult {
    /// The entries whose folder was gone and that git forgot.
    pub pruned: Vec<WorktreeInfo>,
}

// ── add

pub async fn worktree_add(state: &AppState, args: WorktreeAddArgs) -> AppResult<WorktreeInfo> {
    let repo = state.repo(args.repo_id)?;
    let g = repo.begin_write(
        WriteSpec::new("worktree-add", "Worktree creation").declares(&[ChangeKindEv::Refs]),
    )?;
    let res = worktree_add_locked(&repo, args).await;
    g.finish();
    res
}

/// `git worktree add` argv, once everything is checked.
struct AddPlan {
    path: PathBuf,
    argv: Vec<String>,
}

async fn worktree_add_locked(
    repo: &Arc<RepoHandle>,
    args: WorktreeAddArgs,
) -> AppResult<WorktreeInfo> {
    let plan = {
        let repo = repo.clone();
        let (path, target) = (args.path.clone(), args.target.clone());
        tokio::task::spawn_blocking(move || add_plan(&repo, &path, &target)).await??
    };
    let argv: Vec<&str> = plan.argv.iter().map(String::as_str).collect();
    run(
        repo,
        &argv,
        RunOpts {
            command: Some("worktree_add"),
            ..Default::default()
        },
    )
    .await?;
    let repo = repo.clone();
    let path = plan.path;
    tokio::task::spawn_blocking(move || {
        worktrees_blocking(&repo)?
            .into_iter()
            .find(|w| canon(Path::new(&w.path)) == canon(&path))
            .ok_or_else(|| {
                AppError::not_found(
                    "worktree",
                    "The worktree was created but could not be found afterwards.",
                )
            })
    })
    .await?
}

fn add_plan(h: &Arc<RepoHandle>, path: &str, target: &WorktreeTarget) -> AppResult<AddPlan> {
    let repo = fresh_repo(h)?;
    let dest = check_destination(h, &repo, path)?;
    let dest_arg = dest.to_string_lossy().into_owned();
    let argv = |head: &[&str], tail: &[&str]| -> Vec<String> {
        let mut v: Vec<String> = ["worktree", "add"].iter().map(|s| s.to_string()).collect();
        v.extend(head.iter().map(|s| s.to_string()));
        v.push("--".into());
        v.push(dest_arg.clone());
        v.extend(tail.iter().map(|s| s.to_string()));
        v
    };
    let argv = match target {
        WorktreeTarget::Branch { name } => {
            validate_branch_name("name", name)?;
            if !local_branches(&repo)?.iter().any(|(n, _)| n == name) {
                return Err(AppError::not_found(
                    "ref",
                    format!("The branch \"{name}\" no longer exists."),
                )
                .with_detail("name", name.clone()));
            }
            // The worktree this one is opened on holds branches too, and `checked_out_elsewhere` leaves it out.
            let held_by = if head_branch(&repo).as_deref() == Some(name.as_str()) {
                Some(h.workdir.clone())
            } else {
                crate::read::worktrees::checked_out_elsewhere(&repo, name)
            };
            if let Some(held_by) = held_by {
                return Err(AppError::invalid_argument_reason(
                    "name",
                    "checked-out-elsewhere",
                    format!(
                        "The branch \"{name}\" is checked out in {}.",
                        held_by.display()
                    ),
                )
                .with_detail("name", name.clone())
                .with_detail("path", held_by.to_string_lossy().into_owned()));
            }
            argv(&[], &[name])
        }
        WorktreeTarget::NewBranch { name, start_point } => {
            validate_branch_name("name", name)?;
            check_name_free(&repo, name, None)?;
            let start = start_point.as_deref().unwrap_or("HEAD");
            resolve_commit(&repo, "startPoint", start)?;
            // The original text, not the oid: git sets the upstream when the start point is a remote branch.
            argv(&["-b", name], &[start])
        }
        WorktreeTarget::Detached { oid } => {
            let id = parse_oid(oid)?;
            resolve_commit(&repo, "oid", &id.to_string())?;
            argv(&["--detach"], &[oid])
        }
    };
    Ok(AddPlan { path: dest, argv })
}

/// The folder the worktree will be created in, checked. Git would refuse most of these itself, but with its own
/// wording and sometimes only after creating leading folders.
fn check_destination(h: &RepoHandle, repo: &gix::Repository, path: &str) -> AppResult<PathBuf> {
    let given = Path::new(path);
    if path.trim().is_empty() || !given.is_absolute() {
        return Err(AppError::invalid_argument_reason(
            "path",
            "relative",
            "The worktree folder must be an absolute path.",
        ));
    }
    let dest = normalize(given);
    let refuse = |reason: &str, message: String| {
        AppError::already_exists("path", message)
            .with_detail("reason", reason)
            .with_detail("path", dest.to_string_lossy().into_owned())
    };
    if dest.exists() {
        let empty_dir = dest.is_dir()
            && std::fs::read_dir(&dest)
                .map(|mut d| d.next().is_none())
                .unwrap_or(false);
        if !empty_dir {
            return Err(refuse(
                "not-empty",
                format!(
                    "{} already exists and is not an empty folder.",
                    dest.display()
                ),
            ));
        }
    }
    // Inside the repository's own data (`.git`, `.git/worktrees/...`): git would let it happen and corrupt it.
    let resolved = resolve_through_existing(&dest);
    if resolved.starts_with(canon(&h.common_dir)) || resolved.starts_with(canon(&h.git_dir)) {
        return Err(AppError::invalid_argument_reason(
            "path",
            "inside-git-dir",
            "The worktree cannot be created inside the .git folder.",
        ));
    }
    if raw_worktrees(h, repo)
        .iter()
        .any(|wt| canon(&wt.path) == resolved)
    {
        return Err(refuse(
            "worktree",
            format!(
                "{} is already a worktree of this repository.",
                dest.display()
            ),
        ));
    }
    Ok(dest)
}

/// `path` with the symlinks of its existing part resolved; the part that does not exist yet is kept as written.
fn resolve_through_existing(path: &Path) -> PathBuf {
    let mut rest = Vec::new();
    let mut cur = path.to_path_buf();
    loop {
        if let Ok(c) = cur.canonicalize() {
            let mut out = c;
            out.extend(rest.iter().rev());
            return out;
        }
        match (cur.file_name().map(ToOwned::to_owned), cur.parent()) {
            (Some(name), Some(parent)) => {
                rest.push(name);
                cur = parent.to_path_buf();
            }
            _ => return path.to_path_buf(),
        }
    }
}

// ── remove

pub async fn worktree_remove(
    state: &AppState,
    args: WorktreeRemoveArgs,
) -> AppResult<WorktreeRemoveResult> {
    let repo = state.repo(args.repo_id)?;
    let mut spec =
        WriteSpec::new("worktree-remove", "Worktree removal").declares(&[ChangeKindEv::Refs]);
    if args.stash_changes {
        spec = spec.declares(&[ChangeKindEv::Stash]);
    }
    let g = repo.begin_write(spec)?;
    let res = worktree_remove_locked(&repo, state, args).await;
    g.finish();
    res
}

/// What the removal decided, from the files and the status of the worktree.
struct RemovePlan {
    wt: RawWorktree,
    /// Changed files (tracked, staged or untracked), and the first of their paths.
    dirty: u32,
    dirty_paths: Vec<String>,
    /// The commit its detached HEAD holds, to check against the refs.
    detached: Option<String>,
}

/// A tab open on the worktree has a write lock of its own (`begin_write` takes the one of the repository it is asked
/// on): take it as well, or that tab could commit or rebase while the folder is being emptied.
fn lock_open_tab(
    repo: &Arc<RepoHandle>,
    state: &AppState,
    path: &str,
) -> AppResult<Option<tokio::sync::OwnedMutexGuard<()>>> {
    match state.repo_for_workdir(Path::new(path)) {
        Some(tab) if !Arc::ptr_eq(&tab, repo) => Ok(Some(
            tab.write_lock.clone().try_lock_owned().map_err(|_| {
                AppError::busy(
                    "running",
                    format!("A write is running in {path}: wait for it to end."),
                )
                .with_detail("path", path.to_string())
            })?,
        )),
        _ => Ok(None),
    }
}

async fn worktree_remove_locked(
    repo: &Arc<RepoHandle>,
    state: &AppState,
    args: WorktreeRemoveArgs,
) -> AppResult<WorktreeRemoveResult> {
    let _tab_lock = lock_open_tab(repo, state, &args.path)?;
    let plan = {
        let repo = repo.clone();
        let (path, id) = (args.path.clone(), state.next_repo_id());
        tokio::task::spawn_blocking(move || remove_plan(&repo, &path, id)).await??
    };
    if let Some(oid) = &plan.detached {
        ensure_reachable(repo, &plan.wt.path, oid).await?;
    }
    let path = plan.wt.path.clone();
    let path_arg = path.to_string_lossy().into_owned();
    let mut stashed = false;
    if plan.dirty > 0 {
        if !args.stash_changes {
            return Err(dirty_error(&plan));
        }
        stashed = stash_changes(repo, &path).await?;
    }
    let removed = run(
        repo,
        &["worktree", "remove", "--", &path_arg],
        RunOpts {
            command: Some("worktree_remove"),
            ..Default::default()
        },
    )
    .await;
    match removed {
        Ok(_) => Ok(WorktreeRemoveResult { stashed }),
        // The changes are safe in the stash even though the folder is still there.
        Err(e) if stashed => Err(e.with_detail("stashed", true)),
        Err(e) => Err(e),
    }
}

/// Saves the changes of the worktree at `path` (untracked files included) to a stash. Returns whether the stash
/// received something.
async fn stash_changes(repo: &Arc<RepoHandle>, path: &Path) -> AppResult<bool> {
    let message = format!("Worktree {} removed", folder_name(path));
    let before = stash_oid(repo).await;
    run(
        repo,
        &["stash", "push", "--include-untracked", "-m", &message],
        RunOpts {
            cwd: Some(path.to_path_buf()),
            command: Some("worktree_remove"),
            ..Default::default()
        },
    )
    .await?;
    // `stash push` succeeds without saving anything when what differs is not stashable (a submodule's own state).
    Ok(stash_oid(repo).await != before)
}

/// A refusal to remove `wt`: `INVALID_ARGUMENT { field: "path", reason }`.
fn refusal(wt: &RawWorktree, reason: &str, message: String) -> AppError {
    AppError::invalid_argument_reason("path", reason, message)
        .with_detail("path", wt.path.to_string_lossy().into_owned())
}

fn remove_plan(h: &Arc<RepoHandle>, path: &str, id: RepoId) -> AppResult<RemovePlan> {
    let repo = fresh_repo(h)?;
    let raws = raw_worktrees(h, &repo);
    let wt = find_worktree(&raws, Path::new(path)).ok_or_else(|| {
        AppError::not_found(
            "worktree",
            format!("{path} is not a worktree of this repository."),
        )
        .with_detail("path", path.to_string())
    })?;
    check_removable(h, &wt)?;
    check_no_inner_worktree(&wt, &raws)?;
    check_no_operation(&wt)?;
    let changes = changes_of(h, id, &wt)?;
    // Without `--force` git refuses a worktree with submodules, and it says so only after the stash was made.
    if has_submodules(h, id, &wt) {
        return Err(refusal(
            &wt,
            "submodules",
            format!(
                "{} has submodules, which git cannot remove a worktree with: \
                 remove the folder yourself once its work is safe.",
                wt.path.display()
            ),
        ));
    }
    let detached = match &wt.head {
        RawHead::Detached(oid) => Some(oid.clone()),
        _ => None,
    };
    Ok(RemovePlan {
        wt,
        dirty: changes.files,
        dirty_paths: changes.paths,
        detached,
    })
}

/// The refusals that depend on what the worktree is: the main one, the one that is open, a locked one, a gone one.
fn check_removable(h: &RepoHandle, wt: &RawWorktree) -> AppResult<()> {
    if wt.is_main {
        return Err(refusal(
            wt,
            "main",
            "The main worktree cannot be removed.".to_string(),
        ));
    }
    if canon(&wt.git_dir) == canon(&h.git_dir) {
        return Err(refusal(
            wt,
            "current",
            "This is the worktree that is open: open another one to remove it.".to_string(),
        ));
    }
    if let Some(reason) = &wt.locked {
        let mut e = refusal(
            wt,
            "locked",
            format!("{} is locked: unlock it first.", wt.path.display()),
        );
        if !reason.is_empty() {
            e = e.with_detail("lockReason", reason.clone());
        }
        return Err(e);
    }
    if wt.gone {
        return Err(refusal(
            wt,
            "missing",
            format!(
                "{} is not a working tree any more (its folder or its .git file is gone): prune it instead.",
                wt.path.display()
            ),
        ));
    }
    Ok(())
}

/// Git deletes the folder recursively: a worktree nested inside it (under an ignored folder, say) goes with it,
/// changes included, while this one can look clean.
fn check_no_inner_worktree(wt: &RawWorktree, raws: &[RawWorktree]) -> AppResult<()> {
    let target = canon(&wt.path);
    let Some(inner) = raws.iter().find(|o| {
        o.git_dir != wt.git_dir && {
            let there = canon(&o.path);
            there != target && there.starts_with(&target)
        }
    }) else {
        return Ok(());
    };
    Err(refusal(
        wt,
        "contains-worktree",
        format!(
            "{} holds another worktree ({}): remove that one first.",
            wt.path.display(),
            inner.path.display()
        ),
    )
    .with_detail("inner", inner.path.to_string_lossy().into_owned()))
}

/// An operation in progress in the worktree (a bisect, or one the status knows) is lost with `worktrees/<id>`.
fn check_no_operation(wt: &RawWorktree) -> AppResult<()> {
    // A bisect is not among the operations the status knows, and its state goes with `worktrees/<id>`.
    if wt.git_dir.join("BISECT_LOG").exists() {
        return Err(refusal(
            wt,
            "operation",
            "A bisect is in progress there: reset it first.".to_string(),
        )
        .with_detail("op", "bisect"));
    }
    let Some(d) =
        crate::read::opstate::detect_kind(&crate::read::opstate::GitDirFiles::read(&wt.git_dir))
            .filter(|d| !d.stale)
    else {
        return Ok(());
    };
    Err(refusal(
        wt,
        "operation",
        format!(
            "A {:?} is in progress there: finish or abort it first.",
            d.kind
        ),
    )
    .with_detail("op", super::detail_value(&d.kind)))
}

/// Initialised submodules have a `modules` folder in the worktree's git folder, uninitialised ones a gitlink in its
/// index.
fn has_submodules(h: &Arc<RepoHandle>, id: RepoId, wt: &RawWorktree) -> bool {
    if wt.git_dir.join("modules").is_dir() {
        return true;
    }
    let Ok(handle) = crate::repo::open_handle(h.shared.clone(), id, &wt.path) else {
        return false;
    };
    let Ok(index) = handle.thread_repo().open_index() else {
        return false;
    };
    index
        .entries()
        .iter()
        .any(|e| e.mode == gix::index::entry::Mode::COMMIT)
}

fn dirty_error(plan: &RemovePlan) -> AppError {
    AppError::new(
        ErrorCode::DirtyWorktree,
        format!(
            "{} has {} changed file(s): stash or commit them first.",
            plan.wt.path.display(),
            plan.dirty
        ),
    )
    .with_details(json!({
        "path": plan.wt.path.to_string_lossy(),
        "files": plan.dirty,
        "paths": plan.dirty_paths,
    }))
}

/// A detached HEAD that no branch, tag or remote branch contains would be unreachable once its `worktrees/<id>` is
/// gone.
async fn ensure_reachable(repo: &Arc<RepoHandle>, at: &Path, oid: &str) -> AppResult<()> {
    let out = run(
        repo,
        &[
            "for-each-ref",
            "--contains",
            oid,
            "--count=1",
            "--format=%(refname)",
            "refs/heads",
            "refs/remotes",
            "refs/tags",
        ],
        RunOpts {
            allow_failure: true,
            command: Some("worktree_remove"),
            ..Default::default()
        },
    )
    .await?;
    if out.code == 0 && !out.stdout_str().trim().is_empty() {
        return Ok(());
    }
    Err(AppError::invalid_argument_reason(
        "path",
        "unreachable-head",
        format!(
            "{} stands on a detached commit ({}) that no branch or tag holds, and deleting its entry would lose it: \
             keep it first (git branch <name> {}).",
            at.display(),
            &oid[..oid.len().min(7)],
            &oid[..oid.len().min(7)]
        ),
    )
    .with_detail("path", at.to_string_lossy().into_owned())
    .with_detail("oid", oid.to_string()))
}

// ── prune

pub async fn worktree_prune(
    state: &AppState,
    args: WorktreePruneArgs,
) -> AppResult<WorktreePruneResult> {
    let repo = state.repo(args.repo_id)?;
    let g = repo.begin_write(
        WriteSpec::new("worktree-prune", "Worktree cleanup").declares(&[ChangeKindEv::Refs]),
    )?;
    let res = worktree_prune_locked(&repo).await;
    g.finish();
    res
}

/// Entries the list shows as gone (no folder, or no `.git` file in it) and that are not locked (a locked one is kept:
/// its disk may just be unplugged).
fn stale_entries(h: &RepoHandle) -> AppResult<Vec<WorktreeInfo>> {
    Ok(worktrees_blocking(h)?
        .into_iter()
        .filter(|w| w.missing && w.locked.is_none() && !w.is_main)
        .collect())
}

async fn worktree_prune_locked(repo: &Arc<RepoHandle>) -> AppResult<WorktreePruneResult> {
    let stale = {
        let repo = repo.clone();
        tokio::task::spawn_blocking(move || stale_entries(&repo)).await??
    };
    if stale.is_empty() {
        return Ok(WorktreePruneResult { pruned: Vec::new() });
    }
    // `git worktree prune` deletes more than the list shows (an entry whose `gitdir` file is unreadable is not listed
    // at all), and deleting an entry drops its own HEAD: check every one of them, so that no commit that only a
    // pruned entry holds is lost.
    let doomed = {
        let common = repo.common_dir.clone();
        tokio::task::spawn_blocking(move || prunable_entries(&common)).await?
    };
    for entry in &doomed {
        if let RawHead::Detached(oid) = &entry.head {
            let at = entry.path.as_deref().unwrap_or(&entry.git_dir);
            ensure_reachable(repo, at, oid).await?;
        }
    }
    run(
        repo,
        &["worktree", "prune"],
        RunOpts {
            command: Some("worktree_prune"),
            ..Default::default()
        },
    )
    .await?;
    let after = {
        let repo = repo.clone();
        tokio::task::spawn_blocking(move || worktrees_blocking(&repo)).await??
    };
    let pruned = stale
        .into_iter()
        .filter(|w| !after.iter().any(|a| a.path == w.path))
        .collect();
    Ok(WorktreePruneResult { pruned })
}
