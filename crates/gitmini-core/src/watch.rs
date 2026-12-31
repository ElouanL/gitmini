//! Watcher (-architecture.md §8).
//!
//! Watcher house on `notify` crude, without debunking third party:
//!
//! ```text
//!  notify (OS thread) --Msg--> thread "gitmini-watch" --Raw--> debounce task
//!                              classification                  150 ms of calm / 1 s max
//!                              gix exclusion stack             (+ refresh_index and op:state
//!                              buffer during writing            before the emission)
//! ```
//!
//! - **repository**: `<git_dir>` and `<common_dir>` (distinct in a linked worktree). Linux: non-recursive watches
//!   (root, recursive `refs/`, `logs/refs/`, `rebase-merge/` `rebase-apply/` `sequencer/` as soon as they appear).
//!   macOS / Windows: a recursive stream on the root of the worktree (which contains `.git`), plus a folder stream
//!   of the repository located outside the worktree; what is not in the table is thrown into the classification.
//! - **Worktree** (Linux): a non-recursive watch per folder not ignored, placed **after** the first screen (as soon as
//!   the graph index has published its first page, at most [`WatchConfig::worktree_defer`] = 1 s), in the background
//!   task; the ignored folders are neither monitored nor searched.
//!   macOS / Windows: Events under an ignored path are thrown by the same exclusion stack.
//!   A tracked path (index) is never ignored; the stack is rebuilt on `.gitignore`, `info/exclude` and config changes.
//! - **Gitmini writing**: Kinds observed during `repo.write_active` leave in `repo.pending_kinds`
//!   (seen only once by `WriteGuard::finish`); "Echos" arrived after the end of a script (file
//!   unmodified since, already announced Kinds) are discarded (`RepoHandle::is_write_echo`); an external change
//!   done right after, more recent than writing, is never ruled out.
//!
//! **Limited inotify**: `RepoHandle::set_watch_degraded` (readable by `repo_watch_degraded`, taken by
//!   `StatusSnapshot.watcherDegraded`) and a `repo:changed` with all Kinds for the front to reread the status.
//!   **Racin disappeared**: `repo.missing = true` and then all the Kinds.
use std::collections::{BTreeSet, HashSet};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use gix::bstr::{BStr, BString, ByteSlice};
use notify::event::{CreateKind, ModifyKind, RemoveKind};
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use tokio::sync::{mpsc as tmpsc, watch as twatch};

use crate::events::{ChangeKindEv, MAX_CHANGED_PATHS};
use crate::state::{RepoHandle, lock_or_recover, read_or_recover};

pub type KindSet = BTreeSet<ChangeKindEv>;

/// One watch per worktree folder (Linux and other platforms without native recursive stream).
pub const PER_DIR_WATCHES: bool = cfg!(not(any(target_os = "macos", windows)));

fn all_kinds() -> KindSet {
    ChangeKindEv::ALL.into_iter().collect()
}

/// `rel` (relative to the workdir) in contract form, `/` separators; `None` if it is not UTF-8.
pub fn rel_path_string(rel: &Path) -> Option<String> {
    let parts: Option<Vec<&str>> = rel.components().map(|c| c.as_os_str().to_str()).collect();
    Some(parts?.join("/"))
}

// ── Configuration

#[derive(Debug, Clone)]
pub struct WatchConfig {
    /// Calme requis en fin de rafale (150 ms).
    pub quiet: Duration,
    /// Maximum time between the first event of a gust and the broadcast (1 s).
    pub max_wait: Duration,
    /// Sets worktree watches (`per_dir` mode) "after the first screen": we expect the index of the
    /// the first page (`GraphIndex.epoch > 0`, so that the first `log_page` could be
    /// (Reply: 1 s) `Duration::ZERO`: without delay.
    pub worktree_defer: Duration,
    /// A non-recursive watch per folder of the worktree (Linux), rather than a recursive stream on the root.
    /// Default: [`PER_DIR_WATCHES`]; tests force `true` to operate this mode on all platforms.
    pub per_dir: bool,
}

impl Default for WatchConfig {
    fn default() -> Self {
        Self {
            quiet: Duration::from_millis(150),
            max_wait: Duration::from_secs(1),
            worktree_defer: Duration::from_secs(1),
            per_dir: PER_DIR_WATCHES,
        }
    }
}

impl WatchConfig {
    /// Default values; in built e2e, `GITMINI_WATCH_DEBOUNCE_MS` replaces the 150 ms of calm.
    pub fn from_env(e2e: bool) -> Self {
        Self::with_debounce_override(
            e2e,
            std::env::var("GITMINI_WATCH_DEBOUNCE_MS").ok().as_deref(),
        )
    }

    /// Like [`WatchConfig::from_env`] with the value of `GITMINI_WATCH_DEBOUNCE_MS` provided (ignored out e2e).
    pub fn with_debounce_override(e2e: bool, millis: Option<&str>) -> Self {
        let mut cfg = Self::default();
        if let (true, Some(ms)) = (e2e, millis.and_then(|v| v.trim().parse::<u64>().ok())) {
            cfg.quiet = Duration::from_millis(ms);
            cfg.max_wait = cfg.max_wait.max(cfg.quiet);
        }
        cfg
    }
}

// ── Classification (table de , fonction pure)

/// The three roots of an open repository (canonical paths).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layout {
    pub workdir: PathBuf,
    pub git_dir: PathBuf,
    pub common_dir: PathBuf,
}

impl Layout {
    pub fn of(h: &RepoHandle) -> Self {
        Self {
            workdir: h.workdir.clone(),
            git_dir: h.git_dir.clone(),
            common_dir: h.common_dir.clone(),
        }
    }

    /// Related worktree: `<git_dir>` and `<common_dir>`
    pub fn is_linked(&self) -> bool {
        self.git_dir != self.common_dir
    }
}

/// Result of the classification of an absolute path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Class {
    /// Does not produce any event (`objects/**`, `logs/**` out of stash, `*.lock`, `FETCH_HEAD`, `ORIG_HEAD`...).
    Ignored,
    /// Internal git file, with its Kinds.
    Kinds(KindSet),
    /// worktree file (workdir path): `worktree` if not ignored by `.gitignore`.
    Worktree(PathBuf),
}

fn names(rel: &Path) -> Vec<&str> {
    rel.components()
        .map(|c| c.as_os_str().to_str().unwrap_or("\u{fffd}"))
        .collect()
}

fn is_lock(rel: &Path) -> bool {
    rel.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.ends_with(".lock"))
}

fn kinds(list: &[ChangeKindEv]) -> KindSet {
    list.iter().copied().collect()
}

/// Table lines that relate to `<git_dir>` (clean to worktree); `rel` is related to `<git_dir>`.
pub fn git_dir_kinds(rel: &Path) -> KindSet {
    use ChangeKindEv::{Head, Index, Refs};
    if is_lock(rel) {
        return KindSet::new();
    }
    match names(rel).as_slice() {
        ["HEAD"] => kinds(&[Head, Refs]),
        ["index"] => kinds(&[Index]),
        ["MERGE_HEAD"] | ["CHERRY_PICK_HEAD"] | ["REVERT_HEAD"] => kinds(&[Head, Index]),
        ["rebase-merge", ..] | ["rebase-apply", ..] | ["sequencer", ..] => kinds(&[Head, Index]),
        // `git worktree lock` / `move` on the worktree that is open: its own line in the list changes.
        ["locked"] | ["gitdir"] => kinds(&[Refs]),
        _ => KindSet::new(),
    }
}

/// Table lines that relate to `<common_dir>` (shared); `rel` is related to `<common_dir>`.
pub fn common_dir_kinds(rel: &Path) -> KindSet {
    use ChangeKindEv::{Refs, Stash};
    if is_lock(rel) {
        return KindSet::new();
    }
    match names(rel).as_slice() {
        ["packed-refs"] => kinds(&[Refs]),
        ["refs", "stash"] | ["logs", "refs", "stash"] => kinds(&[Stash]),
        ["refs", _, ..] => kinds(&[Refs]),
        // The other worktrees (`worktree_list`): one appears or goes (`worktrees/<id>`), is locked or moved, or checks
        // another branch out (its `HEAD`; the main worktree's is `<common_dir>/HEAD`). Their index and operation
        // files are not ours. Reported as `refs`: what the list changes is which branch is checked out where.
        ["HEAD"] | ["worktrees"] | ["worktrees", _] => kinds(&[Refs]),
        ["worktrees", _, "HEAD" | "locked" | "gitdir"] => kinds(&[Refs]),
        // An operation starting or ending there (the list flags it): its marker file or folder, not what is inside.
        [
            "worktrees",
            _,
            "MERGE_HEAD" | "CHERRY_PICK_HEAD" | "REVERT_HEAD" | "rebase-merge" | "rebase-apply"
            | "sequencer",
        ] => kinds(&[Refs]),
        _ => KindSet::new(),
    }
}

fn kinds_or_ignored(k: KindSet) -> Class {
    if k.is_empty() {
        Class::Ignored
    } else {
        Class::Kinds(k)
    }
}

/// Classifies an absolute path according to the order table counts: `<git_dir>` (which, in a related worktree,
/// is under `<common_dir>`), then `<common_dir>`, then the worktree. A `.git` component (repository embedded, file
/// `.git` of a related worktree) excludes the path.
pub fn classify(layout: &Layout, path: &Path) -> Class {
    if let Ok(rel) = path.strip_prefix(&layout.git_dir) {
        let mut k = git_dir_kinds(rel);
        if !layout.is_linked() {
            k.extend(common_dir_kinds(rel));
        }
        return kinds_or_ignored(k);
    }
    if let Ok(rel) = path.strip_prefix(&layout.common_dir) {
        return kinds_or_ignored(common_dir_kinds(rel));
    }
    if let Ok(rel) = path.strip_prefix(&layout.workdir) {
        if rel.as_os_str().is_empty() || rel.components().any(|c| c.as_os_str() == ".git") {
            return Class::Ignored;
        }
        return Class::Worktree(rel.to_path_buf());
    }
    Class::Ignored
}

/// A repository file that feeds the exclusion stack besides the `.gitignore` files of the worktree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IgnoreSource {
    /// `<common_dir>/info/exclude` (or the `info/` folder itself).
    Exclude,
    /// `<common_dir>/config` or `<git_dir>/config.worktree` (`core.excludesFile`).
    Config,
}

/// Which exclusion source `path` is, if any (classified [`Class::Ignored`] by [`classify`], yet it changes
/// which worktree files are ignored).
pub fn ignore_source(layout: &Layout, path: &Path) -> Option<IgnoreSource> {
    if let Ok(rel) = path.strip_prefix(&layout.common_dir) {
        match names(rel).as_slice() {
            ["info"] | ["info", "exclude"] => return Some(IgnoreSource::Exclude),
            ["config"] => return Some(IgnoreSource::Config),
            _ => {}
        }
    }
    if path.strip_prefix(&layout.git_dir).ok() == Some(Path::new("config.worktree")) {
        return Some(IgnoreSource::Config);
    }
    None
}

// ── Debounce

/// Message from the classification thread to the bust task.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Raw {
    /// Kinds observed (all Kinds for an overflow); a `worktree` here has unknown paths.
    Kinds(KindSet),
    /// Kinds observed, whose `worktree` part only concerns these paths (relative to the workdir, `/`).
    Changes(KindSet, Vec<String>),
    /// The root of the repository has disappeared.
    RootGone,
}

/// Lot issued at the end of a bust window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Flush {
    pub kinds: KindSet,
    pub root_gone: bool,
    /// Worktree paths of the window; `None`: unknown (a `worktree` without paths, or more than
    /// [`MAX_CHANGED_PATHS`]).
    pub paths: Option<BTreeSet<String>>,
}

/// Debunk of: emission after `quiet` calm, and at most `max_wait` after the first event of the
/// gust (not more than one batch per `max_wait` The windows of a window are merged.
/// on the tokio clock (`tokio::time::pause` in test). Ends when the transmitter is closed, without last batch.
pub async fn run_debounce<F, Fut>(
    mut rx: tmpsc::UnboundedReceiver<Raw>,
    cfg: WatchConfig,
    mut flush: F,
) where
    F: FnMut(Flush) -> Fut,
    Fut: Future<Output = ()>,
{
    use tokio::time::{Instant, sleep_until};
    let mut acc = KindSet::new();
    let mut paths: Option<BTreeSet<String>> = Some(BTreeSet::new());
    let mut root_gone = false;
    let mut first: Option<Instant> = None;
    let mut last = Instant::now();
    loop {
        let deadline = first.map(|f| (last + cfg.quiet).min(f + cfg.max_wait));
        tokio::select! {
            biased;
            _ = sleep_until(deadline.unwrap_or_else(Instant::now)), if deadline.is_some() => {
                let batch = Flush {
                    kinds: std::mem::take(&mut acc),
                    root_gone: std::mem::take(&mut root_gone),
                    paths: paths.replace(BTreeSet::new()),
                };
                first = None;
                flush(batch).await;
            }
            msg = rx.recv() => {
                let Some(raw) = msg else { break };
                let now = Instant::now();
                first.get_or_insert(now);
                last = now;
                match raw {
                    Raw::Kinds(k) => {
                        if k.contains(&ChangeKindEv::Worktree) {
                            paths = None;
                        }
                        acc.extend(k);
                    }
                    Raw::Changes(k, p) => {
                        if let Some(set) = paths.as_mut() {
                            set.extend(p);
                            if set.len() > MAX_CHANGED_PATHS {
                                paths = None;
                            }
                        }
                        acc.extend(k);
                    }
                    Raw::RootGone => {
                        root_gone = true;
                        paths = None;
                        acc.extend(all_kinds());
                    }
                }
            }
        }
    }
}

// ── Pile d'exclusion (.gitignore, info/exclude, core.excludesFile) ───

/// Paths of the index (`/`-separated): tracked files and every parent folder of one.
#[derive(Debug, Default)]
struct Tracked {
    files: HashSet<BString>,
    dirs: HashSet<BString>,
}

impl Tracked {
    fn read(repo: &gix::Repository) -> Self {
        let mut tracked = Self::default();
        // read from disk each time (not the shared snapshot, refreshed by mtime only): called on change only
        let index = match repo.open_index() {
            Ok(index) => index,
            Err(e) => {
                // no index yet (empty repository), or unreadable: nothing is tracked
                tracing::debug!("watcher: index not read, nothing counted as tracked: {e}");
                return tracked;
            }
        };
        for entry in index.entries() {
            let path = entry.path(&index);
            let mut end = path.len();
            while let Some(slash) = path[..end].rfind_byte(b'/') {
                if !tracked.dirs.insert(path[..slash].into()) {
                    break; // its parents are already in
                }
                end = slash;
            }
            tracked.files.insert(path.to_owned());
        }
        tracked
    }

    fn contains(&self, rel: &Path) -> bool {
        // A path that has no byte form cannot have been recorded from the index either.
        let Ok(rel) = gix::path::into_bstr(rel) else {
            return false;
        };
        let rel = gix::path::to_unix_separators_on_windows(rel);
        let rel: &BStr = rel.as_ref();
        self.files.contains(rel) || self.dirs.contains(rel)
    }
}

/// gix exclusion battery of worktree, rebuilt when a `.gitignore`, `info/exclude` or the config changes.
/// A tracked path (or a parent folder of one) is never excluded, as for Git: `.gitignore` only applies to
/// untracked files.
pub struct IgnoreChecker {
    repo: gix::Repository,
    stack: Option<gix::worktree::Stack>,
    /// Read from the index on demand, dropped on each index change.
    tracked: Option<Tracked>,
}

impl IgnoreChecker {
    pub fn new(repo: gix::Repository) -> Self {
        Self {
            repo,
            stack: None,
            tracked: None,
        }
    }

    /// To call when a `.gitignore` or `info/exclude` has changed: the stack is rebuilt at the next request.
    pub fn invalidate(&mut self) {
        self.stack = None;
    }

    /// To call when the repository config has changed (`core.excludesFile`): config reread from disk, stack
    /// rebuilt at the next request.
    pub fn reload_config(&mut self) {
        if let Err(e) = self.repo.reload() {
            tracing::warn!("watcher: reloading Git configuration: {e}");
        }
        self.stack = None;
    }

    /// To call when the index has changed: the tracked paths are reread at the next request.
    pub fn invalidate_tracked(&mut self) {
        self.tracked = None;
    }

    /// Rereads the tracked paths now; `true` if a folder became the parent of a tracked file (an ignored
    /// folder may then need its watch).
    pub fn refresh_tracked(&mut self) -> bool {
        let fresh = Tracked::read(&self.repo);
        let gained = self
            .tracked
            .as_ref()
            .is_none_or(|old| fresh.dirs.iter().any(|d| !old.dirs.contains(d)));
        self.tracked = Some(fresh);
        gained
    }

    fn is_tracked(&mut self, rel: &Path) -> bool {
        self.tracked
            .get_or_insert_with(|| Tracked::read(&self.repo))
            .contains(rel)
    }

    /// Build the battery as needed; `false` if gix cannot provide it.
    fn ensure_stack(&mut self) -> bool {
        if self.stack.is_none() {
            let index = gix::index::State::new(self.repo.object_hash());
            self.stack = self
                .repo
                .excludes(
                    &index,
                    None,
                    gix::worktree::stack::state::ignore::Source::WorktreeThenIdMappingIfNotSkipped,
                )
                .ok()
                .map(|built| built.detach());
        }
        self.stack.is_some()
    }

    /// `rel` (related to workdir) is excluded, either he or one of his parent soldiers? A tracked path, or a
    /// folder holding one, never is. Without usable stack, Nothing is excluded.
    pub fn is_ignored(&mut self, rel: &Path, is_dir: bool) -> bool {
        if self.is_tracked(rel) {
            return false;
        }
        let mode = if is_dir {
            Some(gix::index::entry::Mode::DIR)
        } else {
            None
        };
        if !self.ensure_stack() {
            return false;
        }
        let Some(stack) = self.stack.as_mut() else {
            return false;
        };
        match stack.at_path(rel, mode, &self.repo) {
            Ok(platform) => platform.is_excluded(),
            Err(_) => false,
        }
    }
}

// - - Route of worktree (watches per file)
/// Issue d'un parcours de pose de watches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WalkOutcome {
    Complete,
    /// System watch limit (`inotify max_user_watches`): gradient mode.
    LimitReached,
}

/// Run `start_rel` (related to workdir; empty = root) without entering into `.git` or an ignored folder,
/// and calls `add` for each folder not ignored that is not already in `watched`. Symbolic links do not
/// pure compared to the surveillance system: testable on all platforms.
pub fn walk_worktree(
    workdir: &Path,
    start_rel: &Path,
    ignore: &mut IgnoreChecker,
    watched: &mut BTreeSet<PathBuf>,
    add: &mut dyn FnMut(&Path) -> notify::Result<()>,
) -> WalkOutcome {
    let mut pending = vec![start_rel.to_path_buf()];
    while let Some(rel) = pending.pop() {
        let dir = workdir.join(&rel);
        if !rel.as_os_str().is_empty() && ignore.is_ignored(&rel, true) {
            continue;
        }
        if !watched.contains(&dir) {
            match add(&dir) {
                Ok(()) => {
                    watched.insert(dir.clone());
                }
                Err(e) if matches!(e.kind, notify::ErrorKind::MaxFilesWatch) => {
                    return WalkOutcome::LimitReached;
                }
                // missing file entre-temps, insufficient rights...: we move to the next one
                Err(_) => continue,
            }
        }
        push_subdirs(&dir, &rel, &mut pending);
    }
    WalkOutcome::Complete
}

/// Queues the sub-folders of `dir` (`rel`: its path relative to the workdir) except `.git`.
fn push_subdirs(dir: &Path, rel: &Path, pending: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    pending.extend(
        entries
            .flatten()
            .filter(|entry| entry.file_type().is_ok_and(|t| t.is_dir()))
            .map(|entry| entry.file_name())
            .filter(|name| name != ".git")
            .map(|name| rel.join(name)),
    );
}

// ── Thread de classification

enum Msg {
    Event(notify::Result<Event>),
    Stop,
}

/// Survey period of the graph index while waiting for the first screen.
const GRAPH_POLL: Duration = Duration::from_millis(25);

struct Worker {
    layout: Layout,
    handle: Weak<RepoHandle>,
    out: tmpsc::UnboundedSender<Raw>,
    ignore: IgnoreChecker,
    watcher: RecommendedWatcher,
    watched: Arc<Mutex<BTreeSet<PathBuf>>>,
    /// Watches per folder (see [`WatchConfig::per_dir`]).
    per_dir: bool,
    /// Timeline for next (re)installs worktree watches (`per_dir` mode only).
    walk_due: Option<Instant>,
    /// Initial lay pending from the first page of the graph, up to this deadline at most (mode `per_dir`).
    graph_wait_until: Option<Instant>,
}

/// Kinds (and worktree paths) that the paths of one system event add up to.
struct EventFold {
    /// The repository, to tell the echoes of a gitmini writing apart (`None`: closed).
    handle: Option<Arc<RepoHandle>>,
    found: KindSet,
    /// Worktree paths behind `found`'s `worktree` (`None` as soon as one is not UTF-8).
    paths: Option<BTreeSet<String>>,
}

impl EventFold {
    fn new(handle: Option<Arc<RepoHandle>>) -> Self {
        Self {
            handle,
            found: KindSet::new(),
            paths: Some(BTreeSet::new()),
        }
    }

    fn is_echo(&self, path: &Path, kinds: &KindSet) -> bool {
        self.handle
            .as_ref()
            .is_some_and(|h| h.is_write_echo(path, kinds))
    }

    /// Adds `kinds` reported for `path`, unless they are the echo of a gitmini writing.
    fn add(&mut self, path: &Path, kinds: KindSet) {
        if !self.is_echo(path, &kinds) {
            self.found.extend(kinds);
        }
    }

    /// Adds a `worktree` change at `rel` (relative to the workdir), unless it is an echo.
    fn add_worktree(&mut self, path: &Path, rel: &Path) {
        let worktree = kinds(&[ChangeKindEv::Worktree]);
        if self.is_echo(path, &worktree) {
            return;
        }
        self.found.extend(worktree);
        match (self.paths.as_mut(), rel_path_string(rel)) {
            (Some(set), Some(p)) => {
                set.insert(p);
            }
            _ => self.paths = None,
        }
    }
}

impl Worker {
    /// The watches of the worktree are laid: `RepoHandle::wait_watch_ready` makes the hand.
    fn mark_ready(&self) {
        if let Some(h) = self.handle.upgrade() {
            h.watch_ready.send_replace(true);
        }
    }

    fn set_degraded(&self) {
        if let Some(h) = self.handle.upgrade() {
            h.set_watch_degraded();
        }
    }

    fn degraded(&self) -> bool {
        self.handle
            .upgrade()
            .is_some_and(|h| h.repo_watch_degraded())
    }

    /// Sends Kinds to the Debunce, after the writing buffer and the drag event filter.
    fn send_kinds(&self, mut kinds: KindSet) {
        if kinds.is_empty() {
            return;
        }
        if let Some(h) = self.handle.upgrade()
            && !h.absorb_watch_kinds(&mut kinds)
        {
            return;
        }
        let _ = self.out.send(Raw::Kinds(kinds));
    }

    /// Like [`Self::send_kinds`], with the worktree paths behind a `worktree` kind (`None`: unknown).
    fn send_changes(&self, mut kinds: KindSet, paths: Option<BTreeSet<String>>) {
        let Some(paths) = paths else {
            return self.send_kinds(kinds);
        };
        if kinds.is_empty() {
            return;
        }
        if let Some(h) = self.handle.upgrade()
            && !h.absorb_watch_kinds(&mut kinds)
        {
            return;
        }
        let _ = self
            .out
            .send(Raw::Changes(kinds, paths.into_iter().collect()));
    }

    fn root_gone(&self) {
        if let Some(h) = self.handle.upgrade() {
            h.missing.store(true, Ordering::SeqCst);
        }
        let _ = self.out.send(Raw::RootGone);
    }

    /// Sets the worktree folder watches from `start_rel` (Linux).
    fn walk(&mut self, start_rel: &Path) {
        if !self.per_dir || self.degraded() {
            return;
        }
        let mut watched = lock_or_recover(&self.watched);
        let workdir = self.layout.workdir.clone();
        let watcher = &mut self.watcher;
        let outcome = walk_worktree(
            &workdir,
            start_rel,
            &mut self.ignore,
            &mut watched,
            &mut |dir| watcher.watch(dir, RecursiveMode::NonRecursive),
        );
        drop(watched);
        if outcome == WalkOutcome::LimitReached {
            tracing::warn!("system watch limit reached: worktree monitored in degraded mode");
            self.set_degraded();
        }
    }

    fn schedule_walk(&mut self, delay: Duration) {
        // While the first screen is awaited, the initial complete course covers what this event would add:
        // an early course would lay the watches before the graph index has published its first page.
        if self.per_dir && self.walk_due.is_none() && self.graph_wait_until.is_none() {
            self.walk_due = Some(Instant::now() + delay);
        }
    }

    fn forget_subtree(&self, dir: &Path) {
        lock_or_recover(&self.watched).retain(|p| !p.starts_with(dir));
    }

    fn on_error(&mut self, err: notify::Error) {
        match err.kind {
            notify::ErrorKind::MaxFilesWatch => self.set_degraded(),
            notify::ErrorKind::PathNotFound | notify::ErrorKind::WatchNotFound => {}
            // Loss of unknown information: we refresh everything.
            _ => {
                tracing::debug!("watcher error: {err}");
                self.send_kinds(all_kinds());
            }
        }
    }

    fn on_event(&mut self, res: notify::Result<Event>) {
        let ev = match res {
            Ok(ev) => ev,
            Err(e) => return self.on_error(e),
        };
        if ev.need_rescan() {
            self.send_kinds(all_kinds());
            self.schedule_walk(Duration::ZERO);
            return;
        }
        if matches!(ev.kind, EventKind::Access(_) | EventKind::Other) {
            return;
        }
        let removal = matches!(
            ev.kind,
            EventKind::Remove(_) | EventKind::Modify(ModifyKind::Name(_))
        );
        let mut fold = EventFold::new(self.handle.upgrade());
        for path in &ev.paths {
            if removal && self.root_removed(path) {
                return self.root_gone();
            }
            self.fold_path(path, &ev.kind, &mut fold);
        }
        self.send_changes(fold.found, fold.paths);
    }

    /// `path` is the worktree or `<git_dir>` root, and it no longer exists.
    fn root_removed(&self, path: &Path) -> bool {
        (*path == self.layout.workdir || *path == self.layout.git_dir) && !path.exists()
    }

    /// Reacts to one path of a system event (watches, exclusion stack...) and adds what it reports to `fold`.
    fn fold_path(&mut self, path: &Path, kind: &EventKind, fold: &mut EventFold) {
        if let Some(source) = ignore_source(&self.layout, path) {
            // the set of ignored files may change: the status is reread
            self.on_ignore_source(path, source, kind);
            fold.add(path, kinds(&[ChangeKindEv::Worktree]));
            return;
        }
        match classify(&self.layout, path) {
            Class::Ignored => {}
            Class::Kinds(k) => {
                if *path == self.layout.git_dir.join("index") {
                    self.on_index_changed();
                }
                self.on_git_path(path, kind);
                self.on_worktrees_path(path, kind);
                fold.add(path, k);
            }
            Class::Worktree(rel) => {
                if self.on_worktree_path(path, &rel, kind) {
                    fold.add_worktree(path, &rel);
                }
            }
        }
    }

    /// `info/exclude` or the config changed: exclusion stack rebuilt, watches re-laid (a folder may no
    /// longer be ignored). A created `info/` folder is monitored (Linux).
    fn on_ignore_source(&mut self, path: &Path, source: IgnoreSource, kind: &EventKind) {
        match source {
            IgnoreSource::Exclude => self.ignore.invalidate(),
            IgnoreSource::Config => self.ignore.reload_config(),
        }
        self.schedule_walk(Duration::from_millis(200));
        if self.per_dir
            && matches!(
                kind,
                EventKind::Create(_) | EventKind::Modify(ModifyKind::Name(_))
            )
            && *path == self.layout.common_dir.join("info")
            && path.is_dir()
        {
            let _ = self.watcher.watch(path, RecursiveMode::NonRecursive);
        }
    }

    /// The index changed: tracked paths reread (lazily, except in `per_dir` mode where a folder that became
    /// the parent of a tracked file, even an ignored one, must receive its watch).
    fn on_index_changed(&mut self) {
        if !self.per_dir {
            self.ignore.invalidate_tracked();
        } else if self.ignore.refresh_tracked() {
            self.schedule_walk(Duration::from_millis(200));
        }
    }

    /// Operation folders appeared in `<git_dir>`: monitored as soon as they appeared (Linux).
    fn on_git_path(&mut self, path: &Path, kind: &EventKind) {
        if !self.per_dir
            || !matches!(
                kind,
                EventKind::Create(_) | EventKind::Modify(ModifyKind::Name(_))
            )
        {
            return;
        }
        let Ok(rel) = path.strip_prefix(&self.layout.git_dir) else {
            return;
        };
        let mut comps = rel.components();
        let (Some(first), None) = (comps.next(), comps.next()) else {
            return;
        };
        if matches!(
            first.as_os_str().to_str(),
            Some("rebase-merge" | "rebase-apply" | "sequencer")
        ) && path.is_dir()
        {
            let _ = self.watcher.watch(path, RecursiveMode::NonRecursive);
        }
    }

    /// A linked worktree appeared under `<common_dir>/worktrees/` (or the folder itself did): its admin folder is
    /// monitored as soon as it exists (Linux), then listed again once the watch is set so none slips by.
    fn on_worktrees_path(&mut self, path: &Path, kind: &EventKind) {
        if !self.per_dir
            || !matches!(
                kind,
                EventKind::Create(_) | EventKind::Modify(ModifyKind::Name(_))
            )
        {
            return;
        }
        let root = self.layout.common_dir.join("worktrees");
        if path == root && path.is_dir() {
            let _ = self.watcher.watch(path, RecursiveMode::NonRecursive);
            for dir in worktree_admin_dirs(path) {
                let _ = self.watcher.watch(&dir, RecursiveMode::NonRecursive);
            }
        } else if path.parent() == Some(root.as_path()) && path.is_dir() {
            let _ = self.watcher.watch(path, RecursiveMode::NonRecursive);
        }
    }

    /// Returns `true` if the event counts as a change in the worktree (path not ignored).
    fn on_worktree_path(&mut self, path: &Path, rel: &Path, kind: &EventKind) -> bool {
        let is_dir = match kind {
            EventKind::Create(CreateKind::Folder) | EventKind::Remove(RemoveKind::Folder) => true,
            EventKind::Create(CreateKind::File) | EventKind::Remove(RemoveKind::File) => false,
            // ReadDirectoryChangesW reports deletions as Remove(Any); after a
            // removal metadata no longer exists, but our watch set knows folders.
            _ => {
                lock_or_recover(&self.watched).contains(path)
                    || std::fs::symlink_metadata(path).is_ok_and(|m| m.is_dir())
            }
        };
        if self.ignore.is_ignored(rel, is_dir) {
            return false;
        }
        if rel.file_name().is_some_and(|n| n == ".gitignore") {
            self.ignore.invalidate();
            self.schedule_walk(Duration::from_millis(200));
        }
        if self.per_dir && is_dir {
            match kind {
                EventKind::Remove(_) => self.forget_subtree(path),
                _ if !lock_or_recover(&self.watched).contains(path) => {
                    self.walk(rel);
                }
                _ => {}
            }
        }
        true
    }

    /// An event treatment panic must never kill the watcher: it is logged, and
    /// As we don't know what was missed, all the kids are refreshed.
    fn guarded(&mut self, f: impl FnOnce(&mut Self)) {
        if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(self))).is_err() {
            tracing::error!("watcher: panic when treating an event (ignored)");
            self.send_kinds(all_kinds());
        }
    }

    /// The graph index has published its first page (or the repository no longer exists: no need to wait).
    fn graph_ready(&self) -> bool {
        self.handle
            .upgrade()
            .is_none_or(|h| read_or_recover(&h.graph).epoch > 0)
    }

    /// Initial installation: as soon as the first screen is served, or at the latest at the deadline of the wait.
    fn start_walk_when_graph_ready(&mut self) {
        if let Some(deadline) = self.graph_wait_until
            && (Instant::now() >= deadline || self.graph_ready())
        {
            self.graph_wait_until = None;
            self.walk_due = Some(Instant::now());
        }
    }

    /// How long the thread may wait for a message before it has something to do; `None`: as long as it takes.
    fn next_wait(&self) -> Option<Duration> {
        match (self.walk_due, self.graph_wait_until) {
            (Some(due), _) => Some(due.saturating_duration_since(Instant::now())),
            (None, Some(deadline)) => Some(
                deadline
                    .saturating_duration_since(Instant::now())
                    .min(GRAPH_POLL),
            ),
            (None, None) => None,
        }
    }

    /// A wait ran out: lays the worktree watches if their time has come.
    fn run_walk_if_due(&mut self) {
        if self.walk_due.is_some_and(|due| Instant::now() >= due) {
            self.walk_due = None;
            self.graph_wait_until = None; // the complete course covers the initial laying
            self.guarded(|w| w.walk(Path::new("")));
            self.mark_ready();
        }
    }

    fn run(mut self, rx: Receiver<Msg>) {
        loop {
            self.start_walk_when_graph_ready();
            let msg = match self.next_wait() {
                Some(wait) => match rx.recv_timeout(wait) {
                    Ok(msg) => msg,
                    Err(RecvTimeoutError::Timeout) => {
                        self.run_walk_if_due();
                        continue;
                    }
                    Err(RecvTimeoutError::Disconnected) => break,
                },
                None => match rx.recv() {
                    Ok(msg) => msg,
                    Err(_) => break,
                },
            };
            match msg {
                Msg::Event(res) => self.guarded(|w| w.on_event(res)),
                Msg::Stop => break,
            }
        }
    }
}

// "Handle and start-up
/// watcher handle of a repository. Drop = watcher shutdown (threads and system stream released).
pub struct WatchHandle {
    stop: Arc<AtomicBool>,
    tx: Sender<Msg>,
    ready: twatch::Receiver<bool>,
    watched: Arc<Mutex<BTreeSet<PathBuf>>>,
    task: Option<tokio::task::JoinHandle<()>>,
}

impl WatchHandle {
    /// The watches of the worktree are set (still true out of `per_dir` mode).
    pub fn is_ready(&self) -> bool {
        *self.ready.borrow()
    }

    /// Wait until the worktree watches are finished (tests: no waiting time).
    pub async fn wait_ready(&self) {
        let mut rx = self.ready.clone();
        let _ = rx.wait_for(|ready| *ready).await;
    }

    /// worktree folders that carry a watch (`per_dir` mode); empty elsewhere (single recursive stream).
    pub fn watched_dirs(&self) -> Vec<PathBuf> {
        lock_or_recover(&self.watched).iter().cloned().collect()
    }

    /// Injects an event as if it came from the OS (tests: simulated overflow...).
    pub fn inject(&self, event: Event) {
        let _ = self.tx.send(Msg::Event(Ok(event)));
    }

    /// Injects an error of the monitoring system (tests: `MaxFilesWatch` → gradient mode).
    pub fn inject_error(&self, error: notify::Error) {
        let _ = self.tx.send(Msg::Event(Err(error)));
    }

    /// Simulates an overflow of the OS's event line: `repo:changed` with all Kinds.
    pub fn simulate_overflow(&self) {
        self.inject(Event::new(EventKind::Other).set_flag(notify::event::Flag::Rescan));
    }
}

impl Drop for WatchHandle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = self.tx.send(Msg::Stop);
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

impl RepoHandle {
    /// Waits for the watcher to be started **and** until the watches of the worktree are set (starting is a
    /// background task launched by `repo_open`, after the first screen). Also give back hand if the repository is
    /// closed or if the watcher could not be created. Tests call it before changing the repository from the outside.
    pub async fn wait_watch_ready(&self) {
        let mut rx = self.watch_ready.subscribe();
        let _ = rx.wait_for(|ready| *ready).await;
    }

    /// Individually monitored worktree folders (see [`WatchHandle::watched_dirs`]).
    pub fn watched_dirs(&self) -> Vec<PathBuf> {
        lock_or_recover(&self.watcher)
            .as_ref()
            .map_or_else(Vec::new, WatchHandle::watched_dirs)
    }

    /// Injects a simulated system event into the watcher of this repository (tests).
    pub fn inject_watch_event(&self, event: Event) {
        if let Some(w) = lock_or_recover(&self.watcher).as_ref() {
            w.inject(event);
        }
    }

    /// Injects an error of the monitoring system into the watcher of this repository (tests).
    pub fn inject_watch_error(&self, error: notify::Error) {
        if let Some(w) = lock_or_recover(&self.watcher).as_ref() {
            w.inject_error(error);
        }
    }

    /// Simulates an overflow of the system event queue (tests).
    pub fn simulate_watch_overflow(&self) {
        if let Some(w) = lock_or_recover(&self.watcher).as_ref() {
            w.simulate_overflow();
        }
    }
}

/// Folders monitored ex officio (MacOS/Windows recursive streams): the worktree plus each folder of the repository
/// that's not under.
fn recursive_roots(layout: &Layout) -> Vec<PathBuf> {
    let mut roots = vec![layout.workdir.clone()];
    for dir in [&layout.common_dir, &layout.git_dir] {
        if !roots.iter().any(|r| dir.starts_with(r)) {
            roots.push(dir.clone());
        }
    }
    roots
}

/// `<common_dir>/worktrees/<id>` folders.
fn worktree_admin_dirs(worktrees: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(worktrees)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect()
}

/// Sets the watches of the repository itself (immediately: a few calls, no tree path).
/// limit goes into gradient mode; others are ignored (dossier absent: `logs/` of a new resistory).
fn install_core(
    watcher: &mut RecommendedWatcher,
    layout: &Layout,
    per_dir: bool,
    degraded: &mut bool,
) {
    let mut watch = |dir: &Path, mode: RecursiveMode| {
        if let Err(e) = watcher.watch(dir, mode)
            && matches!(e.kind, notify::ErrorKind::MaxFilesWatch)
        {
            *degraded = true;
        }
    };
    if !per_dir {
        for root in recursive_roots(layout) {
            watch(&root, RecursiveMode::Recursive);
        }
        return;
    }
    watch(&layout.git_dir, RecursiveMode::NonRecursive);
    if layout.is_linked() {
        watch(&layout.common_dir, RecursiveMode::NonRecursive);
    }
    watch(&layout.common_dir.join("refs"), RecursiveMode::Recursive);
    watch(&layout.common_dir.join("logs"), RecursiveMode::NonRecursive);
    watch(
        &layout.common_dir.join("logs/refs"),
        RecursiveMode::NonRecursive,
    );
    watch(&layout.common_dir.join("info"), RecursiveMode::NonRecursive);
    // Each linked worktree has a folder here whose `HEAD`, `locked` and `gitdir` the list shows.
    let worktrees = layout.common_dir.join("worktrees");
    if worktrees.is_dir() {
        watch(&worktrees, RecursiveMode::NonRecursive);
        for dir in worktree_admin_dirs(&worktrees) {
            watch(&dir, RecursiveMode::NonRecursive);
        }
    }
    for dir in ["rebase-merge", "rebase-apply", "sequencer"] {
        let path = layout.git_dir.join(dir);
        if path.is_dir() {
            watch(&path, RecursiveMode::NonRecursive);
        }
    }
}

/// Starts the watcher of an open repository and stores it in `handle.watcher` (it replaces, therefore, the previous
/// one). Blocking (system flow creation: ~130 ms under macOS): to call from `spawn_blocking`, in a context
/// tokio. Never fail: if the system watcher is impossible to create, the repository will go down
/// (`RepoHandle::repo_watch_degraded`). `RepoHandle::wait_watch_ready` makes the hand once the watcher is tidy and
/// its worktree watches placed.
pub fn start(handle: &Arc<RepoHandle>, cfg: WatchConfig) {
    let layout = Layout::of(handle);
    let (msg_tx, msg_rx) = std::sync::mpsc::channel::<Msg>();
    let (raw_tx, raw_rx) = tmpsc::unbounded_channel::<Raw>();
    handle.watch_ready.send_replace(false);
    let ready_rx = handle.watch_ready.subscribe();
    let stop = Arc::new(AtomicBool::new(false));
    let watched = Arc::new(Mutex::new(BTreeSet::new()));

    // 1. the system flow and the watches of the repository itself (immediately inotify side; ~130 ms on FSEvents)
    let worker =
        create_system_watcher(handle, &layout, cfg.per_dir, &msg_tx).map(|watcher| Worker {
            layout,
            handle: Arc::downgrade(handle),
            out: raw_tx,
            ignore: IgnoreChecker::new(handle.thread_repo()),
            watcher,
            watched: watched.clone(),
            per_dir: cfg.per_dir,
            walk_due: None,
            graph_wait_until: cfg.per_dir.then(|| Instant::now() + cfg.worktree_defer),
        });

    // 2. drop, then the handle is rowed before that the classification thread reports "ready"
    let weak = Arc::downgrade(handle);
    let stopped = stop.clone();
    let announced = Arc::new(AtomicBool::new(false));
    let task = tokio::spawn(run_debounce(raw_rx, cfg.clone(), move |batch| {
        on_flush(weak.clone(), stopped.clone(), announced.clone(), batch)
    }));
    let watch_handle = WatchHandle {
        stop,
        tx: msg_tx,
        ready: ready_rx,
        watched,
        task: Some(task),
    };
    let previous = lock_or_recover(&handle.watcher).replace(watch_handle);
    drop(previous);
    if handle.closed.load(Ordering::SeqCst) {
        // `repo_close` went by during booting: we stop there
        drop(lock_or_recover(&handle.watcher).take());
        handle.watch_ready.send_replace(true);
        return;
    }

    // 3. Classification thread (which sets the worktree watches in `per_dir` mode)
    match worker {
        Some(worker) => spawn_worker(handle, worker, msg_rx),
        None => {
            handle.watch_ready.send_replace(true);
        }
    }
}

/// Creates the system watcher (its events go to `msg_tx`) and sets the watches of the repository itself. `None`, in
/// degraded mode, if the system watcher cannot be created.
fn create_system_watcher(
    handle: &RepoHandle,
    layout: &Layout,
    per_dir: bool,
    msg_tx: &Sender<Msg>,
) -> Option<RecommendedWatcher> {
    let callback_tx = msg_tx.clone();
    let created = notify::recommended_watcher(move |res| {
        let _ = callback_tx.send(Msg::Event(res));
    });
    match created {
        Ok(mut watcher) => {
            let mut degraded = false;
            install_core(&mut watcher, layout, per_dir, &mut degraded);
            if degraded {
                handle.set_watch_degraded();
            }
            Some(watcher)
        }
        Err(e) => {
            tracing::warn!("watcher impossible to create : {e}");
            handle.set_watch_degraded();
            None
        }
    }
}

/// Starts the classification thread. In `per_dir` mode it marks the handle ready once it has set the worktree
/// watches; otherwise the handle is ready as soon as the thread runs.
fn spawn_worker(handle: &RepoHandle, worker: Worker, msg_rx: Receiver<Msg>) {
    let per_dir = worker.per_dir;
    let spawned = std::thread::Builder::new()
        .name("gitmini-watch".into())
        .spawn(move || worker.run(msg_rx));
    match spawned {
        Ok(_) if !per_dir => {
            handle.watch_ready.send_replace(true);
        }
        Ok(_) => {} // ready when thread has set the watches of the worktree
        Err(e) => {
            tracing::warn!("watcher : thread impossible to create : {e}");
            handle.set_watch_degraded();
            handle.watch_ready.send_replace(true);
        }
    }
}

//
/// Process a batch of Kinds: extinct root, write buffer, graph index update (`refs` /
/// `head` / `stash`) and operating status (`head` / `index`) **before** to emit `repo:changed`.
async fn on_flush(
    weak: Weak<RepoHandle>,
    stop: Arc<AtomicBool>,
    announced: Arc<AtomicBool>,
    batch: Flush,
) {
    if stop.load(Ordering::SeqCst) {
        return;
    }
    let Some(h) = weak.upgrade() else { return };
    if batch.root_gone || !h.workdir.is_dir() || !h.git_dir.is_dir() {
        h.missing.store(true, Ordering::SeqCst);
        if !announced.swap(true, Ordering::SeqCst) {
            h.emit_changed(all_kinds());
        }
        return;
    }
    let mut kinds = batch.kinds;
    if h.buffer_if_writing(&mut kinds) || kinds.is_empty() {
        return;
    }
    if kinds.iter().any(|k| {
        matches!(
            k,
            ChangeKindEv::Refs | ChangeKindEv::Head | ChangeKindEv::Stash
        )
    }) {
        let h = h.clone();
        let _ = tokio::task::spawn_blocking(move || crate::read::log::refresh_index(&h)).await;
    }
    if kinds
        .iter()
        .any(|k| matches!(k, ChangeKindEv::Head | ChangeKindEv::Index))
    {
        let h = h.clone();
        let _ = tokio::task::spawn_blocking(move || {
            h.refresh_op_state();
        })
        .await;
    }
    if stop.load(Ordering::SeqCst) || h.buffer_if_writing(&mut kinds) {
        return;
    }
    h.emit_changed_paths(kinds, batch.paths);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;
    use std::sync::Mutex as StdMutex;

    fn k(list: &[ChangeKindEv]) -> KindSet {
        list.iter().copied().collect()
    }

    fn plain_layout() -> Layout {
        Layout {
            workdir: PathBuf::from("/w"),
            git_dir: PathBuf::from("/w/.git"),
            common_dir: PathBuf::from("/w/.git"),
        }
    }

    fn linked_layout() -> Layout {
        Layout {
            workdir: PathBuf::from("/linked"),
            git_dir: PathBuf::from("/main/.git/worktrees/linked"),
            common_dir: PathBuf::from("/main/.git"),
        }
    }

    use ChangeKindEv::{Head, Index, Refs, Stash, Worktree};

    fn class_kinds(layout: &Layout, path: &str) -> KindSet {
        match classify(layout, Path::new(path)) {
            Class::Kinds(k) => k,
            Class::Worktree(_) => k(&[Worktree]),
            Class::Ignored => KindSet::new(),
        }
    }

    /// Table of , line by line, regular repository.
    #[test]
    fn classification_table_plain_repo() {
        let l = plain_layout();
        let cases: &[(&str, &[ChangeKindEv])] = &[
            ("/w/.git/HEAD", &[Head, Refs]),
            ("/w/.git/refs/stash", &[Stash]),
            ("/w/.git/logs/refs/stash", &[Stash]),
            ("/w/.git/refs/heads/main", &[Refs]),
            ("/w/.git/refs/heads/feature/x", &[Refs]),
            ("/w/.git/refs/remotes/origin/main", &[Refs]),
            ("/w/.git/refs/tags/v1", &[Refs]),
            ("/w/.git/packed-refs", &[Refs]),
            ("/w/.git/index", &[Index]),
            ("/w/.git/MERGE_HEAD", &[Head, Index]),
            ("/w/.git/CHERRY_PICK_HEAD", &[Head, Index]),
            ("/w/.git/REVERT_HEAD", &[Head, Index]),
            ("/w/.git/rebase-merge", &[Head, Index]),
            ("/w/.git/rebase-merge/done", &[Head, Index]),
            ("/w/.git/rebase-apply/next", &[Head, Index]),
            ("/w/.git/sequencer/todo", &[Head, Index]),
            ("/w/src/main.rs", &[Worktree]),
            ("/w/a.txt", &[Worktree]),
            // ignored
            ("/w/.git/objects/ab/cdef", &[]),
            ("/w/.git/objects/pack/pack-1.pack", &[]),
            ("/w/.git/logs/HEAD", &[]),
            ("/w/.git/logs/refs/heads/main", &[]),
            ("/w/.git/index.lock", &[]),
            ("/w/.git/HEAD.lock", &[]),
            ("/w/.git/refs/heads/main.lock", &[]),
            ("/w/.git/packed-refs.lock", &[]),
            // a repository that has linked worktrees: they come and go under `worktrees/`
            ("/w/.git/worktrees/wt", &[Refs]),
            ("/w/.git/worktrees/wt/HEAD", &[Refs]),
            ("/w/.git/worktrees/wt/index", &[]),
            ("/w/.git/FETCH_HEAD", &[]),
            ("/w/.git/ORIG_HEAD", &[]),
            ("/w/.git/config", &[]),
            ("/w/.git/refs", &[]),
            ("/w/.git", &[]),
            ("/w", &[]),
            ("/elsewhere/file", &[]),
            ("/w/sub/.git/HEAD", &[]),
            ("/w/sub/.git", &[]),
        ];
        for (path, expected) in cases {
            assert_eq!(class_kinds(&l, path), k(expected), "{path}");
        }
    }

    /// Linked worktree: `<git_dir>` (HEAD, index, operations) and `<common_dir>` (refs, stash) are distinct.
    #[test]
    fn classification_table_linked_worktree() {
        let l = linked_layout();
        let cases: &[(&str, &[ChangeKindEv])] = &[
            ("/main/.git/worktrees/linked/HEAD", &[Head, Refs]),
            ("/main/.git/worktrees/linked/index", &[Index]),
            (
                "/main/.git/worktrees/linked/rebase-merge/done",
                &[Head, Index],
            ),
            ("/main/.git/worktrees/linked/MERGE_HEAD", &[Head, Index]),
            ("/main/.git/refs/heads/main", &[Refs]),
            ("/main/.git/refs/stash", &[Stash]),
            ("/main/.git/logs/refs/stash", &[Stash]),
            ("/main/.git/packed-refs", &[Refs]),
            ("/linked/src/lib.rs", &[Worktree]),
            // the index of the main worktree is not ours; its HEAD (which branch it has out) is shown by the list
            ("/main/.git/HEAD", &[Refs]),
            ("/main/.git/index", &[]),
            ("/main/.git/worktrees/linked/logs/HEAD", &[]),
            // the other worktrees: one appears, goes, is locked, or checks another branch out
            ("/main/.git/worktrees", &[Refs]),
            ("/main/.git/worktrees/other", &[Refs]),
            ("/main/.git/worktrees/other/HEAD", &[Refs]),
            ("/main/.git/worktrees/other/locked", &[Refs]),
            ("/main/.git/worktrees/other/gitdir", &[Refs]),
            ("/main/.git/worktrees/other/MERGE_HEAD", &[Refs]),
            ("/main/.git/worktrees/other/rebase-merge", &[Refs]),
            ("/main/.git/worktrees/other/rebase-merge/done", &[]),
            // its own: the lock and the move of the worktree that is open
            ("/main/.git/worktrees/linked/locked", &[Refs]),
            ("/main/.git/worktrees/linked/gitdir", &[Refs]),
            ("/main/.git/worktrees/other/index", &[]),
            ("/main/.git/worktrees/other/rebase-merge/done", &[]),
            ("/main/.git/worktrees/other/HEAD.lock", &[]),
            ("/main/.git/objects/ab/cd", &[]),
            // the `.git` file of the related worktree
            ("/linked/.git", &[]),
        ];
        for (path, expected) in cases {
            assert_eq!(class_kinds(&l, path), k(expected), "{path}");
        }
    }

    #[test]
    fn ignore_sources_plain_and_linked() {
        use IgnoreSource::{Config, Exclude};
        let cases: &[(&Layout, &str, Option<IgnoreSource>)] = &[
            (&plain_layout(), "/w/.git/info/exclude", Some(Exclude)),
            (&plain_layout(), "/w/.git/info", Some(Exclude)),
            (&plain_layout(), "/w/.git/config", Some(Config)),
            (&plain_layout(), "/w/.git/config.worktree", Some(Config)),
            (&plain_layout(), "/w/.git/config.lock", None),
            (&plain_layout(), "/w/.git/info/refs", None),
            (&plain_layout(), "/w/info/exclude", None),
            (&plain_layout(), "/w/config", None),
            (&linked_layout(), "/main/.git/info/exclude", Some(Exclude)),
            (&linked_layout(), "/main/.git/config", Some(Config)),
            (
                &linked_layout(),
                "/main/.git/worktrees/linked/config.worktree",
                Some(Config),
            ),
            (&linked_layout(), "/main/.git/worktrees/linked/config", None),
            (&linked_layout(), "/main/.git/config.worktree", None),
        ];
        for (layout, path, expected) in cases {
            assert_eq!(ignore_source(layout, Path::new(path)), *expected, "{path}");
        }
    }

    // ── debounce

    type Flushes = Arc<StdMutex<Vec<(Duration, Flush)>>>;

    fn start_debounce() -> (
        tmpsc::UnboundedSender<Raw>,
        Flushes,
        tokio::task::JoinHandle<()>,
    ) {
        let (tx, rx) = tmpsc::unbounded_channel();
        let out: Flushes = Arc::default();
        let origin = tokio::time::Instant::now();
        let sink = out.clone();
        let task = tokio::spawn(run_debounce(rx, WatchConfig::default(), move |batch| {
            let sink = sink.clone();
            async move {
                sink.lock().unwrap().push((origin.elapsed(), batch));
            }
        }));
        (tx, out, task)
    }

    async fn ms(n: u64) {
        tokio::time::advance(Duration::from_millis(n)).await;
        tokio::task::yield_now().await;
    }

    /// Sends a message and lets the task of debunking it at the current moment (frozen clock).
    async fn push(tx: &tmpsc::UnboundedSender<Raw>, raw: Raw) {
        tx.send(raw).unwrap();
        for _ in 0..3 {
            tokio::task::yield_now().await;
        }
    }

    #[tokio::test(start_paused = true)]
    async fn debounce_single_event_after_quiet() {
        let (tx, out, _task) = start_debounce();
        push(&tx, Raw::Kinds(k(&[Worktree]))).await;
        ms(149).await;
        assert!(out.lock().unwrap().is_empty());
        ms(2).await;
        let got = out.lock().unwrap().clone();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].1.kinds, k(&[Worktree]));
        assert!(!got[0].1.root_gone);
    }

    #[tokio::test(start_paused = true)]
    async fn debounce_merges_kinds_into_one_window() {
        let (tx, out, _task) = start_debounce();
        push(&tx, Raw::Kinds(k(&[Worktree]))).await;
        ms(100).await;
        push(&tx, Raw::Kinds(k(&[Index]))).await;
        ms(100).await;
        push(&tx, Raw::Kinds(k(&[Refs, Head]))).await;
        ms(100).await;
        assert!(
            out.lock().unwrap().is_empty(),
            "the calm of 150 ms is not reached"
        );
        ms(60).await;
        let got = out.lock().unwrap().clone();
        assert_eq!(got.len(), 1, "only one repo:changed per window");
        assert_eq!(got[0].1.kinds, k(&[Worktree, Index, Refs, Head]));
    }

    /// Continuous flow: never more than one lot per second, then one last lot after the calm.
    #[tokio::test(start_paused = true)]
    async fn debounce_continuous_stream_emits_at_most_once_per_second() {
        let (tx, out, _task) = start_debounce();
        for _ in 0..70 {
            push(&tx, Raw::Kinds(k(&[Worktree]))).await;
            ms(50).await; // one event every 50 ms for 3.5 s
        }
        for _ in 0..40 {
            ms(10).await;
        }
        let got = out.lock().unwrap().clone();
        let times: Vec<u128> = got.iter().map(|(t, _)| t.as_millis()).collect();
        // 1 s windows as long as the flow continues (1000, 2000, 3000), then the final batch after 150 ms of calm
        assert_eq!(times, vec![1000, 2000, 3000, 3600], "batches issued");
        assert!(got.iter().all(|(_, f)| f.kinds == k(&[Worktree])));
    }

    #[tokio::test(start_paused = true)]
    async fn debounce_separate_bursts_make_separate_batches() {
        let (tx, out, _task) = start_debounce();
        push(&tx, Raw::Kinds(k(&[Stash]))).await;
        ms(400).await;
        push(&tx, Raw::Kinds(k(&[Refs]))).await;
        ms(400).await;
        let got = out.lock().unwrap().clone();
        assert_eq!(got.len(), 2);
        assert_eq!(got[0].1.kinds, k(&[Stash]));
        assert_eq!(got[1].1.kinds, k(&[Refs]));
    }

    #[tokio::test(start_paused = true)]
    async fn debounce_overflow_and_root_gone_carry_all_kinds() {
        let (tx, out, _task) = start_debounce();
        push(&tx, Raw::Kinds(all_kinds())).await;
        ms(200).await;
        push(&tx, Raw::RootGone).await;
        ms(200).await;
        let got = out.lock().unwrap().clone();
        assert_eq!(got.len(), 2);
        assert_eq!(got[0].1.kinds, all_kinds());
        assert!(!got[0].1.root_gone);
        assert_eq!(got[1].1.kinds, all_kinds());
        assert!(got[1].1.root_gone);
    }

    fn paths(list: &[&str]) -> Vec<String> {
        list.iter().map(|p| p.to_string()).collect()
    }

    #[tokio::test(start_paused = true)]
    async fn debounce_merges_worktree_paths_of_a_window() {
        let (tx, out, _task) = start_debounce();
        push(
            &tx,
            Raw::Changes(k(&[Worktree]), paths(&["b.txt", "dir/a.txt"])),
        )
        .await;
        push(&tx, Raw::Changes(k(&[Worktree]), paths(&["b.txt"]))).await;
        push(&tx, Raw::Kinds(k(&[Index]))).await;
        ms(200).await;
        push(&tx, Raw::Changes(k(&[Worktree]), paths(&["c.txt"]))).await;
        ms(200).await;
        let got = out.lock().unwrap().clone();
        assert_eq!(got.len(), 2);
        assert_eq!(got[0].1.kinds, k(&[Worktree, Index]));
        let first: Vec<String> = got[0].1.paths.clone().unwrap().into_iter().collect();
        assert_eq!(first, paths(&["b.txt", "dir/a.txt"]));
        let second: Vec<String> = got[1].1.paths.clone().unwrap().into_iter().collect();
        assert_eq!(
            second,
            paths(&["c.txt"]),
            "the paths restart with each window"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn debounce_paths_become_unknown_on_overflow_root_gone_or_bound() {
        let (tx, out, _task) = start_debounce();
        // a `worktree` without paths (overflow, watcher error) in the window: unknown
        push(&tx, Raw::Changes(k(&[Worktree]), paths(&["a.txt"]))).await;
        push(&tx, Raw::Kinds(all_kinds())).await;
        push(&tx, Raw::Changes(k(&[Worktree]), paths(&["b.txt"]))).await;
        ms(200).await;
        // more than the bound: unknown
        let many: Vec<String> = (0..=MAX_CHANGED_PATHS).map(|i| format!("f{i}")).collect();
        push(&tx, Raw::Changes(k(&[Worktree]), many)).await;
        ms(200).await;
        // exactly the bound: kept
        let bound: Vec<String> = (0..MAX_CHANGED_PATHS).map(|i| format!("f{i}")).collect();
        push(&tx, Raw::Changes(k(&[Worktree]), bound)).await;
        ms(200).await;
        push(&tx, Raw::Changes(k(&[Worktree]), paths(&["a.txt"]))).await;
        push(&tx, Raw::RootGone).await;
        ms(200).await;
        // a window of git kinds only keeps an empty (known) list
        push(&tx, Raw::Kinds(k(&[Refs]))).await;
        ms(200).await;
        let got = out.lock().unwrap().clone();
        assert_eq!(got.len(), 5);
        assert_eq!(got[0].1.paths, None);
        assert_eq!(got[1].1.paths, None);
        assert_eq!(
            got[2].1.paths.as_ref().map(BTreeSet::len),
            Some(MAX_CHANGED_PATHS)
        );
        assert_eq!(got[3].1.paths, None);
        assert_eq!(got[4].1.paths, Some(BTreeSet::new()));
    }

    #[test]
    fn rel_path_string_uses_slashes() {
        assert_eq!(
            rel_path_string(&Path::new("dir").join("sub").join("a b.txt")).as_deref(),
            Some("dir/sub/a b.txt")
        );
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            let bad = Path::new(std::ffi::OsStr::from_bytes(b"caf\xe9.txt"));
            assert_eq!(rel_path_string(bad), None);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn debounce_stops_without_flushing_when_the_sender_closes() {
        let (tx, out, task) = start_debounce();
        push(&tx, Raw::Kinds(k(&[Worktree]))).await;
        ms(10).await;
        drop(tx);
        task.await.unwrap();
        assert!(out.lock().unwrap().is_empty());
    }

    #[test]
    fn debounce_override_applies_in_e2e_builds_only() {
        let off = WatchConfig::with_debounce_override(false, Some("20"));
        assert_eq!(
            (off.quiet, off.max_wait),
            (Duration::from_millis(150), Duration::from_secs(1))
        );
        let on = WatchConfig::with_debounce_override(true, Some(" 20 "));
        assert_eq!(
            (on.quiet, on.max_wait),
            (Duration::from_millis(20), Duration::from_secs(1))
        );
        let slow = WatchConfig::with_debounce_override(true, Some("2500"));
        assert_eq!(
            (slow.quiet, slow.max_wait),
            (Duration::from_millis(2500), Duration::from_millis(2500))
        );
        let junk = WatchConfig::with_debounce_override(true, Some("abc"));
        assert_eq!(junk.quiet, Duration::from_millis(150));
        assert_eq!(
            WatchConfig::with_debounce_override(true, None).quiet,
            Duration::from_millis(150)
        );
    }

    //
    fn git(dir: &Path, args: &[&str]) {
        let program = if Path::new("/usr/bin/git").is_file() {
            "/usr/bin/git"
        } else {
            "git"
        };
        let out = Command::new(program)
            .arg("-C")
            .arg(dir)
            .args(args)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .expect("git");
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn temp_repo() -> (tempfile::TempDir, PathBuf, gix::Repository) {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap().join("repo");
        std::fs::create_dir_all(&root).unwrap();
        git(&root, &["init", "-q", "-b", "main", "."]);
        let repo = gix::open(&root).unwrap();
        (tmp, root, repo)
    }

    #[test]
    fn ignore_checker_follows_gitignore_and_parents() {
        let (_tmp, root, repo) = temp_repo();
        std::fs::write(
            root.join(".gitignore"),
            "node_modules/\n*.log\ntarget\n!keep.log\n",
        )
        .unwrap();
        std::fs::create_dir_all(root.join("node_modules/pkg/deep")).unwrap();
        std::fs::create_dir_all(root.join("src/target")).unwrap();
        let mut c = IgnoreChecker::new(repo);
        assert!(c.is_ignored(Path::new("node_modules"), true));
        assert!(
            c.is_ignored(Path::new("node_modules/pkg/deep/a.js"), false),
            "Excluded parent: all below east"
        );
        assert!(c.is_ignored(Path::new("node_modules/pkg/deep"), true));
        assert!(c.is_ignored(Path::new("debug.log"), false));
        assert!(!c.is_ignored(Path::new("keep.log"), false));
        assert!(c.is_ignored(Path::new("src/target"), true));
        assert!(!c.is_ignored(Path::new("src"), true));
        assert!(!c.is_ignored(Path::new("src/main.rs"), false));
        // a modified .gitignore is only taken into account after invalidation
        std::fs::write(root.join(".gitignore"), "src/\n").unwrap();
        c.invalidate();
        assert!(c.is_ignored(Path::new("src/main.rs"), false));
        assert!(!c.is_ignored(Path::new("node_modules"), true));
    }

    #[test]
    fn ignore_checker_never_excludes_tracked_paths() {
        let (_tmp, root, repo) = temp_repo();
        std::fs::write(root.join(".gitignore"), "*.lock\nvendor/\n").unwrap();
        std::fs::create_dir_all(root.join("vendor/pkg")).unwrap();
        for f in ["Cargo.lock", "vendor/pkg/lib.js", "vendor/pkg/extra.js"] {
            std::fs::write(root.join(f), "x").unwrap();
        }
        git(&root, &["add", "-f", "Cargo.lock", "vendor/pkg/lib.js"]);
        let mut c = IgnoreChecker::new(repo);
        assert!(!c.is_ignored(Path::new("Cargo.lock"), false));
        assert!(!c.is_ignored(Path::new("vendor/pkg/lib.js"), false));
        assert!(
            !c.is_ignored(Path::new("vendor"), true),
            "parent of a tracked file"
        );
        assert!(!c.is_ignored(Path::new("vendor/pkg"), true));
        assert!(c.is_ignored(Path::new("other.lock"), false));
        assert!(c.is_ignored(Path::new("vendor/pkg/extra.js"), false));
        // a file added to the index is only seen as tracked after the index change is reported
        git(&root, &["add", "-f", "vendor/pkg/extra.js"]);
        assert!(!c.refresh_tracked(), "no new folder");
        assert!(!c.is_ignored(Path::new("vendor/pkg/extra.js"), false));
        std::fs::create_dir_all(root.join("gen")).unwrap();
        std::fs::write(root.join(".gitignore"), "gen/\n").unwrap();
        std::fs::write(root.join("gen/out.rs"), "x").unwrap();
        c.invalidate();
        assert!(c.is_ignored(Path::new("gen"), true));
        git(&root, &["add", "-f", "gen/out.rs"]);
        c.invalidate_tracked();
        assert!(!c.is_ignored(Path::new("gen"), true));
        git(&root, &["rm", "-q", "--cached", "gen/out.rs"]);
        assert!(!c.refresh_tracked(), "a folder removed is not a gain");
        assert!(c.is_ignored(Path::new("gen"), true));
        std::fs::create_dir_all(root.join("gen2")).unwrap();
        std::fs::write(root.join("gen2/x"), "x").unwrap();
        git(&root, &["add", "-f", "gen2/x"]);
        assert!(c.refresh_tracked(), "new parent folder");
    }

    #[test]
    fn ignore_checker_rereads_info_exclude_and_config() {
        let (_tmp, root, repo) = temp_repo();
        let mut c = IgnoreChecker::new(repo);
        assert!(!c.is_ignored(Path::new("a.gm-tmp"), false));
        assert!(!c.is_ignored(Path::new("gm-build"), true));
        std::fs::create_dir_all(root.join(".git/info")).unwrap();
        std::fs::write(root.join(".git/info/exclude"), "gm-build/\n").unwrap();
        c.invalidate();
        assert!(c.is_ignored(Path::new("gm-build"), true));
        let excludes = root.parent().unwrap().join("excludes");
        std::fs::write(&excludes, "*.gm-tmp\n").unwrap();
        git(
            &root,
            &["config", "core.excludesFile", excludes.to_str().unwrap()],
        );
        c.invalidate();
        assert!(
            !c.is_ignored(Path::new("a.gm-tmp"), false),
            "config not reread without reload"
        );
        c.reload_config();
        assert!(c.is_ignored(Path::new("a.gm-tmp"), false));
    }

    #[test]
    fn walk_skips_ignored_dirs_and_dot_git() {
        let (_tmp, root, repo) = temp_repo();
        std::fs::write(root.join(".gitignore"), "node_modules/\n").unwrap();
        for d in [
            "src/a/b",
            "docs",
            "node_modules/x/y",
            "node_modules/z",
            "build",
        ] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        std::fs::create_dir_all(root.join("sub/.git")).unwrap();
        let mut ignore = IgnoreChecker::new(repo);
        let mut watched = BTreeSet::new();
        let mut visited = Vec::new();
        let outcome = walk_worktree(
            &root,
            Path::new(""),
            &mut ignore,
            &mut watched,
            &mut |dir| {
                visited.push(dir.strip_prefix(&root).unwrap().to_path_buf());
                Ok(())
            },
        );
        assert_eq!(outcome, WalkOutcome::Complete);
        visited.sort();
        let expect: Vec<PathBuf> = ["", "build", "docs", "src", "src/a", "src/a/b", "sub"]
            .iter()
            .map(PathBuf::from)
            .collect();
        assert_eq!(
            visited, expect,
            "neither .git nor node_modules/** receive a watch"
        );
        // idempotent : un second passage ne repose rien
        let mut again = 0;
        walk_worktree(&root, Path::new(""), &mut ignore, &mut watched, &mut |_| {
            again += 1;
            Ok(())
        });
        assert_eq!(again, 0);
    }

    #[test]
    fn walk_reports_the_inotify_limit() {
        let (_tmp, root, repo) = temp_repo();
        for d in ["a", "b", "c", "d"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        let mut ignore = IgnoreChecker::new(repo);
        let mut watched = BTreeSet::new();
        let mut budget = 3;
        let outcome = walk_worktree(&root, Path::new(""), &mut ignore, &mut watched, &mut |_| {
            if budget == 0 {
                return Err(notify::Error::new(notify::ErrorKind::MaxFilesWatch));
            }
            budget -= 1;
            Ok(())
        });
        assert_eq!(outcome, WalkOutcome::LimitReached);
        assert_eq!(watched.len(), 3);
    }

    #[test]
    fn walk_from_a_new_directory_only_visits_that_subtree() {
        let (_tmp, root, repo) = temp_repo();
        std::fs::create_dir_all(root.join("old")).unwrap();
        std::fs::create_dir_all(root.join("fresh/inner")).unwrap();
        let mut ignore = IgnoreChecker::new(repo);
        let mut watched = BTreeSet::new();
        let mut visited = Vec::new();
        walk_worktree(
            &root,
            Path::new("fresh"),
            &mut ignore,
            &mut watched,
            &mut |dir| {
                visited.push(dir.strip_prefix(&root).unwrap().to_path_buf());
                Ok(())
            },
        );
        visited.sort();
        assert_eq!(
            visited,
            vec![PathBuf::from("fresh"), PathBuf::from("fresh/inner")]
        );
    }
}
