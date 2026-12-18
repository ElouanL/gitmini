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
use crate::types::{HeadInfo, WorktreeInfo};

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
}

fn canon(p: &Path) -> PathBuf {
    p.canonicalize().unwrap_or_else(|_| p.to_path_buf())
}

/// `a/./b/../c` → `a/c`, without touching the disk (the folder may not exist any more).
fn normalize(p: &Path) -> PathBuf {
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

/// Folder of a linked worktree, from its `gitdir` file (`<worktree>/.git`, relative to the file's folder when the
/// repository stores worktree paths relative). `None`: git ignores a worktree whose `gitdir` it can not read.
fn linked_path(git_dir: &Path) -> Option<PathBuf> {
    let text = std::fs::read_to_string(git_dir.join("gitdir")).ok()?;
    let line = text.trim_end_matches(['\n', '\r']);
    if line.is_empty() {
        return None;
    }
    // `join` keeps an absolute `line` as is.
    normalize(&git_dir.join(line))
        .parent()
        .map(Path::to_path_buf)
}

/// The main worktree (when there is one), then the linked ones sorted by folder name.
pub(crate) fn enumerate(common_dir: &Path, main: Option<PathBuf>) -> Vec<RawWorktree> {
    let mut out = Vec::new();
    if let Some(path) = main {
        out.push(RawWorktree {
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
            let path = linked_path(&git_dir)?;
            let locked = std::fs::read_to_string(git_dir.join("locked"))
                .ok()
                .map(|reason| reason.trim().to_string());
            Some(RawWorktree {
                head: read_head(&git_dir),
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

fn folder_name(path: &Path) -> String {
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
    // When this is the main worktree its own folder is the answer, whatever the layout (no `.git` name, no `core.worktree`).
    let main = main_workdir(&h.common_dir, &repo)
        .or_else(|| (here == canon(&h.common_dir)).then(|| h.workdir.clone()));
    let raws = enumerate(&h.common_dir, main);
    let mut out = Vec::with_capacity(raws.len());
    for wt in raws {
        let missing = !wt.path.exists();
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
    fn linked_path_reads_absolute_and_relative_gitdir() {
        let tmp = tempfile::tempdir().unwrap();
        let entry = tmp.path().join("repo/.git/worktrees/wt");
        std::fs::create_dir_all(&entry).unwrap();
        std::fs::write(entry.join("gitdir"), "/elsewhere/wt/.git\n").unwrap();
        assert_eq!(linked_path(&entry), Some(PathBuf::from("/elsewhere/wt")));
        // `extensions.relativeWorktrees`: relative to the folder holding the `gitdir` file.
        std::fs::write(entry.join("gitdir"), "../../../../wt/.git\n").unwrap();
        assert_eq!(linked_path(&entry), Some(tmp.path().join("wt")));
        std::fs::write(entry.join("gitdir"), "\n").unwrap();
        assert_eq!(linked_path(&entry), None);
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
