//! Index : `stage_paths`, `stage_all`, `unstage_paths`, `discard_paths`, `stage_hunk`, `unstage_hunk`, `discard_hunk`
//! (a hunk, or only some of its lines). Ownership of
//!
//! All commands take the writing lock, check their preconditions with gix (submodule,
//! path no UTF-8, conflict), launch the CLI git by `write::runner`, then return the new
//! `StatusSnapshot`. The paths pass through stdin (`--pathspec-from-file=- --pathspec-file-nul`).
//!
//! What a discard (or a conflict resolution) throws away is saved first by `backup_files` and listed in the trash
//! (`crate::trash`), from where `discard_restore` puts it back.
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Arc;

use gix::bstr::{BStr, BString, ByteSlice};
use serde::Deserialize;
use serde_json::json;
use specta::Type;

use super::patch::{self, Direction};
use super::runner::{RunOpts, run};
use super::{AllMarker, PathsOrAll};
use crate::error::{AppError, AppResult, ErrorCode, gix_err};
use crate::events::ChangeKindEv;
use crate::state::{AppState, RepoHandle, WriteSpec};
use crate::trash::{DiscardKind, DiscardSource, DiscardedFile};
use crate::types::{ChangeKind, DiffSource, FileDiff, StatusSnapshot};

#[derive(Debug, Clone, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct PathsArgs {
    pub repo_id: crate::types::RepoId,
    pub paths: PathsOrAll,
}

/// What `stage_all` stages: `all` is `git add -A` (untracked files included), `tracked` is `git add -u` (changes to
/// tracked files only, deletions included). Neither touches a conflict, a submodule or a non-UTF-8 path.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum StageScope {
    All,
    Tracked,
}

#[derive(Debug, Clone, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct StageAllArgs {
    pub repo_id: crate::types::RepoId,
    pub scope: StageScope,
}

/// Side of a conflict that `resolve_paths` keeps, with git's own meaning: `ours` is stage 2 (HEAD when the operation
/// started; during a rebase, the branch being rebased onto), `theirs` is stage 3 (the incoming side).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum ConflictSide {
    Ours,
    Theirs,
}

impl ConflictSide {
    fn flag(self) -> &'static str {
        match self {
            ConflictSide::Ours => "--ours",
            ConflictSide::Theirs => "--theirs",
        }
    }

    /// Index stage holding this side.
    fn stage(self) -> u8 {
        match self {
            ConflictSide::Ours => 2,
            ConflictSide::Theirs => 3,
        }
    }
}

#[derive(Debug, Clone, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ResolveArgs {
    pub repo_id: crate::types::RepoId,
    pub paths: Vec<String>,
    pub side: ConflictSide,
}

/// `resolve_chunk`: one conflict block of `path`, numbered from 0 in the order of its `<<<<<<<` markers in the worktree
/// file.
#[derive(Debug, Clone, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ResolveChunkArgs {
    pub repo_id: crate::types::RepoId,
    pub path: String,
    pub side: ConflictSide,
    pub chunk: u32,
}

#[derive(Debug, Clone, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct HunkArgs {
    pub repo_id: crate::types::RepoId,
    pub path: String,
    pub diff_hash: String,
    pub hunk_index: u32,
    /// Changed lines of the hunk to act on, as indexes into its `lines`; the other lines are left alone. Absent: the
    /// whole hunk.
    #[serde(default)]
    pub lines: Option<Vec<u32>>,
    /// Context lines of the diff `diff_hash` and `hunk_index` refer to (absent: 3), as given to `diff_file`.
    #[serde(default)]
    pub context_lines: Option<u32>,
}

/// Maximum size of a lot of paths passed in argv to `git clean` (§3.2): number of paths and bytes, to stay
/// far below `ARG_MAX` (256 Kio under macOS) regardless of the number of files to delete.
const CLEAN_BATCH_PATHS: usize = 1000;
const CLEAN_BATCH_BYTES: usize = 100 * 1024;

// ── Commandes

pub async fn stage_paths(state: &AppState, args: PathsArgs) -> AppResult<StatusSnapshot> {
    let repo = state.repo(args.repo_id)?;
    let g = repo.begin_write(WriteSpec::new("stage", "Stage").declares(&[ChangeKindEv::Index]))?;
    let res = stage_paths_locked(&repo, args.paths).await;
    g.finish();
    res
}

/// "Stage all" or "stage tracked", without the 10,000-entry status ceiling. `stage_paths "all"` is scope `all`.
pub async fn stage_all(state: &AppState, args: StageAllArgs) -> AppResult<StatusSnapshot> {
    let repo = state.repo(args.repo_id)?;
    let label = match args.scope {
        StageScope::All => "Stage",
        StageScope::Tracked => "Stage tracked changes",
    };
    let g = repo.begin_write(WriteSpec::new("stage", label).declares(&[ChangeKindEv::Index]))?;
    let res = stage_all_locked(&repo, args.scope).await;
    g.finish();
    res
}

pub async fn unstage_paths(state: &AppState, args: PathsArgs) -> AppResult<StatusSnapshot> {
    let repo = state.repo(args.repo_id)?;
    let g =
        repo.begin_write(WriteSpec::new("unstage", "Unstage").declares(&[ChangeKindEv::Index]))?;
    let res = unstage_paths_locked(&repo, args.paths).await;
    g.finish();
    res
}

pub async fn discard_paths(state: &AppState, args: PathsArgs) -> AppResult<StatusSnapshot> {
    let repo = state.repo(args.repo_id)?;
    let g = repo.begin_write(
        WriteSpec::new("discard", "Cancellation of changes")
            .declares(&[ChangeKindEv::Index, ChangeKindEv::Worktree]),
    )?;
    let res = discard_paths_locked(&repo, args.paths).await;
    g.finish();
    res
}

pub async fn resolve_paths(state: &AppState, args: ResolveArgs) -> AppResult<StatusSnapshot> {
    let repo = state.repo(args.repo_id)?;
    let g = repo.begin_write(
        WriteSpec::new("resolve", "Conflict resolution")
            .declares(&[ChangeKindEv::Index, ChangeKindEv::Worktree]),
    )?;
    let res = resolve_paths_locked(&repo, args.paths, args.side).await;
    g.finish();
    res
}

pub async fn resolve_chunk(state: &AppState, args: ResolveChunkArgs) -> AppResult<StatusSnapshot> {
    let repo = state.repo(args.repo_id)?;
    let g = repo.begin_write(
        WriteSpec::new("resolve", "Conflict resolution")
            .declares(&[ChangeKindEv::Index, ChangeKindEv::Worktree]),
    )?;
    let res = resolve_chunk_locked(&repo, args.path, args.side, args.chunk).await;
    g.finish();
    res
}

pub async fn stage_hunk(state: &AppState, args: HunkArgs) -> AppResult<StatusSnapshot> {
    let repo = state.repo(args.repo_id)?;
    let g = repo
        .begin_write(WriteSpec::new("stage-hunk", "Stage hunk").declares(&[ChangeKindEv::Index]))?;
    let res = hunk_locked(&repo, args, HunkOp::Stage).await;
    g.finish();
    res
}

pub async fn unstage_hunk(state: &AppState, args: HunkArgs) -> AppResult<StatusSnapshot> {
    let repo = state.repo(args.repo_id)?;
    let g = repo.begin_write(
        WriteSpec::new("unstage-hunk", "Unstaging of a hunk").declares(&[ChangeKindEv::Index]),
    )?;
    let res = hunk_locked(&repo, args, HunkOp::Unstage).await;
    g.finish();
    res
}

pub async fn discard_hunk(state: &AppState, args: HunkArgs) -> AppResult<StatusSnapshot> {
    let repo = state.repo(args.repo_id)?;
    let g = repo.begin_write(
        WriteSpec::new("discard-hunk", "Discard hunk")
            .declares(&[ChangeKindEv::Index, ChangeKindEv::Worktree]),
    )?;
    let res = hunk_locked(&repo, args, HunkOp::Discard).await;
    g.finish();
    res
}

// - - Reading index (gix)
/// Photo of the index used by the guards: submodules, conflicts, paths not UTF-8.
pub(crate) struct IndexView {
    file: Option<gix::index::File>,
    /// Gitlink paths (mode 160000).
    gitlinks: Vec<BString>,
    /// Paths with an entrance to courses 1 to 3, with the stages present as a bit mask (bit `n` = stage `n`).
    conflicted: BTreeMap<BString, u8>,
    /// Tracked paths that are not of the valid UTF-8 (raw bytes).
    non_utf8: Vec<BString>,
}

impl IndexView {
    /// Reads the index from the disk (not the shared snapshot of gix, which compares modification dates).
    pub(crate) fn load(repo: &gix::Repository) -> AppResult<Self> {
        let file = open_index_file(repo)?;
        let mut view = IndexView {
            file: None,
            gitlinks: Vec::new(),
            conflicted: BTreeMap::new(),
            non_utf8: Vec::new(),
        };
        if let Some(f) = &file {
            view.scan(f);
        }
        // : a gitlink is a submodule whether in the index OR in HEAD (`git rm --cached lib` removes it
        // index only: the `lib/` folder would then be re-indexed by `git add`).
        for g in head_gitlinks(repo) {
            if !view.gitlinks.contains(&g) {
                view.gitlinks.push(g);
            }
        }
        view.file = file;
        Ok(view)
    }

    /// Sorts the entries of the index into gitlinks, conflicts and non-UTF-8 paths.
    fn scan(&mut self, file: &gix::index::File) {
        for e in file.entries() {
            let path = e.path(file);
            if e.mode.is_submodule() {
                self.gitlinks.push(path.to_owned());
            }
            if e.stage_raw() != 0 {
                *self.conflicted.entry(path.to_owned()).or_insert(0) |= 1 << e.stage_raw();
            }
            if path.to_str().is_err() {
                self.non_utf8.push(path.to_owned());
            }
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.file.as_ref().is_none_or(|f| f.entries().is_empty())
    }

    /// The path (accurate) is followed, at any stage.
    pub(crate) fn contains(&self, path: &str) -> bool {
        match &self.file {
            Some(f) => f.entry_index_by_path(BStr::new(path)).is_ok(),
            None => false,
        }
    }

    fn in_submodule(&self, path: &str) -> bool {
        self.gitlinks.iter().any(|g| {
            let g = g.as_bytes();
            let p = path.as_bytes();
            p == g || (p.len() > g.len() && p.starts_with(g) && p[g.len()] == b'/')
        })
    }

    fn is_conflicted(&self, path: &str) -> bool {
        self.conflicted.contains_key(BStr::new(path))
    }

    /// The conflicted `path` has an entry at `stage` (a side that deleted the file has none).
    fn has_stage(&self, path: &str, stage: u8) -> bool {
        self.conflicted
            .get(BStr::new(path))
            .is_some_and(|mask| mask & (1 << stage) != 0)
    }

    /// For `"all"`: submodules and non-UTF-8 paths followed (crude bytes), plus conflicts if requested.
    fn exclusions(&self, with_conflicts: bool) -> Vec<BString> {
        let mut v: Vec<BString> = self
            .gitlinks
            .iter()
            .chain(self.non_utf8.iter())
            .cloned()
            .collect();
        if with_conflicts {
            v.extend(self.conflicted.keys().cloned());
        }
        v
    }
}

/// The index file as it is on the disk, or `None` when there is none yet.
fn open_index_file(repo: &gix::Repository) -> AppResult<Option<gix::index::File>> {
    match repo.open_index() {
        Ok(f) => Ok(Some(f)),
        Err(gix::worktree::open_index::Error::IndexFile(gix::index::file::init::Error::Io(e)))
            if e.kind() == std::io::ErrorKind::NotFound =>
        {
            Ok(None)
        }
        Err(e) => Err(gix_err(e)),
    }
}

/// Paths of the gitlinks of the HEAD tree declared by its `.gitmodules` (browsing the whole tree would cost
/// a path of all files: a submodule without `.gitmodules` is an inconsistent repository).
/// HEAD unborn, no `.gitmodules` or unreadable file give an empty list.
fn head_gitlinks(repo: &gix::Repository) -> Vec<BString> {
    let Ok(commit) = repo.head_commit() else {
        return Vec::new();
    };
    let Ok(tree) = commit.tree() else {
        return Vec::new();
    };
    let Ok(Some(entry)) = tree.lookup_entry_by_path(".gitmodules") else {
        return Vec::new();
    };
    let Ok(object) = entry.object() else {
        return Vec::new();
    };
    let Ok(config) = gix::config::File::from_bytes_no_includes(
        &object.data,
        gix::config::file::Metadata::api(),
        Default::default(),
    ) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for section in config.sections_by_name("submodule").into_iter().flatten() {
        let Some(path) = section.value("path") else {
            continue;
        };
        let Ok(path) = path.to_str() else { continue };
        if matches!(tree.lookup_entry_by_path(path), Ok(Some(e)) if e.mode().is_commit()) {
            out.push(BString::from(path));
        }
    }
    out
}

pub(crate) async fn load_index_view(repo: &Arc<RepoHandle>) -> AppResult<IndexView> {
    let repo = repo.clone();
    tokio::task::spawn_blocking(move || IndexView::load(&repo.thread_repo())).await?
}

//
pub(crate) fn invalid_paths(reason: &str, paths: Vec<String>) -> AppError {
    let message = match reason {
        "submodule" => "A submodule is read-only: modify it from its own repository.",
        "non-utf8" => "Path no UTF-8: read only.",
        "conflicted" => "Conflicted file: resolve it, then mark it as resolved.",
        "not-conflicted" => "The file is no longer in conflict.",
        "outside-workdir" => "Go outside the depot.",
        "git-dir" => "Nothing can be written inside the .git folder.",
        "symlink" => "The path goes through a symbolic link.",
        "blocked" => "A file or folder is in the way.",
        _ => "Invalid path.",
    };
    AppError::invalid_argument_reason("paths", reason, message).with_detail("paths", json!(paths))
}

/// Deny an empty path, absolute or leaving the repository.
fn check_shape(paths: &[String]) -> AppResult<()> {
    let bad: Vec<String> = paths
        .iter()
        .filter(|p| {
            p.is_empty()
                || p.contains('\0')
                || p.starts_with('/')
                || p.split('/').any(|c| c == "..")
        })
        .cloned()
        .collect();
    if bad.is_empty() {
        Ok(())
    } else {
        Err(invalid_paths("outside-workdir", bad))
    }
}

/// A path containing U+FFFD that does not exist in the index or on the disk is the displayable version of a
/// chemin non UTF-8 (`FileStatus.nonUtf8`).
fn looks_non_utf8(view: &IndexView, workdir: &Path, path: &str) -> bool {
    path.contains('\u{FFFD}')
        && !view.contains(path)
        && std::fs::symlink_metadata(workdir.join(path)).is_err()
}

/// Guards of the six path commands: submodule, no UTF-8 and, if `refuse_conflicts`, conflict.
pub(crate) fn check_paths(
    view: &IndexView,
    workdir: &Path,
    paths: &[String],
    refuse_conflicts: bool,
) -> AppResult<()> {
    check_shape(paths)?;
    let pick =
        |f: &dyn Fn(&str) -> bool| paths.iter().filter(|p| f(p)).cloned().collect::<Vec<_>>();
    let sub = pick(&|p| view.in_submodule(p));
    if !sub.is_empty() {
        return Err(invalid_paths("submodule", sub));
    }
    let non_utf8 = pick(&|p| looks_non_utf8(view, workdir, p));
    if !non_utf8.is_empty() {
        return Err(invalid_paths("non-utf8", non_utf8));
    }
    if refuse_conflicts {
        let conflicted = pick(&|p| view.is_conflicted(p));
        if !conflicted.is_empty() {
            return Err(invalid_paths("conflicted", conflicted));
        }
    }
    Ok(())
}

/// Path NUL flux (`--pathspec-file-nul`).
pub(crate) fn nul_paths<I, S>(paths: I) -> Vec<u8>
where
    I: IntoIterator<Item = S>,
    S: AsRef<[u8]>,
{
    let mut out = Vec::new();
    for p in paths {
        out.extend_from_slice(p.as_ref());
        out.push(0);
    }
    out
}

/// `.` followed by literal exclusions: "all" except submodules, conflicts or non-UTF-8 paths.
/// Pathspec magics require `GIT_LITERAL_PATHSPECS=0` (forced by the appellant). An excluded conflict is protected
/// from `reset`, NOT from `add`, which resolves an unmerged entry all the same (git 2.54): see `stage_all_locked`.
fn all_but(excluded: &[BString]) -> Vec<u8> {
    let mut v = b".\0".to_vec();
    for e in excluded {
        v.extend_from_slice(b":(exclude,literal)");
        v.extend_from_slice(e);
        v.push(0);
    }
    v
}

fn pathspec_magic_env() -> Vec<(String, String)> {
    vec![("GIT_LITERAL_PATHSPECS".into(), "0".into())]
}

/// A missing path between status and action: `GIT_FAILED` "did not match any files" → `NOT_FOUND`.
fn path_not_found(e: AppError) -> AppError {
    let stderr = e.detail("stderr").and_then(|s| s.as_str()).unwrap_or("");
    if e.is(ErrorCode::GitFailed) && stderr.contains("did not match any file") {
        return AppError::not_found("path", "File not found: it may have disappeared.")
            .with_detail("stderr", stderr.to_string());
    }
    e
}

// ── stage / unstage

async fn stage_paths_locked(
    repo: &Arc<RepoHandle>,
    paths: PathsOrAll,
) -> AppResult<StatusSnapshot> {
    let paths = match paths {
        PathsOrAll::Paths(paths) => paths,
        PathsOrAll::All(AllMarker::All) => return stage_all_locked(repo, StageScope::All).await,
    };
    // Explicit paths may name a conflict: staging it is how "mark as resolved" works.
    if !paths.is_empty() {
        let view = load_index_view(repo).await?;
        check_paths(&view, &repo.workdir, &paths, false)?;
        let opts = RunOpts {
            stdin: Some(nul_paths(&paths)),
            command: Some("stage_paths"),
            ..Default::default()
        };
        run(
            repo,
            &["add", "-A", "--pathspec-from-file=-", "--pathspec-file-nul"],
            opts,
        )
        .await
        .map_err(path_not_found)?;
    }
    crate::read::status::status_snapshot(repo).await
}

/// The options of a git command that stages paths (`stdin` lists them, `env` carries the pathspec magic).
fn stage_opts(stdin: Option<Vec<u8>>, env: Vec<(String, String)>) -> RunOpts {
    RunOpts {
        stdin,
        env,
        command: Some("stage_paths"),
        ..Default::default()
    }
}

async fn stage_all_locked(repo: &Arc<RepoHandle>, scope: StageScope) -> AppResult<StatusSnapshot> {
    let view = load_index_view(repo).await?;
    if view.conflicted.is_empty() {
        stage_all_without_conflicts(repo, &view, scope).await?;
    } else {
        stage_all_around_conflicts(repo, &view, scope).await?;
    }
    if scope == StageScope::All {
        unstage_new_non_utf8(repo, &view).await?;
    }
    crate::read::status::status_snapshot(repo).await
}

/// `git add -A|-u`, with the submodules and non-UTF-8 paths excluded when there are any.
async fn stage_all_without_conflicts(
    repo: &Arc<RepoHandle>,
    view: &IndexView,
    scope: StageScope,
) -> AppResult<()> {
    let flag = match scope {
        StageScope::All => "-A",
        StageScope::Tracked => "-u",
    };
    // Submodules and non-UTF-8 paths are never staged by "all stage" (05).
    let excluded = view.exclusions(false);
    if excluded.is_empty() {
        // No pathspec: `add -u -- .` fails on an empty index, `add -u` alone does nothing there.
        run(repo, &["add", flag], stage_opts(None, Vec::new())).await?;
    } else if scope == StageScope::All || !view.is_empty() {
        run(
            repo,
            &["add", flag, "--pathspec-from-file=-", "--pathspec-file-nul"],
            stage_opts(Some(all_but(&excluded)), pathspec_magic_env()),
        )
        .await?;
    }
    Ok(())
}

/// With conflicts in the index: an explicit list of the other paths goes to `git update-index`.
async fn stage_all_around_conflicts(
    repo: &Arc<RepoHandle>,
    view: &IndexView,
    scope: StageScope,
) -> AppResult<()> {
    // `git add` resolves an unmerged entry even when an `:(exclude)` pathspec names it: only an explicit list of
    // the other paths keeps conflicts out (they are resolved one by one, with "mark as resolved"). The list is
    // not capped and already leaves out conflicts, submodules and non-UTF-8 paths. `update-index` is linear in
    // the number of paths (`add --pathspec-from-file` is not) and ignores a path that has disappeared since.
    let list: Vec<String> = crate::read::status::all_unstaged_paths(repo, scope == StageScope::All)
        .await?
        .into_iter()
        .filter(|p| !view.in_submodule(p))
        .filter_map(|p| nested_repo_entry(&repo.workdir, p))
        .collect();
    // `update-index` aborts on a path beyond a symbolic link: such a path can only be a tracked file gone from
    // the disk, removed from the index without a look at the worktree.
    let (beyond_link, list): (Vec<String>, Vec<String>) = list
        .into_iter()
        .partition(|p| beyond_symlink(&repo.workdir, p));
    // Nothing to stage: no git at all. Keep this guard should the command change: with `add --pathspec-from-file`,
    // an empty list means the whole tree, conflicts included.
    if !list.is_empty() {
        let args: &[&str] = match scope {
            // `--replace`: a new file `d` replaces the deleted tracked files `d/*` (and the other way round).
            StageScope::All => &[
                "update-index",
                "--add",
                "--remove",
                "--replace",
                "-z",
                "--stdin",
            ],
            // Without `--add`, nothing untracked can enter the index.
            StageScope::Tracked => &["update-index", "--remove", "-z", "--stdin"],
        };
        run(repo, args, stage_opts(Some(nul_paths(&list)), Vec::new())).await?;
    }
    if !beyond_link.is_empty() {
        run(
            repo,
            &["update-index", "--force-remove", "-z", "--stdin"],
            stage_opts(Some(nul_paths(&beyond_link)), Vec::new()),
        )
        .await?;
    }
    Ok(())
}

/// An untracked nested repository is listed as `dir/`, which `update-index` ignores ("Ignoring path dir/"). Without
/// the slash it becomes a gitlink, as with `git add -A`; one without a commit checked out is left out, since
/// `update-index` would abort the whole batch on it. Any other path is kept as it is.
fn nested_repo_entry(workdir: &Path, path: String) -> Option<String> {
    let Some(dir) = path.strip_suffix('/') else {
        return Some(path);
    };
    let has_head = gix::open(workdir.join(dir)).is_ok_and(|r| r.head_id().is_ok());
    has_head.then(|| dir.to_owned())
}

/// One of the parent folders of `path` (relative to `workdir`) is a symbolic link.
fn beyond_symlink(workdir: &Path, path: &str) -> bool {
    let mut parent = Path::new(path).parent();
    while let Some(p) = parent.filter(|p| !p.as_os_str().is_empty()) {
        if std::fs::symlink_metadata(workdir.join(p)).is_ok_and(|m| m.file_type().is_symlink()) {
            return true;
        }
        parent = p.parent();
    }
    false
}

/// Non-UTF-8 *unfollowed* paths cannot be excluded from a `git add -A` (their bytes are not known)
/// only once in the index) : we remove from the index those he just added.
async fn unstage_new_non_utf8(repo: &Arc<RepoHandle>, before: &IndexView) -> AppResult<()> {
    // APFS and NTFS refuse file names that are not valid UTF-8: nothing to check.
    if !cfg!(all(unix, not(target_os = "macos"))) {
        return Ok(());
    }
    let after = load_index_view(repo).await?;
    let known: BTreeSet<&BString> = before.non_utf8.iter().collect();
    let added: Vec<&BString> = after
        .non_utf8
        .iter()
        .filter(|p| !known.contains(p))
        .collect();
    if added.is_empty() {
        return Ok(());
    }
    let opts = RunOpts {
        stdin: Some(nul_paths(added)),
        command: Some("stage_paths"),
        ..Default::default()
    };
    run(
        repo,
        &[
            "rm",
            "--cached",
            "-q",
            "--pathspec-from-file=-",
            "--pathspec-file-nul",
        ],
        opts,
    )
    .await?;
    Ok(())
}

/// `git rm --cached -r -q` on a pathspec list: empties the index of an unborn branch.
const RM_CACHED_ARGS: [&str; 6] = [
    "rm",
    "--cached",
    "-r",
    "-q",
    "--pathspec-from-file=-",
    "--pathspec-file-nul",
];

/// The options of a git command that unstages paths (`stdin` lists them, `excluded`: it carries `:(exclude)` magic).
fn unstage_opts(stdin: Vec<u8>, excluded: bool) -> RunOpts {
    RunOpts {
        stdin: Some(stdin),
        env: if excluded {
            pathspec_magic_env()
        } else {
            Vec::new()
        },
        command: Some("unstage_paths"),
        ..Default::default()
    }
}

async fn unstage_paths_locked(
    repo: &Arc<RepoHandle>,
    paths: PathsOrAll,
) -> AppResult<StatusSnapshot> {
    let view = load_index_view(repo).await?;
    let unborn = repo.thread_repo().head().map_err(gix_err)?.is_unborn();
    match paths {
        PathsOrAll::Paths(paths) => unstage_listed(repo, &view, paths, unborn).await?,
        PathsOrAll::All(AllMarker::All) => unstage_everything(repo, &view, unborn).await?,
    }
    crate::read::status::status_snapshot(repo).await
}

/// Unstages the given paths (and the old side of a staged rename among them).
async fn unstage_listed(
    repo: &Arc<RepoHandle>,
    view: &IndexView,
    mut paths: Vec<String>,
    unborn: bool,
) -> AppResult<()> {
    if paths.is_empty() {
        return Ok(());
    }
    check_paths(view, &repo.workdir, &paths, true)?;
    if !unborn {
        paths.extend(rename_sources(repo, view, &paths).await?);
    }
    let args: &[&str] = if unborn {
        &RM_CACHED_ARGS
    } else {
        &[
            "restore",
            "--staged",
            "--pathspec-from-file=-",
            "--pathspec-file-nul",
        ]
    };
    run(repo, args, unstage_opts(nul_paths(&paths), false))
        .await
        .map_err(path_not_found)?;
    Ok(())
}

/// Unstages everything but the conflicts, submodules and non-UTF-8 paths.
async fn unstage_everything(
    repo: &Arc<RepoHandle>,
    view: &IndexView,
    unborn: bool,
) -> AppResult<()> {
    // Conflicts stay as they are (resolved one by one), and always a pathspec: a bare `git reset` would also
    // drop MERGE_HEAD / CHERRY_PICK_HEAD / REVERT_HEAD, silently ending the operation in progress.
    let excluded = view.exclusions(true);
    if unborn {
        // Unborn HEAD: index emptys with `rm --cached` (failed on an empty index: nothing to do).
        if !view.is_empty() {
            let opts = unstage_opts(all_but(&excluded), true);
            run(repo, &RM_CACHED_ARGS, opts).await?;
        }
    } else {
        let args = [
            "reset",
            "-q",
            "--pathspec-from-file=-",
            "--pathspec-file-nul",
        ];
        run(repo, &args, unstage_opts(all_but(&excluded), true)).await?;
    }
    Ok(())
}

/// An "old → new" line of the status is a renaming staged: unstage the new path alone would leave
/// Remove the old one from the index, so you add the old path. Only files missing from HEAD but
/// the index can be the destination of a renaming: the status (more expensive) is calculated only
/// for them.
async fn rename_sources(
    repo: &Arc<RepoHandle>,
    view: &IndexView,
    paths: &[String],
) -> AppResult<Vec<String>> {
    let mut added: Vec<&String> = Vec::new();
    for p in paths {
        if view.contains(p) && !exists_in_head(repo, p).await? {
            added.push(p);
        }
    }
    if added.is_empty() {
        return Ok(Vec::new());
    }
    let snap = crate::read::status::status_snapshot(repo).await?;
    Ok(snap
        .files
        .into_iter()
        .filter(|f| f.staged == Some(ChangeKind::Renamed) && added.contains(&&f.path))
        .filter_map(|f| f.old_path)
        .filter(|old| !paths.contains(old))
        .collect())
}

// ── resolve

/// Resolves conflicted `paths` with one side: its version of the file is checked out and staged, or, when that side
/// deleted the file, the file is removed (`git rm`). Every path must still be conflicted in the index, which also
/// confines the command to merges, rebases, cherry-picks, reverts and stash applications. The current content of the
/// files (conflict markers, a resolution in progress) is saved first, like a discard.
async fn resolve_paths_locked(
    repo: &Arc<RepoHandle>,
    paths: Vec<String>,
    side: ConflictSide,
) -> AppResult<StatusSnapshot> {
    if paths.is_empty() {
        return crate::read::status::status_snapshot(repo).await;
    }
    let view = load_index_view(repo).await?;
    check_paths(&view, &repo.workdir, &paths, false)?;
    let paths = still_conflicted(&view, paths)?;
    // `git checkout --ours|--theirs` refuses the whole batch if one path lacks that side.
    let (keep, delete): (Vec<String>, Vec<String>) = paths
        .iter()
        .cloned()
        .partition(|p| view.has_stage(p, side.stage()));

    backup_files(repo, &paths, DiscardSource::Resolve).await?;

    let opts = |paths: &[String]| RunOpts {
        stdin: Some(nul_paths(paths)),
        command: Some("resolve_paths"),
        ..Default::default()
    };
    if !keep.is_empty() {
        run(
            repo,
            &[
                "checkout",
                side.flag(),
                "--pathspec-from-file=-",
                "--pathspec-file-nul",
            ],
            opts(&keep),
        )
        .await
        .map_err(path_not_found)?;
        run(
            repo,
            &["add", "--pathspec-from-file=-", "--pathspec-file-nul"],
            opts(&keep),
        )
        .await
        .map_err(path_not_found)?;
    }
    if !delete.is_empty() {
        run(
            repo,
            &["rm", "-q", "--pathspec-from-file=-", "--pathspec-file-nul"],
            opts(&delete),
        )
        .await
        .map_err(path_not_found)?;
    }
    crate::read::status::status_snapshot(repo).await
}

/// `paths` without repeats, after checking that each of them is still conflicted in the index.
fn still_conflicted(view: &IndexView, paths: Vec<String>) -> AppResult<Vec<String>> {
    let mut seen = BTreeSet::new();
    let paths: Vec<String> = paths
        .into_iter()
        .filter(|p| seen.insert(p.clone()))
        .collect();
    let not_conflicted: Vec<String> = paths
        .iter()
        .filter(|p| !view.is_conflicted(p))
        .cloned()
        .collect();
    if not_conflicted.is_empty() {
        Ok(paths)
    } else {
        Err(invalid_paths("not-conflicted", not_conflicted))
    }
}

/// Marker kind of a line of the worktree file (`<` `|` `=` `>` followed by a space or the end of the line), as the diff
/// viewer's `isConflictMarker` reads it.
fn marker_of(line: &[u8]) -> Option<u8> {
    let line = line.strip_suffix(b"\n").unwrap_or(line);
    let line = line.strip_suffix(b"\r").unwrap_or(line);
    let c = *line.first()?;
    if !matches!(c, b'<' | b'|' | b'=' | b'>') || line.len() < 7 {
        return None;
    }
    if !line[..7].iter().all(|b| *b == c) || line.get(7).is_some_and(|b| *b != b' ') {
        return None;
    }
    Some(c)
}

#[derive(PartialEq, Clone, Copy)]
enum ChunkPart {
    Outside,
    Ours,
    Base,
    Theirs,
}

/// Replaces conflict block number `chunk` of `text` by the lines of `side`, markers (and the `|||||||` base section)
/// dropped. Returns the new text and whether other blocks remain, or `None` when there is no such (complete) block. The
/// other blocks are left untouched, line endings included.
fn replace_chunk(text: &[u8], side: ConflictSide, chunk: u32) -> Option<(Vec<u8>, bool)> {
    let lines: Vec<&[u8]> = text.split_inclusive(|b| *b == b'\n').collect();
    let blocks = conflict_blocks(&lines);
    let &(from, to) = blocks.get(chunk as usize)?;
    let mut out = Vec::with_capacity(text.len());
    let mut part = ChunkPart::Outside;
    for (i, l) in lines.iter().enumerate() {
        if i < from || i > to {
            out.extend_from_slice(l);
        } else if i == from {
            part = ChunkPart::Ours;
        } else if block_line_kept(&mut part, marker_of(l), i == to, side) {
            out.extend_from_slice(l);
        }
    }
    Some((out, blocks.len() > 1))
}

/// (first, last) line indexes of every complete conflict block.
fn conflict_blocks(lines: &[&[u8]]) -> Vec<(usize, usize)> {
    let mut blocks: Vec<(usize, usize)> = Vec::new();
    let (mut part, mut start) = (ChunkPart::Outside, 0);
    for (i, l) in lines.iter().enumerate() {
        match (part, marker_of(l)) {
            (ChunkPart::Outside, Some(b'<')) => (part, start) = (ChunkPart::Ours, i),
            (ChunkPart::Ours, Some(b'|')) => part = ChunkPart::Base,
            (ChunkPart::Ours | ChunkPart::Base, Some(b'=')) => part = ChunkPart::Theirs,
            (ChunkPart::Theirs, Some(b'>')) => {
                blocks.push((start, i));
                part = ChunkPart::Outside;
            }
            _ => {}
        }
    }
    blocks
}

/// Moves `part` past a line inside a conflict block (after its `<<<<<<<` line) and tells whether the line is kept:
/// only the lines of `side`, without the markers; `last` is the closing `>>>>>>>` line.
fn block_line_kept(
    part: &mut ChunkPart,
    marker: Option<u8>,
    last: bool,
    side: ConflictSide,
) -> bool {
    match (*part, marker) {
        (ChunkPart::Ours, Some(b'|')) => {
            *part = ChunkPart::Base;
            false
        }
        (ChunkPart::Ours | ChunkPart::Base, Some(b'=')) => {
            *part = ChunkPart::Theirs;
            false
        }
        _ if last => false,
        (ChunkPart::Ours, _) => side == ConflictSide::Ours,
        (ChunkPart::Theirs, _) => side == ConflictSide::Theirs,
        _ => false,
    }
}

/// Resolves one conflict block of a conflicted file with one side: only that block is rewritten in the worktree file,
/// the other blocks keep their markers. The file is staged (like `resolve_paths`) once no block is left; until then it
/// stays in conflict. The content before the write is saved first.
async fn resolve_chunk_locked(
    repo: &Arc<RepoHandle>,
    path: String,
    side: ConflictSide,
    chunk: u32,
) -> AppResult<StatusSnapshot> {
    let paths = vec![path];
    let view = load_index_view(repo).await?;
    check_paths(&view, &repo.workdir, &paths, false)?;
    if !view.is_conflicted(&paths[0]) {
        return Err(invalid_paths("not-conflicted", paths));
    }
    let full = repo.workdir.join(&paths[0]);
    let bytes = tokio::task::spawn_blocking({
        let full = full.clone();
        move || std::fs::read(full)
    })
    .await
    .map_err(|e| AppError::internal(e.to_string()))?
    .map_err(|_| {
        AppError::not_found("path", format!("File not found: {}", paths[0]))
            .with_detail("name", paths[0].clone())
    })?;
    if std::str::from_utf8(&bytes).is_err() {
        return Err(invalid_paths("non-utf8", paths));
    }
    let Some((new, more)) = replace_chunk(&bytes, side, chunk) else {
        return Err(AppError::invalid_argument_reason(
            "chunk",
            "no-such-chunk",
            "This conflict block is no longer in the file.",
        ));
    };

    backup_files(repo, &paths, DiscardSource::Resolve).await?;
    tokio::task::spawn_blocking(move || std::fs::write(full, new))
        .await
        .map_err(|e| AppError::internal(e.to_string()))??;
    if !more {
        run(
            repo,
            &["add", "--pathspec-from-file=-", "--pathspec-file-nul"],
            RunOpts {
                stdin: Some(nul_paths(&paths)),
                command: Some("resolve_chunk"),
                ..Default::default()
            },
        )
        .await
        .map_err(path_not_found)?;
    }
    crate::read::status::status_snapshot(repo).await
}

// ── discard

/// Files targeted by a display: followed (restored from the index) and not tracked (removeed).
/// present on the disc are first saved.
#[derive(Default, Debug)]
struct DiscardPlan {
    tracked: Vec<String>,
    untracked: Vec<String>,
}

async fn discard_paths_locked(
    repo: &Arc<RepoHandle>,
    paths: PathsOrAll,
) -> AppResult<StatusSnapshot> {
    let view = load_index_view(repo).await?;
    let plan = match paths {
        PathsOrAll::Paths(paths) => plan_listed_discard(&view, &repo.workdir, paths)?,
        PathsOrAll::All(AllMarker::All) => plan_discard_all(repo, &view).await?,
    };
    if !plan.tracked.is_empty() || !plan.untracked.is_empty() {
        apply_discard(repo, &plan).await?;
    }
    crate::read::status::status_snapshot(repo).await
}

/// The given paths, each tracked (restored from the index) or untracked (removed); one that is neither is not found.
fn plan_listed_discard(
    view: &IndexView,
    workdir: &Path,
    paths: Vec<String>,
) -> AppResult<DiscardPlan> {
    check_paths(view, workdir, &paths, true)?;
    let mut plan = DiscardPlan::default();
    for p in paths {
        if view.contains(&p) {
            plan.tracked.push(p);
        } else if std::fs::symlink_metadata(workdir.join(&p)).is_ok() {
            plan.untracked.push(p);
        } else {
            return Err(
                AppError::not_found("path", format!("File not found: {p}")).with_detail("name", p)
            );
        }
    }
    Ok(plan)
}

/// "Cancell All" applies to **all** modified or untracked paths, without the 10,000 status entries.
/// `all_unstaged_paths` already excludes submodules, conflicts and non-UTF-8 paths.
async fn plan_discard_all(repo: &Arc<RepoHandle>, view: &IndexView) -> AppResult<DiscardPlan> {
    let mut plan = DiscardPlan::default();
    for path in crate::read::status::all_unstaged_paths(repo, true).await? {
        if view.in_submodule(&path) {
            continue;
        }
        if view.contains(&path) {
            plan.tracked.push(path);
        } else {
            plan.untracked.push(path);
        }
    }
    Ok(plan)
}

/// Backs the files up, then restores the tracked ones from the index and removes the untracked ones.
async fn apply_discard(repo: &Arc<RepoHandle>, plan: &DiscardPlan) -> AppResult<()> {
    // 1. Backup of current content: if it fails, nothing is changed.
    let to_save: Vec<String> = plan
        .tracked
        .iter()
        .chain(plan.untracked.iter())
        .cloned()
        .collect();
    backup_files(repo, &to_save, DiscardSource::Discard).await?;

    // 2. Tracks: repository from index. 3. Not followed: `git clean -f -q`, never -d nor -x.
    // A discard has no undo entry: the backup above, listed by `discard_list`, is how it is taken back.
    if !plan.tracked.is_empty() {
        let opts = RunOpts {
            stdin: Some(nul_paths(&plan.tracked)),
            command: Some("discard_paths"),
            ..Default::default()
        };
        run(
            repo,
            &[
                "restore",
                "--worktree",
                "--pathspec-from-file=-",
                "--pathspec-file-nul",
            ],
            opts,
        )
        .await
        .map_err(path_not_found)?;
    }
    for batch in argv_batches(&plan.untracked) {
        let mut args: Vec<&str> = vec!["clean", "-f", "-q", "--"];
        args.extend(batch.iter().map(String::as_str));
        run(
            repo,
            &args,
            RunOpts {
                command: Some("discard_paths"),
                ..Default::default()
            },
        )
        .await?;
    }
    Ok(())
}

/// Cut `paths` into batches for the argv of a git command.
fn argv_batches(paths: &[String]) -> Vec<&[String]> {
    let mut batches = Vec::new();
    let (mut start, mut bytes) = (0, 0);
    for (i, p) in paths.iter().enumerate() {
        if i > start && (i - start >= CLEAN_BATCH_PATHS || bytes + p.len() + 1 > CLEAN_BATCH_BYTES)
        {
            batches.push(&paths[start..i]);
            (start, bytes) = (i, 0);
        }
        bytes += p.len() + 1;
    }
    if start < paths.len() {
        batches.push(&paths[start..]);
    }
    batches
}

/// Cite a path like git (`unquote_c_style`) when `git hash-object --stdin-paths` needs it.
pub(crate) fn c_quote_if_needed(path: &str) -> String {
    let needs = path.starts_with('"')
        || path
            .bytes()
            .any(|b| b < 0x20 || b == 0x7f || b == b'"' || b == b'\\');
    if !needs {
        return path.to_string();
    }
    let mut out = String::from("\"");
    for ch in path.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            c if (c as u32) < 0x20 || c as u32 == 0x7f => {
                out.push_str(&format!("\\{:03o}", c as u32))
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// A worktree file saved by [`backup_files`].
struct Saved {
    path: String,
    kind: DiscardKind,
    size: u64,
}

/// Writes the current content of the files in the worktree as blobs (`git hash-object -w --no-filters
/// --stdin-paths`) and records them in the trash (`crate::trash`), so that they can be found by name; `git fsck
/// --lost-found` finds them too. The bytes are stored as they are on disk, without the clean filters (end-of-line
/// conversion, LFS), so that a restore writes back exactly what was discarded. A symbolic link is saved as the text of
/// its target. The caller changes nothing: if this fails, nothing was discarded. Returns how many files the trash now
/// lists (0 when the output of git was not understood: the blobs exist, the journal was not written).
pub(crate) async fn backup_files(
    repo: &Arc<RepoHandle>,
    paths: &[String],
    source: DiscardSource,
) -> AppResult<usize> {
    let entries = save_files(repo, paths, source).await?;
    Ok(crate::trash::record(repo, entries))
}

/// [`backup_files`] without the journal: writes the blobs and returns the entries for the caller to record.
pub(crate) async fn save_files(
    repo: &Arc<RepoHandle>,
    paths: &[String],
    source: DiscardSource,
) -> AppResult<Vec<DiscardedFile>> {
    let workdir = repo.workdir.clone();
    let owned: Vec<String> = paths.to_vec();
    let (files, links) =
        tokio::task::spawn_blocking(move || scan_worktree(&workdir, owned)).await?;

    let fail = backup_failure(source);
    let oids = hash_files(repo, &files).await.map_err(fail)?;
    let link_oids = hash_links(repo, &links).await.map_err(fail)?;

    // One oid per path, in order; anything else means the output was not understood: keep the blobs, skip the journal.
    if oids.len() != files.len() || link_oids.len() != links.len() {
        tracing::warn!("discard backup: unexpected hash-object output, trash not updated");
        return Ok(Vec::new());
    }
    let time = crate::trash::now_secs();
    let entry = |saved: Saved, oid: String| DiscardedFile {
        id: crate::trash::new_id(),
        path: saved.path,
        oid,
        kind: saved.kind,
        size: saved.size,
        time,
        source,
    };
    let entries: Vec<DiscardedFile> = files
        .into_iter()
        .zip(oids)
        .map(|(f, oid)| entry(f, oid))
        .chain(
            links
                .into_iter()
                .zip(link_oids)
                .map(|((f, _), oid)| entry(f, oid)),
        )
        .collect();
    Ok(entries)
}

/// Looks at what each path is in the worktree: the files to save as they are, and the symbolic links with their
/// target. A path that is gone, a folder or something else is skipped.
fn scan_worktree(workdir: &Path, paths: Vec<String>) -> (Vec<Saved>, Vec<(Saved, String)>) {
    let mut files = Vec::new();
    let mut links = Vec::new();
    for p in paths {
        let Ok(m) = std::fs::symlink_metadata(workdir.join(&p)) else {
            continue;
        };
        if m.file_type().is_symlink() {
            if let Ok(target) = std::fs::read_link(workdir.join(&p)) {
                let target = target.to_string_lossy().into_owned();
                let saved = Saved {
                    path: p,
                    kind: DiscardKind::Symlink,
                    size: target.len() as u64,
                };
                links.push((saved, target));
            }
        } else if m.is_file() {
            let kind = if is_executable(&m) {
                DiscardKind::Executable
            } else {
                DiscardKind::File
            };
            files.push(Saved {
                path: p,
                kind,
                size: m.len(),
            });
        }
    }
    (files, links)
}

/// `git hash-object -w --no-filters --stdin-paths` on the files: one oid per line of output.
async fn hash_files(repo: &Arc<RepoHandle>, files: &[Saved]) -> AppResult<Vec<String>> {
    if files.is_empty() {
        return Ok(Vec::new());
    }
    let stdin: String = files
        .iter()
        .map(|f| format!("{}\n", c_quote_if_needed(&f.path)))
        .collect();
    let opts = RunOpts {
        stdin: Some(stdin.into_bytes()),
        command: Some("discard_backup"),
        ..Default::default()
    };
    let out = run(
        repo,
        &["hash-object", "-w", "--no-filters", "--stdin-paths"],
        opts,
    )
    .await?;
    Ok(out
        .stdout_str()
        .lines()
        .map(|l| l.trim().to_string())
        .collect())
}

/// `git hash-object -w --stdin` on each link target: one oid per link.
async fn hash_links(repo: &Arc<RepoHandle>, links: &[(Saved, String)]) -> AppResult<Vec<String>> {
    let mut oids: Vec<String> = Vec::with_capacity(links.len());
    for (_, target) in links {
        let opts = RunOpts {
            stdin: Some(target.clone().into_bytes()),
            command: Some("discard_backup"),
            ..Default::default()
        };
        let out = run(repo, &["hash-object", "-w", "--stdin"], opts).await?;
        oids.push(out.stdout_str().trim().to_string());
    }
    Ok(oids)
}

/// The error of a failed backup. Each caller changes nothing when it fails; the message says what that caller was about
/// to do.
fn backup_failure(source: DiscardSource) -> impl Fn(AppError) -> AppError + Copy {
    let message = match source {
        DiscardSource::Discard | DiscardSource::DiscardHunk => {
            "The backup before cancellation failed: no changes were cancelled."
        }
        DiscardSource::Resolve => "The backup before resolving failed: no file was changed.",
        DiscardSource::Restore => "The backup before restoring failed: no file was restored.",
        DiscardSource::Skip => "The backup before skipping failed: nothing was skipped.",
    };
    move |mut e: AppError| {
        e.message = message.to_string();
        e
    }
}

/// A staged version that only the index holds (the worktree has something else, or nothing).
pub(crate) struct IndexBlob {
    pub path: String,
    pub oid: gix::ObjectId,
    pub kind: DiscardKind,
}

/// Saves index blobs for the trash, as [`save_files`] does for worktree files, and returns the entries for the caller
/// to record, each with the index blob it saved. The trash restores raw bytes, so a file is saved as git would check
/// it out (`checkout-index --temp`: smudge and eol filters, git-lfs included), the same form [`save_files`] reads from
/// the disk; a symbolic link's blob is its target and needs no filter. Writing the object again also freshens it, so
/// that it gets the whole grace period before `gc` prunes it.
pub(crate) async fn save_index_blobs(
    repo: &Arc<RepoHandle>,
    blobs: Vec<IndexBlob>,
    source: DiscardSource,
) -> AppResult<Vec<(DiscardedFile, gix::ObjectId)>> {
    if blobs.is_empty() {
        return Ok(Vec::new());
    }
    let fail = backup_failure(source);
    let time = crate::trash::now_secs();
    let mut entries: Vec<(DiscardedFile, gix::ObjectId)> = Vec::with_capacity(blobs.len());
    for blob in blobs {
        let (oid, size) = if blob.kind == DiscardKind::Symlink {
            save_symlink_blob(repo, blob.oid).await.map_err(fail)?
        } else {
            save_checked_out_blob(repo, &blob.path)
                .await
                .map_err(fail)?
        };
        if gix::ObjectId::from_hex(oid.as_bytes()).is_err() {
            tracing::warn!(
                "discard backup: unexpected hash-object output for {}",
                blob.path
            );
            continue;
        }
        entries.push((
            DiscardedFile {
                id: crate::trash::new_id(),
                path: blob.path,
                oid,
                kind: blob.kind,
                size,
                time,
                source,
            },
            blob.oid,
        ));
    }
    Ok(entries)
}

/// The link target, written again as it is.
async fn save_symlink_blob(repo: &Arc<RepoHandle>, oid: gix::ObjectId) -> AppResult<(String, u64)> {
    let data = {
        let repo = repo.clone();
        tokio::task::spawn_blocking(move || {
            repo.thread_repo()
                .find_blob(oid)
                .map(|b| b.detach().data)
                .map_err(gix_err)
        })
        .await??
    };
    let size = data.len() as u64;
    let opts = RunOpts {
        stdin: Some(data),
        command: Some("discard_backup"),
        ..Default::default()
    };
    let out = run(repo, &["hash-object", "-w", "--stdin"], opts).await?;
    Ok((out.stdout_str().trim().to_string(), size))
}

/// The index version of `path` as the worktree would get it: git checks it out to a temporary file at the top of the
/// worktree, which is hashed without filters (as [`save_files`] does) and removed.
async fn save_checked_out_blob(repo: &Arc<RepoHandle>, path: &str) -> AppResult<(String, u64)> {
    let opts = || RunOpts {
        command: Some("discard_backup"),
        ..Default::default()
    };
    let out = run(repo, &["checkout-index", "--temp", "--", path], opts()).await?;
    let stdout = out.stdout_str();
    let temp = stdout.split('\t').next().unwrap_or("").trim();
    if temp.is_empty() || temp.contains('/') {
        return Err(AppError::new(
            ErrorCode::GitFailed,
            "git checkout-index --temp gave no temporary file",
        ));
    }
    let temp_path = repo.workdir.join(temp);
    let hashed = async {
        let size = std::fs::metadata(&temp_path)?.len();
        let out = run(
            repo,
            &["hash-object", "-w", "--no-filters", "--", temp],
            opts(),
        )
        .await?;
        Ok::<_, AppError>((out.stdout_str().trim().to_string(), size))
    }
    .await;
    let _ = std::fs::remove_file(&temp_path);
    hashed
}

#[cfg(unix)]
fn is_executable(m: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    m.permissions().mode() & 0o111 != 0
}

#[cfg(not(unix))]
fn is_executable(_: &std::fs::Metadata) -> bool {
    false
}

// ── Hunks

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HunkOp {
    Stage,
    Unstage,
    Discard,
}

async fn hunk_locked(
    repo: &Arc<RepoHandle>,
    args: HunkArgs,
    op: HunkOp,
) -> AppResult<StatusSnapshot> {
    let path = args.path;
    let context = crate::read::diff::context_lines(args.context_lines)?;
    let view = load_index_view(repo).await?;
    check_paths(&view, &repo.workdir, std::slice::from_ref(&path), true)?;

    let source = match op {
        HunkOp::Stage | HunkOp::Discard => DiffSource::Unstaged,
        HunkOp::Unstage => DiffSource::Staged,
    };
    let diff = crate::read::diff::diff_with_context(repo, &path, &source, false, context).await?;
    if diff.hash != args.diff_hash {
        return Err(AppError::stale("diff"));
    }
    check_hunkable(&diff, &path)?;
    // The patch is built from a one-hunk diff of its own (the whole hunk or the picked lines), so that the kind of
    // file (whole file added or removed) is judged on what the patch really does.
    let dir = match op {
        HunkOp::Stage => Direction::Forward,
        HunkOp::Unstage | HunkOp::Discard => Direction::Reverse,
    };
    let narrowed = patch::narrow_hunk(&diff, args.hunk_index as usize, args.lines.as_deref(), dir)?;
    let kind = patch_kind(repo, &view, &narrowed, &path, op).await?;
    let patch = hunk_patch(&narrowed, 0, kind)?;
    let command = match op {
        HunkOp::Stage => "stage_hunk",
        HunkOp::Unstage => "unstage_hunk",
        HunkOp::Discard => "discard_hunk",
    };
    let apply_opts = RunOpts {
        stdin: Some(patch),
        command: Some(command),
        ..Default::default()
    };

    apply_hunk_patch(repo, &view, &path, op, apply_opts).await?;
    crate::read::status::status_snapshot(repo).await
}

/// Runs `git apply` on the patch of `apply_opts` the way `op` needs it.
async fn apply_hunk_patch(
    repo: &Arc<RepoHandle>,
    view: &IndexView,
    path: &str,
    op: HunkOp,
    apply_opts: RunOpts,
) -> AppResult<()> {
    match op {
        HunkOp::Stage => stage_patch(repo, view, path, apply_opts).await?,
        HunkOp::Unstage => {
            let args = [
                "apply",
                "--cached",
                "--reverse",
                "--recount",
                "--whitespace=nowarn",
                "-",
            ];
            run(repo, &args, apply_opts).await?;
        }
        HunkOp::Discard => {
            // Same backup as `discard_paths`: if it fails, nothing is changed.
            backup_files(repo, &[path.to_string()], DiscardSource::DiscardHunk).await?;
            let args = [
                "apply",
                "--reverse",
                "--recount",
                "--whitespace=nowarn",
                "-",
            ];
            run(repo, &args, apply_opts).await?;
        }
    }
    Ok(())
}

/// A hunk can only be taken from a text file that git read as UTF-8 and that is not a submodule.
fn check_hunkable(diff: &FileDiff, path: &str) -> AppResult<()> {
    if diff.submodule.is_some() {
        return Err(invalid_paths("submodule", vec![path.to_string()]));
    }
    if diff.binary {
        return Err(AppError::invalid_argument_reason(
            "path",
            "binary",
            "A binary file has no hunk.",
        ));
    }
    if diff.lossy {
        // The hunk text is decoded with U+FFFD: the patch would rewrite the invalid bytes.
        return Err(AppError::invalid_argument_reason(
            "path",
            "non-utf8",
            "This file is not valid UTF-8: stage or discard the whole file.",
        ));
    }
    if diff.too_large.is_some() {
        return Err(AppError::invalid_argument_reason(
            "path",
            "too-large",
            "File too big: load the diff first.",
        ));
    }
    Ok(())
}

/// `git apply --cached` of the patch. A file that is not tracked is first added with `git add -N` (intent to add),
/// under the same lock, and the index is put back as it was if the patch does not apply. `apply_opts` carries the
/// patch on stdin and the name of the command.
async fn stage_patch(
    repo: &Arc<RepoHandle>,
    view: &IndexView,
    path: &str,
    apply_opts: RunOpts,
) -> AppResult<()> {
    let intent_to_add = !view.contains(path);
    let command = apply_opts.command;
    let intent_opts = || RunOpts {
        stdin: Some(nul_paths([path])),
        command,
        ..Default::default()
    };
    if intent_to_add {
        run(
            repo,
            &["add", "-N", "--pathspec-from-file=-", "--pathspec-file-nul"],
            intent_opts(),
        )
        .await
        .map_err(path_not_found)?;
    }
    let args = ["apply", "--cached", "--recount", "--whitespace=nowarn", "-"];
    if let Err(e) = run(repo, &args, apply_opts).await {
        if intent_to_add {
            // Cancel `add -N`: the index returns to the pre-call status.
            let args = [
                "rm",
                "--cached",
                "-q",
                "--pathspec-from-file=-",
                "--pathspec-file-nul",
            ];
            if let Err(undo_err) = run(repo, &args, intent_opts()).await {
                tracing::debug!("stage hunk: could not cancel `add -N` for {path}: {undo_err}");
            }
        }
        return Err(e);
    }
    Ok(())
}

/// File Nature for `git apply`: A fully added or deleted file requires the header
/// `new file mode` / `deleted file mode` (if not the input would remain there, empty).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PatchKind {
    Modify,
    /// The patch (possibly inverted) creates or removes the entire file.
    NewFile,
    DeleteFile,
}

/// The diff is an integer file added (`@@ -0,0 +1,N @@`) or deleted (`@@ -1,N +0,0 @@`): a single hunk.
fn is_whole_file_add(diff: &FileDiff) -> bool {
    diff.hunks.len() == 1 && diff.hunks[0].old_lines == 0 && diff.hunks[0].old_start == 0
}

fn is_whole_file_delete(diff: &FileDiff) -> bool {
    diff.hunks.len() == 1 && diff.hunks[0].new_lines == 0 && diff.hunks[0].new_start == 0
}

/// `FileDiff` modes are only provided if they change: the existence of the file on either side is read
/// on disk and in index/HEAD.
async fn patch_kind(
    repo: &Arc<RepoHandle>,
    view: &IndexView,
    diff: &FileDiff,
    path: &str,
    op: HunkOp,
) -> AppResult<PatchKind> {
    let on_disk = std::fs::symlink_metadata(repo.workdir.join(path)).is_ok();
    let in_index = view.contains(path);
    Ok(match op {
        // Index: the entry exists (followed, or `add -N`); only the deletion of a file missing from the disk changes
        // the header.
        HunkOp::Stage if !on_disk && is_whole_file_delete(diff) => PatchKind::DeleteFile,
        HunkOp::Stage => PatchKind::Modify,
        // Inverse on worktree: Unfollowed file disappears if it is entire in hunk; a file
        // deleted is recreated.
        HunkOp::Discard if !in_index && is_whole_file_add(diff) => PatchKind::NewFile,
        HunkOp::Discard if !on_disk && is_whole_file_delete(diff) => PatchKind::DeleteFile,
        HunkOp::Discard => PatchKind::Modify,
        // Inverse on the index: an added file (absent from HEAD) comes out of the index; a deleted file returns to it.
        HunkOp::Unstage if is_whole_file_add(diff) && !exists_in_head(repo, path).await? => {
            PatchKind::NewFile
        }
        HunkOp::Unstage if !in_index && is_whole_file_delete(diff) => PatchKind::DeleteFile,
        HunkOp::Unstage => PatchKind::Modify,
    })
}

async fn exists_in_head(repo: &Arc<RepoHandle>, path: &str) -> AppResult<bool> {
    let repo = repo.clone();
    let path = path.to_string();
    tokio::task::spawn_blocking(move || -> AppResult<bool> {
        let r = repo.thread_repo();
        if r.head().map_err(gix_err)?.is_unborn() {
            return Ok(false);
        }
        let tree = r.head_commit().map_err(gix_err)?.tree().map_err(gix_err)?;
        Ok(tree.lookup_entry_by_path(&path).map_err(gix_err)?.is_some())
    })
    .await?
}

/// Patch of a single hunk, built by the backend from its own diff (the front never sends text of
/// patch): `read::diff::hunk_to_patch` for a modified file; for a fully added or deleted file, the
/// same body of hunk under a header `new file mode` / `deleted file mode`. The counters of the header of hunk are
/// recalculated by `git apply --recount`.
fn hunk_patch(diff: &FileDiff, hunk_index: usize, kind: PatchKind) -> AppResult<Vec<u8>> {
    if hunk_index >= diff.hunks.len() {
        return Err(AppError::invalid_argument_reason(
            "hunkIndex",
            "out-of-range",
            "This hunk does not exist.",
        ));
    }
    let plain = crate::read::diff::hunk_to_patch(diff, hunk_index);
    let Some(header) = file_header(diff, kind) else {
        return Ok(plain.into_bytes());
    };
    let body_at = plain
        .find("\n@@")
        .map(|i| i + 1)
        .ok_or_else(|| AppError::internal("Patch of hunk poorly formed: header @@ not found."))?;
    Ok(format!("{header}{}", &plain[body_at..]).into_bytes())
}

/// The header that makes `git apply` create or delete the whole file; `None` for a plain modification.
fn file_header(diff: &FileDiff, kind: PatchKind) -> Option<String> {
    let a = patch_name("a/", &diff.path);
    let b = patch_name("b/", &diff.path);
    let mode = |m: Option<u32>| m.unwrap_or(0o100644);
    match kind {
        PatchKind::Modify => None,
        PatchKind::NewFile => Some(new_file_header(&a, &b, mode(diff.new_mode))),
        PatchKind::DeleteFile => Some(deleted_file_header(&a, &b, mode(diff.old_mode))),
    }
}

fn new_file_header(a: &str, b: &str, mode: u32) -> String {
    format!("diff --git {a} {b}\nnew file mode {mode:o}\n--- /dev/null\n+++ {b}\n")
}

fn deleted_file_header(a: &str, b: &str, mode: u32) -> String {
    format!("diff --git {a} {b}\ndeleted file mode {mode:o}\n--- {a}\n+++ /dev/null\n")
}

/// `a/<path>` or `b/<path>`, quoted as git if necessary.
fn patch_name(prefix: &str, path: &str) -> String {
    c_quote_if_needed(&format!("{prefix}{path}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{DiffLine, DiffLineKind, DiffStats, Hunk};

    fn line(kind: DiffLineKind, text: &str) -> DiffLine {
        DiffLine {
            kind,
            old_no: None,
            new_no: None,
            text: text.into(),
        }
    }

    fn diff(hunks: Vec<Hunk>) -> FileDiff {
        FileDiff {
            path: "dir avec espace/é.txt".into(),
            old_path: None,
            old_mode: None,
            new_mode: None,
            binary: false,
            lossy: false,
            too_large: None,
            old_size: None,
            new_size: None,
            hunks,
            stats: DiffStats {
                added: 0,
                removed: 0,
            },
            hash: "h".into(),
            submodule: None,
            lfs_pointer: None,
        }
    }

    fn hunk() -> Hunk {
        Hunk {
            header: "@@ -1,2 +1,2 @@ ctx".into(),
            old_start: 1,
            old_lines: 2,
            new_start: 1,
            new_lines: 2,
            lines: vec![
                line(DiffLineKind::Ctx, "a"),
                line(DiffLineKind::Del, "b"),
                line(DiffLineKind::Add, "c"),
                line(DiffLineKind::Noeol, ""),
            ],
        }
    }

    #[test]
    fn nul_stream_ends_every_path_with_nul() {
        assert_eq!(nul_paths(["a b", "é"]), b"a b\0\xc3\xa9\0".to_vec());
    }

    #[test]
    fn exclusions_are_literal_pathspecs() {
        let v = all_but(&[BString::from("lib"), BString::from("x y")]);
        assert_eq!(
            v,
            b".\0:(exclude,literal)lib\0:(exclude,literal)x y\0".to_vec()
        );
    }

    #[test]
    fn quoting_only_when_git_needs_it() {
        assert_eq!(
            c_quote_if_needed("dir avec espace/é.txt"),
            "dir avec espace/é.txt"
        );
        assert_eq!(c_quote_if_needed("a\nb"), "\"a\\nb\"");
        assert_eq!(c_quote_if_needed("a\"b\\c"), "\"a\\\"b\\\\c\"");
        assert_eq!(c_quote_if_needed("\"x"), "\"\\\"x\"");
    }

    #[test]
    fn a_modification_is_the_read_module_patch() {
        let d = diff(vec![hunk()]);
        let p = String::from_utf8(hunk_patch(&d, 0, PatchKind::Modify).unwrap()).unwrap();
        assert_eq!(p, crate::read::diff::hunk_to_patch(&d, 0));
        assert!(p.contains("@@ -1,2 +1,2 @@ ctx\n a\n-b\n+c\n"), "{p}");
        assert!(p.contains("\\ No newline at end of file\n"), "{p}");
    }

    #[test]
    fn new_and_deleted_files_name_dev_null_with_their_mode_and_keep_the_hunk_body() {
        let mut d = diff(vec![hunk()]);
        d.new_mode = Some(0o100755);
        let p = String::from_utf8(hunk_patch(&d, 0, PatchKind::NewFile).unwrap()).unwrap();
        assert!(
            p.starts_with(
                "diff --git a/dir avec espace/é.txt b/dir avec espace/é.txt\nnew file mode 100755\n\
                 --- /dev/null\n+++ b/dir avec espace/é.txt\n@@ -1,2 +1,2 @@ ctx\n"
            ),
            "{p}"
        );
        d.old_mode = Some(0o100644);
        let p = String::from_utf8(hunk_patch(&d, 0, PatchKind::DeleteFile).unwrap()).unwrap();
        assert!(
            p.contains(
                "deleted file mode 100644\n--- a/dir avec espace/é.txt\n+++ /dev/null\n\
                 @@ -1,2 +1,2 @@ ctx\n a\n-b\n+c\n"
            ),
            "{p}"
        );
    }

    #[test]
    fn whole_file_hunks_are_recognised_from_their_header_counts() {
        let mut add = diff(vec![hunk()]);
        add.hunks[0].old_start = 0;
        add.hunks[0].old_lines = 0;
        assert!(is_whole_file_add(&add) && !is_whole_file_delete(&add));
        let mut del = diff(vec![hunk()]);
        del.hunks[0].new_start = 0;
        del.hunks[0].new_lines = 0;
        assert!(is_whole_file_delete(&del) && !is_whole_file_add(&del));
        // Several hunks: Never a whole file.
        let mut two = diff(vec![hunk(), hunk()]);
        two.hunks[0].old_start = 0;
        two.hunks[0].old_lines = 0;
        assert!(!is_whole_file_add(&two));
        assert!(
            !is_whole_file_add(&diff(vec![hunk()])),
            "a hunk modification is not an addition"
        );
    }

    #[test]
    fn hunk_out_of_range_is_an_invalid_argument() {
        let d = diff(vec![hunk()]);
        let e = hunk_patch(&d, 3, PatchKind::Modify).unwrap_err();
        assert!(e.is(ErrorCode::InvalidArgument));
        assert_eq!(
            e.detail("field").and_then(|v| v.as_str()),
            Some("hunkIndex")
        );
    }

    #[test]
    fn argv_batches_bound_the_count_and_the_bytes() {
        let many: Vec<String> = (0..2500).map(|i| format!("d/f{i}.txt")).collect();
        let batches = argv_batches(&many);
        assert_eq!(batches.iter().map(|b| b.len()).sum::<usize>(), 2500);
        assert!(batches.iter().all(|b| b.len() <= CLEAN_BATCH_PATHS));
        assert_eq!(batches.len(), 3);
        let long: Vec<String> = (0..10)
            .map(|i| format!("{}{i}", "x".repeat(40_000)))
            .collect();
        let batches = argv_batches(&long);
        assert!(
            batches
                .iter()
                .all(|b| b.iter().map(|p| p.len() + 1).sum::<usize>() <= CLEAN_BATCH_BYTES)
        );
        assert_eq!(batches.iter().map(|b| b.len()).sum::<usize>(), 10);
        assert!(argv_batches(&[]).is_empty());
    }

    #[test]
    fn shape_check_rejects_escapes() {
        assert!(check_shape(&["../x".into()]).is_err());
        assert!(check_shape(&["/abs".into()]).is_err());
        assert!(check_shape(&["".into()]).is_err());
        assert!(check_shape(&["a/b.txt".into(), "c".into()]).is_ok());
    }
}
