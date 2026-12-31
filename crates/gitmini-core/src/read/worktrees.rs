//! `worktree_list`: the worktrees of the repository, main one first.
//!
//! Read from the files git itself keeps (`<common_dir>/HEAD`, `<common_dir>/worktrees/<id>/{HEAD,gitdir,locked}`), with
//! no subprocess: `git worktree list --porcelain -z` needs git 2.36 and `prunable` 2.31, while the floor is
//! [`crate::state::MIN_GIT`]. Only the refs and the config go through gix.
//!
//! The same enumeration answers "which worktree has this branch checked out?" (`write::branch`), so the list and
//! the refusals can not disagree about a bare repository (whose own `HEAD` checks nothing out) or about a
//! `gitdir` written relative (`extensions.relativeWorktrees`).
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use crate::error::AppResult;
use crate::read::opstate::{GitDirFiles, detect_kind};
use crate::read::status::RepoArgs;
use crate::state::{AppState, RepoHandle};
use crate::types::{HeadInfo, RepoId, WorktreeChanges, WorktreeInfo};

/// HEAD of one worktree, as its `HEAD` file says (a rebase in progress counts as its branch, like git does).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RawHead {
    /// `ref: refs/heads/<name>`: the short name.
    Branch(String),
    /// A commit id.
    Detached(String),
    /// A symbolic ref outside `refs/heads/`, or a file that can not be read.
    Other,
}

#[derive(Debug, Clone)]
pub(crate) struct RawWorktree {
    /// Root of the working tree.
    pub path: PathBuf,
    /// `<common_dir>` for the main worktree, `<common_dir>/worktrees/<id>` for the others.
    pub git_dir: PathBuf,
    pub is_main: bool,
    /// Lock reason (empty when `git worktree lock` was given none).
    pub locked: Option<String>,
    pub head: RawHead,
    /// Git would call this entry prunable: for a linked worktree its `.git` file is gone (so is the folder, or the
    /// folder was emptied or recreated), for the main one the folder is.
    pub gone: bool,
}

/// `true` when `p` is there, a dangling symlink included (what git's own `file_exists` says).
fn lexists(p: &Path) -> bool {
    std::fs::symlink_metadata(p).is_ok()
}

pub(crate) fn canon(p: &Path) -> PathBuf {
    p.canonicalize().unwrap_or_else(|_| p.to_path_buf())
}

/// `a/./b/../c` → `a/c`, without touching the disk (the folder may not exist any more).
pub(crate) fn normalize(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push("..");
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn is_hex_oid(s: &str) -> bool {
    matches!(s.len(), 40 | 64) && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn read_head(git_dir: &Path) -> RawHead {
    let Ok(text) = std::fs::read_to_string(git_dir.join("HEAD")) else {
        return RawHead::Other;
    };
    let text = text.trim();
    if let Some(target) = text.strip_prefix("ref:") {
        return match target.trim().strip_prefix("refs/heads/") {
            Some(name) if !name.is_empty() => RawHead::Branch(name.to_string()),
            _ => RawHead::Other,
        };
    }
    if is_hex_oid(text) {
        // Mid-rebase HEAD is detached, but git still counts the branch being rebased as checked out there.
        if let Some(name) = rebased_branch(git_dir) {
            return RawHead::Branch(name);
        }
        return RawHead::Detached(text.to_string());
    }
    RawHead::Other
}

fn rebased_branch(git_dir: &Path) -> Option<String> {
    ["rebase-merge", "rebase-apply"].iter().find_map(|dir| {
        let text = std::fs::read_to_string(git_dir.join(dir).join("head-name")).ok()?;
        let name = text.trim().strip_prefix("refs/heads/")?;
        (!name.is_empty()).then(|| name.to_string())
    })
}

/// Root of the main worktree; `None` for a bare repository (it has none), or when it can not be told.
pub(crate) fn main_workdir(common_dir: &Path, repo: &gix::Repository) -> Option<PathBuf> {
    let config = repo.config_snapshot();
    if config.boolean("core.bare") == Some(true) {
        return None;
    }
    if let Some(configured) = config.string("core.worktree") {
        let configured = configured.to_string();
        return Some(normalize(&common_dir.join(configured)));
    }
    if common_dir.file_name().is_some_and(|n| n == ".git") {
        return common_dir.parent().map(Path::to_path_buf);
    }
    None
}

/// The `.git` file of a linked worktree, from its `gitdir` file (relative to the file's folder when the repository
/// stores worktree paths relative); its parent is the worktree's folder. `None`: the file is missing, empty or
/// unreadable, and git ignores such an entry (and prunes it).
fn linked_dotgit(git_dir: &Path) -> Option<PathBuf> {
    let text = std::fs::read_to_string(git_dir.join("gitdir")).ok()?;
    let line = text.trim_end_matches(['\n', '\r']);
    if line.is_empty() {
        return None;
    }
    // `join` keeps an absolute `line` as is.
    Some(normalize(&git_dir.join(line)))
}

/// The main worktree (when there is one), then the linked ones sorted by folder name.
pub(crate) fn enumerate(common_dir: &Path, main: Option<PathBuf>) -> Vec<RawWorktree> {
    let mut out = Vec::new();
    if let Some(path) = main {
        out.push(RawWorktree {
            gone: !path.exists(),
            path,
            git_dir: common_dir.to_path_buf(),
            is_main: true,
            locked: None,
            head: read_head(common_dir),
        });
    }
    let Ok(entries) = std::fs::read_dir(common_dir.join("worktrees")) else {
        return out;
    };
    let mut linked: Vec<RawWorktree> = entries
        .flatten()
        .filter_map(|entry| {
            let git_dir = entry.path();
            if !git_dir.is_dir() {
                return None;
            }
            let dotgit = linked_dotgit(&git_dir)?;
            let path = dotgit.parent().map(Path::to_path_buf)?;
            let locked = std::fs::read_to_string(git_dir.join("locked"))
                .ok()
                .map(|reason| reason.trim().to_string());
            Some(RawWorktree {
                head: read_head(&git_dir),
                gone: !lexists(&dotgit),
                path,
                git_dir,
                is_main: false,
                locked,
            })
        })
        .collect();
    linked.sort_by_cached_key(|wt| (folder_name(&wt.path).to_lowercase(), wt.path.clone()));
    out.extend(linked);
    out
}

pub(crate) fn folder_name(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.to_string_lossy().into_owned(),
        |n| n.to_string_lossy().into_owned(),
    )
}

/// Folder of the other worktree that has `branch` checked out, if any (the one `repo` is open on is not "other").
pub(crate) fn checked_out_elsewhere(repo: &gix::Repository, branch: &str) -> Option<PathBuf> {
    let here = canon(repo.git_dir());
    let common = repo.common_dir().to_path_buf();
    let main = main_workdir(&common, repo);
    enumerate(&common, main)
        .into_iter()
        .find(|wt| canon(&wt.git_dir) != here && wt.head == RawHead::Branch(branch.to_string()))
        .map(|wt| wt.path)
}

fn ref_oid(repo: &gix::Repository, branch: &str) -> Option<String> {
    let reference = repo
        .try_find_reference(format!("refs/heads/{branch}").as_str())
        .ok()
        .flatten()?;
    reference.target().try_id().map(|id| id.to_string())
}

fn head_info(repo: &gix::Repository, head: &RawHead) -> HeadInfo {
    match head {
        RawHead::Branch(name) => {
            let oid = ref_oid(repo, name);
            HeadInfo {
                branch: Some(name.clone()),
                unborn: oid.is_none(),
                oid,
                detached: false,
            }
        }
        RawHead::Detached(oid) => HeadInfo {
            branch: None,
            oid: Some(oid.clone()),
            detached: true,
            unborn: false,
        },
        RawHead::Other => HeadInfo::default(),
    }
}

pub async fn worktree_list(state: &AppState, args: RepoArgs) -> AppResult<Vec<WorktreeInfo>> {
    let repo = state.repo(args.repo_id)?;
    worktrees(&repo).await
}

pub async fn worktrees(repo: &Arc<RepoHandle>) -> AppResult<Vec<WorktreeInfo>> {
    repo.ensure_present()?;
    let repo = repo.clone();
    tokio::task::spawn_blocking(move || worktrees_blocking(&repo)).await?
}

pub fn worktrees_blocking(h: &RepoHandle) -> AppResult<Vec<WorktreeInfo>> {
    let _span = tracing::info_span!("worktree_list").entered();
    let repo = h.thread_repo();
    let here = canon(&h.git_dir);
    // When this is the main worktree its own folder is the answer, whatever the layout (no `.git` name, no
    // `core.worktree`).
    let main = main_workdir(&h.common_dir, &repo)
        .or_else(|| (here == canon(&h.common_dir)).then(|| h.workdir.clone()));
    let raws = enumerate(&h.common_dir, main);
    let mut out = Vec::with_capacity(raws.len());
    for wt in raws {
        let missing = wt.gone;
        let op = if missing {
            None
        } else {
            detect_kind(&GitDirFiles::read(&wt.git_dir)).and_then(|d| (!d.stale).then_some(d.kind))
        };
        out.push(WorktreeInfo {
            name: folder_name(&wt.path),
            path: wt.path.to_string_lossy().into_owned(),
            is_main: wt.is_main,
            is_current: canon(&wt.git_dir) == here,
            head: head_info(&repo, &wt.head),
            locked: wt.locked,
            missing,
            op,
        });
    }
    Ok(out)
}

/// The worktrees of the repository `h` is open on, as raw entries (main first).
pub(crate) fn raw_worktrees(h: &RepoHandle, repo: &gix::Repository) -> Vec<RawWorktree> {
    let main = main_workdir(&h.common_dir, repo)
        .or_else(|| (canon(&h.git_dir) == canon(&h.common_dir)).then(|| h.workdir.clone()));
    enumerate(&h.common_dir, main)
}

/// The raw entry whose root is `path` (compared canonically, so a symlinked or `..`-spelled path finds it).
pub(crate) fn find_worktree(raws: &[RawWorktree], path: &Path) -> Option<RawWorktree> {
    let wanted = canon(&normalize(path));
    raws.iter().find(|wt| canon(&wt.path) == wanted).cloned()
}

/// An entry of `<common_dir>/worktrees` that `git worktree prune` would delete.
#[derive(Debug, Clone)]
pub(crate) struct PrunableEntry {
    pub git_dir: PathBuf,
    /// Folder it stood for; `None` when its `gitdir` file is missing, empty or unreadable.
    pub path: Option<PathBuf>,
    pub head: RawHead,
}

/// Every entry `git worktree prune` deletes, by git's own rule and not by what `worktree_list` shows: no `locked`
/// file, and either no usable `gitdir` file or no `.git` file where it points. That includes entries the list never
/// shows (unreadable `gitdir`) and folders that still exist but lost their `.git` file (emptied, or recreated).
pub(crate) fn prunable_entries(common_dir: &Path) -> Vec<PrunableEntry> {
    let Ok(entries) = std::fs::read_dir(common_dir.join("worktrees")) else {
        return Vec::new();
    };
    let mut out: Vec<PrunableEntry> = entries
        .flatten()
        .filter_map(|entry| {
            let git_dir = entry.path();
            if !git_dir.is_dir() || lexists(&git_dir.join("locked")) {
                return None;
            }
            let dotgit = linked_dotgit(&git_dir);
            if dotgit.as_deref().is_some_and(lexists) {
                return None;
            }
            Some(PrunableEntry {
                head: read_head(&git_dir),
                path: dotgit.and_then(|d| d.parent().map(Path::to_path_buf)),
                git_dir,
            })
        })
        .collect();
    out.sort_by(|a, b| a.git_dir.cmp(&b.git_dir));
    out
}

#[derive(Debug, Clone, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeChangesArgs {
    pub repo_id: RepoId,
    /// Roots of worktrees of this repository (as `worktree_list` gives them). Any other path is skipped.
    pub paths: Vec<String>,
}

/// Most worktrees answered in one call.
pub const CHANGES_MAX_PATHS: usize = 32;

/// `worktree_changes`: how many files each of the given worktrees has changed, with no tab open on them. The same
/// status the tab of that worktree would show (`status_get`), computed on a handle that is thrown away afterwards: no
/// watcher, nothing written (the index is read, never refreshed on disk). A worktree whose folder is gone, the one this
/// repository is open on (its status is already live) and a path that is not one of this repository's worktrees are
/// left out of the answer.
pub async fn worktree_changes(
    state: &AppState,
    args: WorktreeChangesArgs,
) -> AppResult<Vec<WorktreeChanges>> {
    let repo = state.repo(args.repo_id)?;
    repo.ensure_present()?;
    let ids: Vec<RepoId> = args
        .paths
        .iter()
        .take(CHANGES_MAX_PATHS)
        .map(|_| state.next_repo_id())
        .collect();
    let paths = args.paths;
    tokio::task::spawn_blocking(move || changes_blocking(&repo, &paths, &ids)).await?
}

fn changes_blocking(
    h: &Arc<RepoHandle>,
    paths: &[String],
    ids: &[RepoId],
) -> AppResult<Vec<WorktreeChanges>> {
    let _span = tracing::info_span!("worktree_changes").entered();
    let repo = h.thread_repo();
    let raws = raw_worktrees(h, &repo);
    let here = canon(&h.git_dir);
    let mut out = Vec::new();
    for (path, id) in paths.iter().zip(ids) {
        let Some(wt) = find_worktree(&raws, Path::new(path)) else {
            continue;
        };
        if canon(&wt.git_dir) == here || wt.gone {
            continue;
        }
        match changes_of(h, *id, &wt) {
            Ok(changes) => out.push(changes),
            // One unreadable worktree does not hide the others.
            Err(e) => {
                tracing::debug!(path = %wt.path.display(), error = %e.message, "worktree_changes skipped")
            }
        }
    }
    Ok(out)
}

/// Status of `wt`, counted the way the graph counts its WIP line. The folder must open as exactly this worktree: a
/// broken `.git` file would otherwise let the discovery climb to the repository that contains the folder.
pub(crate) fn changes_of(
    h: &Arc<RepoHandle>,
    id: RepoId,
    wt: &RawWorktree,
) -> AppResult<WorktreeChanges> {
    let handle = crate::repo::open_handle(h.shared.clone(), id, &wt.path)?;
    if canon(&handle.git_dir) != canon(&wt.git_dir) {
        return Err(crate::error::AppError::not_found(
            "worktree",
            format!(
                "{} does not open as a worktree of this repository.",
                wt.path.display()
            ),
        ));
    }
    let (files, truncated) = crate::read::status::compute_files(&handle)?;
    let mut changes = WorktreeChanges {
        path: wt.path.to_string_lossy().into_owned(),
        files: files.len() as u32,
        staged: 0,
        unstaged: 0,
        conflicts: 0,
        truncated,
        paths: Vec::new(),
        discarded: crate::trash::load(&wt.git_dir).len() as u32,
    };
    for f in &files {
        changes.staged += u32::from(f.staged.is_some());
        changes.unstaged += u32::from(f.unstaged.is_some());
        changes.conflicts += u32::from(f.conflict.is_some());
    }
    changes.paths = files.iter().take(20).map(|f| f.path.clone()).collect();
    Ok(changes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_resolves_dots_without_the_disk() {
        assert_eq!(
            normalize(Path::new("/a/b/../c/./d")),
            PathBuf::from("/a/c/d")
        );
        assert_eq!(normalize(Path::new("a/../../b")), PathBuf::from("../b"));
    }

    #[test]
    fn linked_dotgit_reads_absolute_and_relative_gitdir() {
        let tmp = tempfile::tempdir().unwrap();
        let entry = tmp.path().join("repo/.git/worktrees/wt");
        std::fs::create_dir_all(&entry).unwrap();
        // absolute on every platform (a drive letter on Windows), written the way git writes it: forward slashes
        let elsewhere = tmp.path().join("elsewhere").join("wt").join(".git");
        let written = elsewhere.to_string_lossy().replace('\\', "/");
        std::fs::write(entry.join("gitdir"), format!("{written}\n")).unwrap();
        assert_eq!(linked_dotgit(&entry), Some(elsewhere));
        // `extensions.relativeWorktrees`: relative to the folder holding the `gitdir` file.
        std::fs::write(entry.join("gitdir"), "../../../../wt/.git\n").unwrap();
        assert_eq!(linked_dotgit(&entry), Some(tmp.path().join("wt/.git")));
        std::fs::write(entry.join("gitdir"), "\n").unwrap();
        assert_eq!(linked_dotgit(&entry), None);
    }

    #[test]
    fn prunable_entries_follow_git_not_the_list() {
        let tmp = tempfile::tempdir().unwrap();
        let common = tmp.path().join("repo/.git");
        let wts = common.join("worktrees");
        let oid = "0123456789abcdef0123456789abcdef01234567";
        let entry = |id: &str, gitdir: Option<&str>| {
            let dir = wts.join(id);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("HEAD"), format!("{oid}\n")).unwrap();
            if let Some(text) = gitdir {
                std::fs::write(dir.join("gitdir"), text).unwrap();
            }
            dir
        };
        // alive: its `.git` file is there
        let alive = tmp.path().join("alive");
        std::fs::create_dir_all(&alive).unwrap();
        std::fs::write(alive.join(".git"), "gitdir: x\n").unwrap();
        entry("alive", Some(&format!("{}/.git\n", alive.display())));
        // folder there, `.git` file not: git prunes it
        let emptied = tmp.path().join("emptied");
        std::fs::create_dir_all(&emptied).unwrap();
        entry("emptied", Some(&format!("{}/.git\n", emptied.display())));
        // folder gone
        entry(
            "gone",
            Some(&format!("{}/nowhere/.git\n", tmp.path().display())),
        );
        // `gitdir` empty, or missing
        entry("blank", Some("\n"));
        entry("nogitdir", None);
        // locked: kept whatever it says
        let locked = entry(
            "locked",
            Some(&format!("{}/nowhere/.git\n", tmp.path().display())),
        );
        std::fs::write(locked.join("locked"), "").unwrap();
        // a stray file is not an entry
        std::fs::write(wts.join("stray"), "x").unwrap();

        let got = prunable_entries(&common);
        let ids: Vec<String> = got.iter().map(|e| folder_name(&e.git_dir)).collect();
        assert_eq!(ids, ["blank", "emptied", "gone", "nogitdir"]);
        assert_eq!(got[1].path.as_deref(), Some(emptied.as_path()));
        assert_eq!(got[0].path, None);
        assert_eq!(got[0].head, RawHead::Detached(oid.into()));
    }

    #[test]
    fn a_folder_that_lost_its_dot_git_file_is_gone() {
        let tmp = tempfile::tempdir().unwrap();
        let common = tmp.path().join("repo/.git");
        let dir = common.join("worktrees/wt");
        std::fs::create_dir_all(&dir).unwrap();
        let folder = tmp.path().join("wt");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(dir.join("gitdir"), format!("{}/.git\n", folder.display())).unwrap();
        std::fs::write(dir.join("HEAD"), "ref: refs/heads/x\n").unwrap();
        let wt = || enumerate(&common, None).remove(0);
        assert!(wt().gone, "no .git file in an existing folder");
        std::fs::write(folder.join(".git"), "gitdir: y\n").unwrap();
        assert!(!wt().gone);
    }

    #[test]
    fn read_head_tells_branch_detached_and_rebasing() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let oid = "0123456789abcdef0123456789abcdef01234567";
        std::fs::write(dir.join("HEAD"), "ref: refs/heads/feature/x\n").unwrap();
        assert_eq!(read_head(dir), RawHead::Branch("feature/x".into()));
        std::fs::write(dir.join("HEAD"), format!("{oid}\n")).unwrap();
        assert_eq!(read_head(dir), RawHead::Detached(oid.into()));
        std::fs::create_dir(dir.join("rebase-merge")).unwrap();
        std::fs::write(dir.join("rebase-merge/head-name"), "refs/heads/topic\n").unwrap();
        assert_eq!(read_head(dir), RawHead::Branch("topic".into()));
        std::fs::write(dir.join("HEAD"), "ref: refs/remotes/o/x\n").unwrap();
        assert_eq!(read_head(dir), RawHead::Other);
    }
}
