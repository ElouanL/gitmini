//! `diff_file`, `commit_details` (, ).
//!
//! * `build_hunks` (pur): histogram of imara-diff + git slip heuristic, 3 context lines by default (`contextLines`),
//!   hunks and lines in contract format (`FileDiff`), marker `noeol`.
//! * `hunk_to_patch` (pur): patch of** one** hunk for `git apply` (used by `stage_hunk` & co, which never receive any
//!   patch text of the front).
//! * `diff_for`: solves both sides according to `DiffSource` (index, worktree converted "to git", trees), applies the
//!   limits (binar, `tooLarge`, submodule, pointer LFS) and then build the `FileDiff`.
//! * `commit_details` / `tree_changes`: list of files from a commit or a range, renames, meters.
use std::ops::Range;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use gix::bstr::{BStr, BString, ByteSlice};
use gix::diff::blob::{Algorithm, Diff, InternedInput, pipeline::Mode, pipeline::WorktreeRoots};
use gix::object::tree::EntryKind;
use serde::Deserialize;
use specta::Type;
use xxhash_rust::xxh3::xxh3_64;

use crate::cache::{commit_key, diff_key};
use crate::error::{AppError, AppResult, ErrorCode, gix_err};
use crate::read::refs::fresh_repo;
use crate::state::{AppState, RepoHandle, lock_or_recover};
use crate::types::{
    ChangeKind, CommitDetails, ConflictView, DiffFileReply, DiffLine, DiffLineKind, DiffSource,
    DiffStats, DiffUnchanged, FileChange, FileDiff, Hunk, Oid, RepoId, Signature, StashPart,
    SubmoduleDiff, TooLarge,
};

/// Context lines around a hunk when the request names none (05: "3 context lines", the default of `git diff`).
pub const CONTEXT_LINES: usize = 3;
/// Largest `contextLines` accepted. The smallest is 1: a hunk without context cannot be applied back (`git apply`
/// anchors an unanchored change at the end of the file).
pub const MAX_CONTEXT_LINES: u32 = 100;
/// Beyond, `tooLarge` (except `force`): 1 Mio or 20,000 lines on one side (05, ).
pub const TOO_LARGE_BYTES: u64 = 1024 * 1024;
pub const TOO_LARGE_LINES: u64 = 20_000;
/// Beyond, `tooLarge.hardLimit`: even with `force`.
pub const HARD_LIMIT_BYTES: u64 = 10 * 1024 * 1024;
/// `CommitDetails.truncated` : plus de 2 000 fichiers.
pub const MAX_COMMIT_FILES: usize = 2000;
/// Bytes examined for binary content (byte NUL).
pub const BINARY_PROBE: usize = 8000;

pub(crate) const MODE_COMMIT: u32 = 0o160000;
const NOEOL_TEXT: &str = "\\ No newline at end of file";

#[derive(Debug, Clone, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct DiffFileArgs {
    pub repo_id: RepoId,
    pub path: String,
    pub source: DiffSource,
    pub force: Option<bool>,
    /// `hash` of the diff already displayed: if it is still the same, the reply is `{ unchanged: true }`.
    #[serde(default)]
    pub if_none_match: Option<String>,
    /// Unchanged lines kept around each change, 1 to `MAX_CONTEXT_LINES` (absent: 3). `stage_hunk` & co. must be given
    /// the value the displayed diff was read with: the hunks, and so their indexes and hash, depend on it.
    pub context_lines: Option<u32>,
}

#[derive(Debug, Clone, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct CommitDetailsArgs {
    pub repo_id: RepoId,
    pub oid: Oid,
    pub against: Option<Oid>,
}

pub async fn diff_file(state: &AppState, args: DiffFileArgs) -> AppResult<DiffFileReply> {
    let repo = state.repo(args.repo_id)?;
    let context = context_lines(args.context_lines)?;
    let diff = diff_with_context(
        &repo,
        &args.path,
        &args.source,
        args.force.unwrap_or(false),
        context,
    )
    .await?;
    if args.if_none_match.as_deref() == Some(diff.hash.as_str()) {
        return Ok(DiffFileReply::Unchanged(DiffUnchanged { unchanged: true }));
    }
    Ok(DiffFileReply::Diff(Box::new(diff)))
}

/// The `contextLines` of a request: absent is the default, otherwise 1 to `MAX_CONTEXT_LINES`.
pub fn context_lines(requested: Option<u32>) -> AppResult<usize> {
    match requested {
        None => Ok(CONTEXT_LINES),
        Some(n) if (1..=MAX_CONTEXT_LINES).contains(&n) => Ok(n as usize),
        Some(_) => Err(AppError::invalid_argument_reason(
            "contextLines",
            "out-of-range",
            format!("Context lines: a number from 1 to {MAX_CONTEXT_LINES} is expected."),
        )),
    }
}

/// Shared with the LRU cache: serialized as is, never deep-copied (up to 2,000 `FileChange`).
pub async fn commit_details(
    state: &AppState,
    args: CommitDetailsArgs,
) -> AppResult<Arc<CommitDetails>> {
    let repo = state.repo(args.repo_id)?;
    repo.ensure_present()?;
    let against = args.against;
    let oid = args.oid;
    tokio::task::spawn_blocking(move || commit_details_blocking(&repo, &oid, against.as_deref()))
        .await?
}

/// Diff from a file with the default context (3 lines).
pub async fn diff_for(
    repo: &Arc<RepoHandle>,
    path: &str,
    source: &DiffSource,
    force: bool,
) -> AppResult<FileDiff> {
    diff_with_context(repo, path, source, force, CONTEXT_LINES).await
}

/// Diff from a file with `context` unchanged lines around each change (used by `diff_file` and `stage_hunk` & co,
/// which build the backend side patch). diffs `unstaged` / `staged` / `conflict` are always recalculated; those of
/// immutable sources (commit, beach, stash) go through the LRU `cache.rs`, one entry per context size.
pub async fn diff_with_context(
    repo: &Arc<RepoHandle>,
    path: &str,
    source: &DiffSource,
    force: bool,
    context: usize,
) -> AppResult<FileDiff> {
    repo.ensure_present()?;
    let repo = repo.clone();
    let path = path.to_string();
    let source = source.clone();
    tokio::task::spawn_blocking(move || diff_blocking(&repo, &path, &source, force, context))
        .await?
}

//
// Lines and hunks (pur)
//

/// Text of a line without its `\n` (the `\r` of a CRLF is kept: the patch must be accurate).
fn line_text(line: &[u8]) -> String {
    let line = line.strip_suffix(b"\n").unwrap_or(line);
    String::from_utf8_lossy(line).into_owned()
}

fn fmt_range(start: u32, lines: u32) -> String {
    if lines == 1 {
        start.to_string()
    } else {
        format!("{start},{lines}")
    }
}

/// Function context of the hunk header (git default heuristic: last line before the hunk which
/// starts with a letter, `_` or `$`), no more than 80 bytes.
fn funcname(old_lines: &[&[u8]], before_hunk: usize) -> Option<String> {
    for line in old_lines[..before_hunk.min(old_lines.len())].iter().rev() {
        let first = *line.first()?;
        if first.is_ascii_alphabetic() || first == b'_' || first == b'$' {
            let text = String::from_utf8_lossy(line.strip_suffix(b"\n").unwrap_or(line))
                .trim_end()
                .to_string();
            let mut end = text.len().min(80);
            while end > 0 && !text.is_char_boundary(end) {
                end -= 1;
            }
            return Some(text[..end].to_string());
        }
    }
    None
}

/// `(before, after)` change ranges grouped into hunks: two changes separated by the `2 × ctx` more
/// unchanged lines fall into the same hunk (xdiff rule).
fn group_changes(changes: &[(Range<u32>, Range<u32>)], ctx: usize) -> Vec<Range<usize>> {
    let mut groups: Vec<Range<usize>> = Vec::new();
    for (i, (before, _)) in changes.iter().enumerate() {
        match groups.last_mut() {
            Some(g) if before.start as usize - changes[g.end - 1].0.end as usize <= 2 * ctx => {
                g.end = i + 1
            }
            _ => groups.push(i..i + 1),
        }
    }
    groups
}

/// One side of a diff cut into lines.
struct SideLines<'a> {
    lines: Vec<&'a [u8]>,
    /// The last line lacks its `\n`.
    noeol: bool,
}

impl<'a> SideLines<'a> {
    fn new(lines: Vec<&'a [u8]>) -> Self {
        let noeol = lines.last().is_some_and(|l| !l.ends_with(b"\n"));
        Self { lines, noeol }
    }

    /// Line `i` as a diff line numbered `(old, new)`, then the `noeol` marker if it is the last line of a side that
    /// lacks its `\n`.
    fn push(
        &self,
        out: &mut Vec<DiffLine>,
        kind: DiffLineKind,
        i: usize,
        (old_no, new_no): (Option<u32>, Option<u32>),
    ) {
        out.push(DiffLine {
            kind,
            old_no,
            new_no,
            text: line_text(self.lines[i]),
        });
        if self.noeol && i + 1 == self.lines.len() {
            out.push(noeol_line());
        }
    }
}

/// Context lines from the old line `cursor.0` (new line `cursor.1`) up to the old line `until`.
fn push_context(
    old: &SideLines<'_>,
    out: &mut Vec<DiffLine>,
    cursor: (usize, usize),
    until: usize,
) {
    let (mut ob, mut oa) = cursor;
    while ob < until {
        let numbers = (Some(ob as u32 + 1), Some(oa as u32 + 1));
        old.push(out, DiffLineKind::Ctx, ob, numbers);
        ob += 1;
        oa += 1;
    }
}

/// Lines of one hunk: the context from `start` (old and new line indexes), the lines of each change of the group
/// and the context up to the old line `end_before`.
fn hunk_lines(
    old: &SideLines<'_>,
    new: &SideLines<'_>,
    changes: &[(Range<u32>, Range<u32>)],
    start: (usize, usize),
    end_before: usize,
) -> Vec<DiffLine> {
    let mut lines: Vec<DiffLine> = Vec::new();
    let mut cursor = start;
    for (before, after) in changes {
        push_context(old, &mut lines, cursor, before.start as usize);
        for i in before.start as usize..before.end as usize {
            old.push(&mut lines, DiffLineKind::Del, i, (Some(i as u32 + 1), None));
        }
        for i in after.start as usize..after.end as usize {
            new.push(&mut lines, DiffLineKind::Add, i, (None, Some(i as u32 + 1)));
        }
        cursor = (before.end as usize, after.end as usize);
    }
    push_context(old, &mut lines, cursor, end_before);
    lines
}

/// The hunk of one group of `changes`, with `ctx` lines of context around it.
fn build_hunk(
    old: &SideLines<'_>,
    new: &SideLines<'_>,
    changes: &[(Range<u32>, Range<u32>)],
    ctx: usize,
) -> Hunk {
    let first = &changes[0];
    let last = &changes[changes.len() - 1];
    let start_before = (first.0.start as usize).saturating_sub(ctx);
    let lead = first.0.start as usize - start_before;
    let start_after = first.1.start as usize - lead;
    let end_before = (last.0.end as usize + ctx).min(old.lines.len());
    let end_after = last.1.end as usize + (end_before - last.0.end as usize);
    let lines = hunk_lines(old, new, changes, (start_before, start_after), end_before);

    let old_count = (end_before - start_before) as u32;
    let new_count = (end_after - start_after) as u32;
    // an empty range is anchored on the line before it
    let old_start = if old_count == 0 {
        start_before as u32
    } else {
        start_before as u32 + 1
    };
    let new_start = if new_count == 0 {
        start_after as u32
    } else {
        start_after as u32 + 1
    };
    let mut header = format!(
        "@@ -{} +{} @@",
        fmt_range(old_start, old_count),
        fmt_range(new_start, new_count)
    );
    if let Some(func) = funcname(&old.lines, start_before) {
        header.push(' ');
        header.push_str(&func);
    }
    Hunk {
        header,
        old_start,
        old_lines: old_count,
        new_start,
        new_lines: new_count,
        lines,
    }
}

/// Line Diff (histogram) from `old` to `new`: hunks with `ctx` context and statistical lines.
pub fn build_hunks(old: &[u8], new: &[u8], ctx: usize) -> (Vec<Hunk>, DiffStats) {
    let input = InternedInput::new(old, new);
    let mut diff = Diff::compute(Algorithm::Histogram, &input);
    diff.postprocess_lines(&input);
    let old_side = SideLines::new(input.before.iter().map(|t| input.interner[*t]).collect());
    let new_side = SideLines::new(input.after.iter().map(|t| input.interner[*t]).collect());
    let changes: Vec<(Range<u32>, Range<u32>)> =
        diff.hunks().map(|h| (h.before, h.after)).collect();
    let stats = DiffStats {
        added: diff.count_additions(),
        removed: diff.count_removals(),
    };
    let hunks = group_changes(&changes, ctx)
        .into_iter()
        .map(|g| build_hunk(&old_side, &new_side, &changes[g], ctx))
        .collect();
    (hunks, stats)
}

fn noeol_line() -> DiffLine {
    DiffLine {
        kind: DiffLineKind::Noeol,
        old_no: None,
        new_no: None,
        text: NOEOL_TEXT.to_string(),
    }
}

/// File displayed as is (view `markers` of a conflict): a single hunk of context lines.
pub fn build_plain_hunk(data: &[u8]) -> Vec<Hunk> {
    let input = InternedInput::new(&data[..0], data);
    let lines: Vec<&[u8]> = input.after.iter().map(|t| input.interner[*t]).collect();
    if lines.is_empty() {
        return Vec::new();
    }
    let noeol = lines.last().is_some_and(|l| !l.ends_with(b"\n"));
    let mut out = Vec::with_capacity(lines.len() + 1);
    for (i, l) in lines.iter().enumerate() {
        out.push(DiffLine {
            kind: DiffLineKind::Ctx,
            old_no: Some(i as u32 + 1),
            new_no: Some(i as u32 + 1),
            text: line_text(l),
        });
        if noeol && i + 1 == lines.len() {
            out.push(noeol_line());
        }
    }
    let n = lines.len() as u32;
    vec![Hunk {
        header: format!("@@ -{} +{} @@", fmt_range(1, n), fmt_range(1, n)),
        old_start: 1,
        old_lines: n,
        new_start: 1,
        new_lines: n,
        lines: out,
    }]
}

/// Number of lines (in the sense of git: the last segment without `\n` counts).
pub fn count_lines(data: &[u8]) -> u64 {
    if data.is_empty() {
        return 0;
    }
    let nl = data.iter().filter(|b| **b == b'\n').count() as u64;
    if data.ends_with(b"\n") { nl } else { nl + 1 }
}

/// `true` if `data` contains a NUL byte in its first [`BINARY_PROBE`] bytes (git rule).
pub fn looks_binary(data: &[u8]) -> bool {
    data[..data.len().min(BINARY_PROBE)].contains(&0)
}

/// Pointeur Git LFS : `version https://git-lfs.github.com/spec/v1`, `oid sha256:…`, `size …` (< 1 Kio).
pub fn is_lfs_pointer(data: &[u8]) -> bool {
    if data.len() > 1024 || !data.starts_with(b"version https://git-lfs.github.com/spec/v1") {
        return false;
    }
    let text = String::from_utf8_lossy(data);
    text.lines().any(|l| l.starts_with("oid sha256:"))
        && text.lines().any(|l| l.starts_with("size "))
}

//
// Patch d'un hunk (pur)
//

/// Path as it appears in a patch header: quoted to the C if necessary (guillemet, antislash, controls).
fn patch_path(path: &str) -> String {
    let needs_quote = path
        .bytes()
        .any(|b| b < 0x20 || b == 0x7f || b == b'"' || b == b'\\');
    if !needs_quote {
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

fn patch_line(l: &DiffLine) -> String {
    match l.kind {
        DiffLineKind::Ctx => format!(" {}\n", l.text),
        DiffLineKind::Add => format!("+{}\n", l.text),
        DiffLineKind::Del => format!("-{}\n", l.text),
        DiffLineKind::Noeol => format!("{}\n", NOEOL_TEXT),
    }
}

fn hunk_text(h: &Hunk) -> String {
    let mut s = String::with_capacity(
        h.header.len() + 1 + h.lines.iter().map(|l| l.text.len() + 2).sum::<usize>(),
    );
    s.push_str(&h.header);
    s.push('\n');
    for l in &h.lines {
        s.push_str(&patch_line(l));
    }
    s
}

/// Complete Patch (`diff --git`, `---`, `+++` and all hunks) of a `FileDiff`. Both sides carry the path
/// current: the patch applies to the index entry of this path, including for a reputable file.
pub fn diff_to_patch(diff: &FileDiff) -> String {
    patch_with_hunks(diff, diff.hunks.iter())
}

/// Patch of one** hunk, for `git apply --cached [--reverse] --recount` (`stage_hunk`, `unstage_hunk`,
/// `discard_hunk`). `hunk_index` out of bounds: empty chain.
pub fn hunk_to_patch(diff: &FileDiff, hunk_index: usize) -> String {
    match diff.hunks.get(hunk_index) {
        Some(h) => patch_with_hunks(diff, std::iter::once(h)),
        None => String::new(),
    }
}

fn patch_with_hunks<'a>(diff: &FileDiff, hunks: impl Iterator<Item = &'a Hunk>) -> String {
    let p = patch_path(&diff.path);
    let (a, b) = if let Some(quoted) = p.strip_prefix('"') {
        (format!("\"a/{quoted}"), format!("\"b/{quoted}"))
    } else {
        (format!("a/{p}"), format!("b/{p}"))
    };
    // a path with space is followed by a tab on lines `---` / `+++` (like git)
    let tab = if diff.path.contains(' ') && !p.starts_with('"') {
        "\t"
    } else {
        ""
    };
    let mut s = format!("diff --git {a} {b}\n--- {a}{tab}\n+++ {b}{tab}\n");
    for h in hunks {
        s.push_str(&hunk_text(h));
    }
    s
}

/// `hash` of a `FileDiff`: xxh3 of the text patch, mixed with modes and sizes for diffs without hunk (binar,
/// trop gros) afin qu'un changement soit toujours visible. Also covers the rename, the `tooLarge` verdict, the
/// submodule and LFS summaries: `diff_file`'s `ifNoneMatch` relies on it to answer `unchanged`.
pub fn diff_hash(diff: &FileDiff) -> String {
    let mut s = String::new();
    s.push_str(&diff.path);
    s.push('\u{0}');
    s.push_str(&format!(
        "{:?}{:?}{:?}{:?}{}{}{:?}{:?}{:?}{:?}",
        diff.old_mode,
        diff.new_mode,
        diff.old_size,
        diff.new_size,
        diff.binary,
        diff.lossy,
        diff.old_path,
        diff.too_large,
        diff.submodule,
        diff.lfs_pointer
    ));
    s.push('\u{0}');
    for h in &diff.hunks {
        s.push_str(&hunk_text(h));
    }
    format!("{:016x}", xxh3_64(s.as_bytes()))
}

//
// Sides of a diff
//

/// One side of the diff before reading the content.
#[derive(Debug, Clone, Default)]
struct Side {
    /// Blob Oid (`None`: absent, or worktree file).
    id: Option<gix::ObjectId>,
    /// Git mode (`0o100644`...), `None` if the side does not exist.
    mode: Option<u32>,
    /// The content comes from the worktree (converted "to git").
    worktree: bool,
    /// Size known without reading the content.
    size: Option<u64>,
}

impl Side {
    fn missing() -> Self {
        Side::default()
    }
    fn blob(id: gix::ObjectId, mode: u32) -> Self {
        Side {
            id: Some(id),
            mode: Some(mode),
            worktree: false,
            size: None,
        }
    }
    fn exists(&self) -> bool {
        self.mode.is_some()
    }
    fn is_gitlink(&self) -> bool {
        self.mode == Some(MODE_COMMIT)
    }
    fn kind(&self) -> EntryKind {
        match self.mode.map(|m| m & 0o170000) {
            Some(0o120000) => EntryKind::Link,
            _ if self.mode.is_some_and(|m| m & 0o111 != 0) => EntryKind::BlobExecutable,
            _ => EntryKind::Blob,
        }
    }
}

fn kind_to_mode(kind: EntryKind) -> u32 {
    match kind {
        EntryKind::Blob => 0o100644,
        EntryKind::BlobExecutable => 0o100755,
        EntryKind::Link => 0o120000,
        EntryKind::Commit => MODE_COMMIT,
        EntryKind::Tree => 0o040000,
    }
}

/// `path` as stored (bytes): a non-UTF-8 path (U+FFFD) is found in the index by comparison with its
/// displayed form (05: non-UTF-8 paths read-only).
fn real_path(index: &gix::index::State, path: &str) -> BString {
    let wanted = BStr::new(path.as_bytes());
    if !path.contains('\u{FFFD}') || index.entry_by_path(wanted).is_some() {
        return BString::from(path);
    }
    for e in index.entries() {
        let p = e.path(index);
        if p.to_str_lossy() == path {
            return p.to_owned();
        }
    }
    BString::from(path)
}

fn tree_entry_side(repo: &gix::Repository, tree: gix::ObjectId, path: &BStr) -> AppResult<Side> {
    let tree = repo.find_tree(tree).map_err(gix_err)?;
    let comps: Vec<&[u8]> = path.split(|b| *b == b'/').collect();
    match tree.lookup_entry(comps).map_err(gix_err)? {
        Some(e) => {
            let mode = e.mode();
            if mode.is_tree() {
                return Ok(Side::missing());
            }
            Ok(Side::blob(e.object_id(), kind_to_mode(mode.kind())))
        }
        None => Ok(Side::missing()),
    }
}

fn commit_not_found(commit: impl std::fmt::Display) -> AppError {
    AppError::new(ErrorCode::NotFound, format!("Commit not found: {commit}"))
        .with_details(serde_json::json!({ "what": "oid", "name": commit.to_string() }))
}

/// Commit `id`, ou `NOT_FOUND { what: "oid" }`.
pub fn find_commit<'r>(repo: &'r gix::Repository, id: gix::ObjectId) -> AppResult<gix::Commit<'r>> {
    repo.find_commit(id).map_err(|_| commit_not_found(id))
}

/// The shallow border of `repo`: `None` for a complete repository. A `shallow` file that cannot be read is logged and
/// leaves the repository read as complete.
fn shallow_commits(repo: &gix::Repository) -> Option<gix::shallow::Commits> {
    match repo.shallow_commits() {
        Ok(commits) => commits,
        Err(e) => {
            tracing::debug!(error = %e, "The shallow file cannot be read: the repository is read as complete");
            None
        }
    }
}

/// The commits at the border of a shallow repository (`<common_dir>/shallow`); empty for any other.
pub(crate) fn shallow_border(repo: &gix::Repository) -> std::collections::HashSet<gix::ObjectId> {
    shallow_commits(repo).map_or_else(std::collections::HashSet::new, |c| {
        c.iter().copied().collect()
    })
}

/// Parents of `commit` as the history sees them: none for a commit at the border of a shallow repository, whose
/// parents' objects are not there (git reads it as a root, and so does the graph).
pub(crate) fn parent_ids_of(
    repo: &gix::Repository,
    commit: &gix::Commit<'_>,
) -> Vec<gix::ObjectId> {
    let id = commit.id;
    let border = shallow_commits(repo).is_some_and(|c| c.iter().any(|b| *b == id));
    if border {
        Vec::new()
    } else {
        commit.parent_ids().map(|p| p.detach()).collect()
    }
}

pub fn commit_tree(repo: &gix::Repository, commit: gix::ObjectId) -> AppResult<gix::ObjectId> {
    let c = find_commit(repo, commit)?;
    Ok(c.tree_id().map_err(gix_err)?.detach())
}

fn parse_oid(spec: &str) -> AppResult<gix::ObjectId> {
    gix::ObjectId::from_hex(spec.trim().as_bytes()).map_err(|_| {
        AppError::new(ErrorCode::NotFound, format!("Commit not found: {spec}"))
            .with_details(serde_json::json!({ "what": "oid", "name": spec }))
    })
}

/// Oid of commit, complete or abbreviated.
fn resolve_commit_oid(repo: &gix::Repository, spec: &str) -> AppResult<gix::ObjectId> {
    if spec.len() == 40 {
        return parse_oid(spec);
    }
    crate::read::refs::resolve_commit(repo, spec, "oid")
}

fn index_side(index: &gix::index::State, path: &BStr, stage: gix::index::entry::Stage) -> Side {
    match index.entry_by_path_and_stage(path, stage) {
        Some(e) => {
            if e.flags.contains(gix::index::entry::Flags::INTENT_TO_ADD) {
                return Side::missing(); // `git add -N`: Nothing in the index until content is added
            }
            Side::blob(e.id, e.mode.bits())
        }
        None => Side::missing(),
    }
}

/// The path remains under the root of the worktree: relative, without `..`, and no intermediate folder is a link
/// symbolic (git does not follow a link to reach a file followed).
fn is_inside_worktree(workdir: &std::path::Path, rela: &std::path::Path) -> bool {
    use std::path::Component;
    let mut cur = workdir.to_path_buf();
    let comps: Vec<Component<'_>> = rela.components().collect();
    for (i, c) in comps.iter().enumerate() {
        match c {
            Component::Normal(n) => cur.push(n),
            _ => return false, // absolute, `..`, `.` or Windows prefix
        }
        let last = i + 1 == comps.len();
        if !last
            && std::fs::symlink_metadata(&cur)
                .map(|m| m.file_type().is_symlink())
                .unwrap_or(false)
        {
            return false;
        }
    }
    !comps.is_empty()
}

/// worktree side: file, link or missing (a folder counts as missing).
fn worktree_side(
    repo: &gix::Repository,
    workdir: &std::path::Path,
    path: &BStr,
    index_mode: Option<u32>,
) -> Side {
    let Ok(rela) = gix::path::from_bstr(path) else {
        return Side::missing();
    };
    if !is_inside_worktree(workdir, &rela) {
        return Side::missing();
    }
    let full = workdir.join(rela);
    let Ok(meta) = std::fs::symlink_metadata(&full) else {
        return Side::missing();
    };
    let ft = meta.file_type();
    if ft.is_dir() {
        return Side::missing();
    }
    let mode = if ft.is_symlink() {
        0o120000
    } else {
        let file_mode = repo
            .config_snapshot()
            .boolean("core.fileMode")
            .unwrap_or(true);
        #[cfg(unix)]
        let exec = {
            use std::os::unix::fs::PermissionsExt;
            meta.permissions().mode() & 0o111 != 0
        };
        #[cfg(not(unix))]
        let exec = false;
        match index_mode {
            Some(m) if !file_mode && (m & 0o170000) == 0o100000 => m,
            _ if exec => 0o100755,
            _ => 0o100644,
        }
    };
    Side {
        id: None,
        mode: Some(mode),
        worktree: true,
        size: Some(meta.len()),
    }
}

fn tooled(bytes: u64, lines: u64, hard: bool) -> TooLarge {
    TooLarge {
        bytes,
        lines,
        hard_limit: hard,
    }
}

//
// diff_file
//

/// Cache key for an immutable source (`None`: never cached).
fn immutable_key(source: &DiffSource) -> Option<String> {
    match source {
        DiffSource::Commit { oid, parent } => Some(format!("commit:{oid}:{}", parent.unwrap_or(1))),
        DiffSource::Range { from, to } => Some(format!("range:{from}:{to}")),
        DiffSource::Stash { oid, part } => Some(format!("stash:{oid}:{part:?}")),
        _ => None,
    }
}

struct Resolved {
    old: Side,
    new: Side,
    old_path: Option<String>,
    /// `markers` view of a conflict: the worktree is displayed as is.
    plain: bool,
    /// The path as stored, see [`real_path`].
    path: BString,
}

/// How a diff is read.
#[derive(Debug, Clone, Copy)]
struct DiffOptions {
    /// Lifts the `tooLarge` limits (not the hard one).
    force: bool,
    /// Unchanged lines around each change.
    context: usize,
}

fn diff_blocking(
    h: &RepoHandle,
    path: &str,
    source: &DiffSource,
    force: bool,
    context: usize,
) -> AppResult<FileDiff> {
    let _span = tracing::info_span!("diff").entered();
    let cache_key = immutable_key(source).map(|s| diff_key(&s, path, force, context));
    if let Some(key) = &cache_key {
        let mut cache = lock_or_recover(&h.cache);
        cache.sync_shallow(&h.common_dir);
        if let Some(hit) = cache.get_diff(key) {
            return Ok((*hit).clone());
        }
    }
    let mut repo = if cache_key.is_some() {
        h.thread_repo()
    } else {
        fresh_repo(h)?
    };
    repo.object_cache_size_if_unset(16 * 1024 * 1024);
    let opts = DiffOptions { force, context };
    let diff = compute_diff(h, &repo, path, source, opts)?;
    if let Some(key) = cache_key {
        lock_or_recover(&h.cache).put_diff(key, Arc::new(diff.clone()));
    }
    Ok(diff)
}

fn resolve_sides(
    h: &RepoHandle,
    repo: &gix::Repository,
    path: &str,
    source: &DiffSource,
) -> AppResult<Resolved> {
    match source {
        DiffSource::Unstaged | DiffSource::Conflict { .. } => {
            Ok(resolve_worktree(h, repo, path, source))
        }
        DiffSource::Staged => resolve_staged(repo, path),
        DiffSource::Commit { oid, parent } => resolve_commit(repo, path, oid, *parent),
        DiffSource::Range { from, to } => resolve_range(repo, path, from, to),
        DiffSource::Stash { oid, part } => resolve_stash(repo, path, oid, *part),
    }
}

/// The index of `repo`, or an empty one when there is none (a repository without a commit, for one).
fn open_index(repo: &gix::Repository) -> gix::index::File {
    repo.open_index().unwrap_or_else(|_| {
        gix::index::File::from_state(
            gix::index::State::new(repo.object_hash()),
            repo.index_path(),
        )
    })
}

/// `unstaged` and `conflict`: a side of the index against the worktree file.
fn resolve_worktree(
    h: &RepoHandle,
    repo: &gix::Repository,
    path: &str,
    source: &DiffSource,
) -> Resolved {
    use gix::index::entry::Stage;
    let index = open_index(repo);
    let bpath = real_path(&index, path);
    let (old, plain) = match source {
        DiffSource::Unstaged => (
            index_side(&index, bpath.as_ref(), Stage::Unconflicted),
            false,
        ),
        DiffSource::Conflict {
            view: ConflictView::Ours,
        } => (index_side(&index, bpath.as_ref(), Stage::Ours), false),
        DiffSource::Conflict {
            view: ConflictView::Theirs,
        } => (index_side(&index, bpath.as_ref(), Stage::Theirs), false),
        _ => (Side::missing(), true),
    };
    let new = worktree_side(repo, &h.workdir, bpath.as_ref(), old.mode);
    Resolved {
        old,
        new,
        old_path: None,
        plain,
        path: bpath,
    }
}

/// `staged`: HEAD against the index.
fn resolve_staged(repo: &gix::Repository, path: &str) -> AppResult<Resolved> {
    let index = open_index(repo);
    let bpath = real_path(&index, path);
    let head_tree = repo.head_tree_id_or_empty().map_err(gix_err)?.detach();
    let mut old = tree_entry_side(repo, head_tree, bpath.as_ref())?;
    let new = index_side(
        &index,
        bpath.as_ref(),
        gix::index::entry::Stage::Unconflicted,
    );
    // File added to index: Rename detected against HEAD?
    let old_path = if !old.exists() && new.exists() && !new.is_gitlink() {
        staged_rename_source(repo, head_tree, &index, bpath.as_ref())?
    } else {
        None
    };
    if let Some(src) = &old_path {
        old = tree_entry_side(repo, head_tree, BStr::new(src.as_bytes()))?;
    }
    Ok(Resolved {
        old,
        new,
        old_path,
        plain: false,
        path: bpath,
    })
}

/// A commit against its `parent`-th parent (the first by default).
fn resolve_commit(
    repo: &gix::Repository,
    path: &str,
    oid: &str,
    parent: Option<u32>,
) -> AppResult<Resolved> {
    let id = resolve_commit_oid(repo, oid)?;
    let commit = find_commit(repo, id)?;
    let parents = parent_ids_of(repo, &commit);
    let n = parent.unwrap_or(1) as usize;
    if n == 0 || (n > parents.len() && !(parents.is_empty() && n == 1)) {
        return Err(AppError::invalid_argument_reason(
            "parent",
            "out-of-range",
            format!("The commit has no parent number {n}."),
        ));
    }
    let new_tree = commit_tree(repo, id)?;
    let old_tree = parents
        .get(n - 1)
        .map(|p| commit_tree(repo, *p))
        .transpose()?;
    tree_pair(repo, path, old_tree, Some(new_tree))
}

fn resolve_range(repo: &gix::Repository, path: &str, from: &str, to: &str) -> AppResult<Resolved> {
    let from = resolve_commit_oid(repo, from)?;
    let to = resolve_commit_oid(repo, to)?;
    tree_pair(
        repo,
        path,
        Some(commit_tree(repo, from)?),
        Some(commit_tree(repo, to)?),
    )
}

/// One part of a stash against the commit it was made on.
fn resolve_stash(
    repo: &gix::Repository,
    path: &str,
    oid: &str,
    part: StashPart,
) -> AppResult<Resolved> {
    let p = crate::read::refs::stash_parts(repo, oid)?;
    let base = commit_tree(repo, p.base)?;
    match part {
        StashPart::Worktree => tree_pair(repo, path, Some(base), Some(commit_tree(repo, p.stash)?)),
        StashPart::Index => {
            let idx = p
                .index
                .ok_or_else(|| AppError::not_found("stash", "This stash has no index."))?;
            tree_pair(repo, path, Some(base), Some(commit_tree(repo, idx)?))
        }
        StashPart::Untracked => {
            let u = p.untracked.ok_or_else(|| {
                AppError::not_found("stash", "This stash has no untracked files.")
            })?;
            tree_pair(repo, path, None, Some(commit_tree(repo, u)?))
        }
    }
}

/// Two trees: side of the path, with rename detection if the file is added.
fn tree_pair(
    repo: &gix::Repository,
    path: &str,
    old_tree: Option<gix::ObjectId>,
    new_tree: Option<gix::ObjectId>,
) -> AppResult<Resolved> {
    let bpath = BString::from(path);
    let side = |t: Option<gix::ObjectId>| -> AppResult<Side> {
        match t {
            Some(t) => tree_entry_side(repo, t, bpath.as_ref()),
            None => Ok(Side::missing()),
        }
    };
    let mut old = side(old_tree)?;
    let new = side(new_tree)?;
    let mut old_path = None;
    if !old.exists()
        && new.exists()
        && !new.is_gitlink()
        && let Some(ot) = old_tree
        && let Some(src) = rename_source(repo, ot, new_tree, &bpath)?
    {
        old = tree_entry_side(repo, ot, BStr::new(src.as_bytes()))?;
        old_path = Some(src);
    }
    Ok(Resolved {
        old,
        new,
        old_path,
        plain: false,
        path: bpath,
    })
}

/// Source of renaming (or copying) that produced `dest`, if trees detect one.
fn rename_source(
    repo: &gix::Repository,
    old_tree: gix::ObjectId,
    new_tree: Option<gix::ObjectId>,
    dest: &BString,
) -> AppResult<Option<String>> {
    let changes = raw_tree_changes(repo, Some(old_tree), new_tree, Renames::Configured)?;
    Ok(changes.into_iter().find_map(|c| match c {
        gix::diff::tree_with_rewrites::Change::Rewrite {
            source_location,
            location,
            ..
        } if location == *dest => Some(source_location.to_str_lossy().into_owned()),
        _ => None,
    }))
}

/// Source of the rename detected between HEAD and the index for `dest` (50% git threshold, such as status).
fn staged_rename_source(
    repo: &gix::Repository,
    head_tree: gix::ObjectId,
    index: &gix::index::File,
    dest: &BStr,
) -> AppResult<Option<String>> {
    use gix::status::tree_index::TrackRenames;
    let mut found: Option<String> = None;
    let res = repo.tree_index_status(
        head_tree.as_ref(),
        index,
        None,
        TrackRenames::Given(crate::read::status::rename_rewrites()),
        |change, _, _| {
            if let gix::diff::index::ChangeRef::Rewrite {
                source_location,
                location,
                ..
            } = change
                && location.as_ref() as &BStr == dest
            {
                found = Some(source_location.to_str_lossy().into_owned());
                return Ok(std::ops::ControlFlow::Break(()));
            }
            Ok(std::ops::ControlFlow::Continue(()))
        },
    );
    res.map_err(gix_err)?;
    Ok(found)
}

fn compute_diff(
    h: &RepoHandle,
    repo: &gix::Repository,
    path: &str,
    source: &DiffSource,
    opts: DiffOptions,
) -> AppResult<FileDiff> {
    let r = resolve_sides(h, repo, path, source)?;
    let in_conflict = matches!(source, DiffSource::Conflict { .. });
    if !r.old.exists() && !r.new.exists() && !in_conflict {
        return Err(AppError::not_found(
            "path",
            format!("File not found: {path}"),
        ));
    }
    let mut base = base_diff(path, &r);
    if !r.old.exists() && !r.new.exists() {
        // conflict resolved by file deletion: nothing to display
        return Ok(sealed(base));
    }
    // Submodule: No content, only the two oids.
    if r.old.is_gitlink() || r.new.is_gitlink() {
        base.submodule = Some(submodule_diff(h, &r, source));
        return Ok(sealed(base));
    }
    fill_content(&mut base, repo, h, &r, opts)?;
    Ok(sealed(base))
}

/// `diff` with its `hash`, the last thing computed.
fn sealed(mut diff: FileDiff) -> FileDiff {
    diff.hash = diff_hash(&diff);
    diff
}

/// The diff of `path` before any content is read: no hunk, and the modes only if they differ.
fn base_diff(path: &str, r: &Resolved) -> FileDiff {
    let mut base = FileDiff {
        path: path.to_string(),
        old_path: r.old_path.clone(),
        old_mode: None,
        new_mode: None,
        binary: false,
        lossy: false,
        too_large: None,
        old_size: None,
        new_size: None,
        hunks: Vec::new(),
        stats: DiffStats {
            added: 0,
            removed: 0,
        },
        hash: String::new(),
        submodule: None,
        lfs_pointer: None,
    };
    if let (Some(o), Some(n)) = (r.old.mode, r.new.mode)
        && o != n
    {
        base.old_mode = Some(o);
        base.new_mode = Some(n);
    }
    base
}

/// Size of a side known without reading its content (object header, file metadata).
fn side_size(repo: &gix::Repository, side: &Side) -> Option<u64> {
    if !side.exists() {
        return None;
    }
    side.size.or_else(|| {
        side.id
            .and_then(|id| repo.find_header(id).ok().map(|hd| hd.size()))
    })
}

/// The content of both sides, converted "to git" (filters, CRLF) by the gix pipeline.
fn resource_cache(
    repo: &gix::Repository,
    h: &RepoHandle,
    r: &Resolved,
) -> AppResult<gix::diff::blob::Platform> {
    let roots = WorktreeRoots {
        old_root: None,
        new_root: r.new.worktree.then(|| h.workdir.clone()),
    };
    let mut platform = repo
        .diff_resource_cache(Mode::ToGit, roots)
        .map_err(gix_err)?;
    platform
        .set_resource(
            r.old.id,
            r.old.kind(),
            r.path.as_ref(),
            gix::diff::blob::ResourceKind::OldOrSource,
            &repo.objects,
        )
        .map_err(gix_err)?;
    platform
        .set_resource(
            r.new.id,
            r.new.kind(),
            r.path.as_ref(),
            gix::diff::blob::ResourceKind::NewOrDestination,
            &repo.objects,
        )
        .map_err(gix_err)?;
    Ok(platform)
}

/// The sizes, the verdict (binary, `tooLarge`, LFS pointer) and the hunks of a file with text or binary content.
fn fill_content(
    base: &mut FileDiff,
    repo: &gix::Repository,
    h: &RepoHandle,
    r: &Resolved,
    opts: DiffOptions,
) -> AppResult<()> {
    use gix::diff::blob::platform::{prepare_diff::Operation, resource::Data};
    // Known sizes without reading the content (object header, file metadata).
    let (old_size, new_size) = (side_size(repo, &r.old), side_size(repo, &r.new));
    base.old_size = old_size;
    base.new_size = new_size;
    let max_size = old_size.unwrap_or(0).max(new_size.unwrap_or(0));
    if max_size > HARD_LIMIT_BYTES {
        // A binary remains a binary, regardless of its size: we test it before talking about `tooLarge`.
        let (binary, lines) = probe_large(repo, h, r, max_size);
        if binary {
            base.binary = true;
        } else {
            base.too_large = Some(tooled(max_size, lines, true));
        }
        return Ok(());
    }

    // Binary by attribute or byte NUL.
    let mut platform = resource_cache(repo, h, r)?;
    let prepared = platform
        .prepare_diff()
        .map_err(|_| AppError::not_found("path", format!("File not found: {}", base.path)))?;
    let size_from = |d: Data<'_>| -> Option<u64> {
        match d {
            Data::Missing => None,
            Data::Buffer { buf, .. } => Some(buf.len() as u64),
            Data::Binary { size } => Some(size),
        }
    };
    base.old_size = size_from(prepared.old.data).or(base.old_size);
    base.new_size = size_from(prepared.new.data).or(base.new_size);
    if matches!(prepared.operation, Operation::SourceOrDestinationIsBinary) {
        base.binary = true;
        return Ok(());
    }
    let old_bytes = prepared.old.data.as_slice().unwrap_or(&[]);
    let new_bytes = prepared.new.data.as_slice().unwrap_or(&[]);
    apply_content(base, old_bytes, new_bytes, r.plain, opts);
    Ok(())
}

/// What the bytes of both sides say: binary, LFS pointer, `tooLarge`, else the hunks.
fn apply_content(
    base: &mut FileDiff,
    old_bytes: &[u8],
    new_bytes: &[u8],
    plain: bool,
    opts: DiffOptions,
) {
    if looks_binary(old_bytes) || looks_binary(new_bytes) {
        base.binary = true;
        return;
    }
    if is_lfs_pointer(old_bytes) || is_lfs_pointer(new_bytes) {
        base.lfs_pointer = Some(true);
    }

    let bytes = (old_bytes.len() as u64).max(new_bytes.len() as u64);
    let lines = count_lines(old_bytes).max(count_lines(new_bytes));
    if !opts.force && (bytes > TOO_LARGE_BYTES || lines > TOO_LARGE_LINES) {
        base.too_large = Some(tooled(bytes, lines, false));
        return;
    }

    // Lines are shown with `from_utf8_lossy`: an invalid byte (Latin-1 `\xe9`...) would come back as U+FFFD
    // in a hunk patch, so hunk actions are refused on such a file (`hunk_locked`).
    base.lossy = std::str::from_utf8(old_bytes).is_err() || std::str::from_utf8(new_bytes).is_err();
    if plain {
        base.hunks = build_plain_hunk(new_bytes);
    } else {
        let (hunks, stats) = build_hunks(old_bytes, new_bytes, opts.context);
        base.hunks = hunks;
        base.stats = stats;
    }
}

/// File beyond the hard limit: `(binary, lines)` without drawing more than necessary. Binary = byte NUL in
/// The first 8 000 bytes on one side. Up to 64 Mio is read the whole side (line count); beyond, only the
/// start is read (worktree) or side is ignored (blob: gix does not read partially) and `lines` is 0.
fn probe_large(repo: &gix::Repository, h: &RepoHandle, r: &Resolved, max_size: u64) -> (bool, u64) {
    use std::io::Read;
    const COUNT_CAP: u64 = 64 * 1024 * 1024;
    let probe_side = |s: &Side| -> (bool, u64) {
        if !s.exists() {
            return (false, 0);
        }
        if s.worktree {
            let Ok(rela) = gix::path::from_bstr(r.path.as_bstr()) else {
                return (false, 0);
            };
            let full = h.workdir.join(rela);
            if s.size.unwrap_or(0) > COUNT_CAP {
                let mut head = vec![0u8; BINARY_PROBE];
                let n = std::fs::File::open(&full)
                    .and_then(|mut f| f.read(&mut head))
                    .unwrap_or(0);
                return (looks_binary(&head[..n]), 0);
            }
            return std::fs::read(&full)
                .map(|d| (looks_binary(&d), count_lines(&d)))
                .unwrap_or((false, 0));
        }
        if s.size.unwrap_or(max_size) > COUNT_CAP {
            return (false, 0);
        }
        s.id.and_then(|id| repo.find_object(id).ok())
            .map(|o| (looks_binary(&o.data), count_lines(&o.data)))
            .unwrap_or((false, 0))
    };
    let (ob, ol) = probe_side(&r.old);
    let (nb, nl) = probe_side(&r.new);
    (ob || nb, ol.max(nl))
}

fn submodule_diff(h: &RepoHandle, r: &Resolved, source: &DiffSource) -> SubmoduleDiff {
    let (old, new) = (&r.old, &r.new);
    let old_oid = old
        .is_gitlink()
        .then(|| old.id.map(|i| i.to_string()))
        .flatten();
    let mut new_oid = new
        .is_gitlink()
        .then(|| new.id.map(|i| i.to_string()))
        .flatten();
    let mut dirty = false;
    if matches!(source, DiffSource::Unstaged) {
        // worktree side : HEAD of submodule extracted, and sound state worktree
        let sub = gix::path::from_bstr(r.path.as_bstr())
            .ok()
            .and_then(|rela| gix::open(h.workdir.join(rela)).ok());
        if let Some(sub) = sub {
            new_oid = sub.head_id().ok().map(|i| i.to_string());
            dirty = sub.is_dirty().unwrap_or(false);
        } else {
            new_oid = None;
        }
    }
    SubmoduleDiff {
        old_oid,
        new_oid,
        dirty,
    }
}

//
// Trees: list of files of a commit, a range or a stash
//

/// Detection of renamings of a tree comparison.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Renames {
    /// None.
    Off,
    /// According to the user config (`diff.renames`): 50 % renames, only copies if configured.
    Configured,
}

pub(crate) fn raw_tree_changes(
    repo: &gix::Repository,
    old: Option<gix::ObjectId>,
    new: Option<gix::ObjectId>,
    renames: Renames,
) -> AppResult<Vec<gix::diff::tree_with_rewrites::Change>> {
    let old_tree = old
        .map(|id| repo.find_tree(id))
        .transpose()
        .map_err(gix_err)?;
    let new_tree = new
        .map(|id| repo.find_tree(id))
        .transpose()
        .map_err(gix_err)?;
    let options: Option<gix::diff::Options> = match renames {
        Renames::Configured => None,
        Renames::Off => Some(gix::diff::Options::default()),
    };
    repo.diff_tree_to_tree(old_tree.as_ref(), new_tree.as_ref(), options)
        .map_err(gix_err)
}

pub(crate) fn mode_class(mode: u32) -> u32 {
    mode & 0o170000
}

/// `(binary, (additions, deletions))` of a file of a tree comparison.
type BlobStats = (bool, Option<(u32, u32)>);

/// `(binaire, taille)` of a blob and, if both sides are text of at most [`TOO_LARGE_BYTES`], additions /
/// deletions.
pub(crate) fn blob_stats(
    repo: &gix::Repository,
    old: Option<gix::ObjectId>,
    new: Option<gix::ObjectId>,
) -> BlobStats {
    // The content of a side: empty when the side is absent, `None` when it cannot be read or is too big (neither
    // binary nor counters).
    let read = |id: Option<gix::ObjectId>| -> Option<Vec<u8>> {
        let Some(id) = id else {
            return Some(Vec::new());
        };
        let size = repo.find_header(id).ok()?.size();
        if size > HARD_LIMIT_BYTES {
            return None;
        }
        Some(repo.find_object(id).ok()?.detach().data)
    };
    let (Some(o), Some(n)) = (read(old), read(new)) else {
        return (false, None);
    };
    if looks_binary(&o) || looks_binary(&n) {
        return (true, None);
    }
    if o.len() as u64 > TOO_LARGE_BYTES || n.len() as u64 > TOO_LARGE_BYTES {
        return (false, None); // `tooLarge` in the diff viewer: the diff is not worth computing for a counter
    }
    let input = InternedInput::new(&o[..], &n[..]);
    let diff = Diff::compute(Algorithm::Histogram, &input);
    (false, Some((diff.count_additions(), diff.count_removals())))
}

/// Files modified between two trees (`None` = empty tree), sorted by path. Ceiling to [`MAX_COMMIT_FILES`]:
/// Boolean is `true` if the list has been truncated.
pub fn tree_changes(
    repo: &gix::Repository,
    old: Option<gix::ObjectId>,
    new: Option<gix::ObjectId>,
    renames: Renames,
) -> AppResult<(Vec<FileChange>, bool)> {
    let (files, truncated, _) =
        tree_changes_cancellable(repo, old, new, renames, &AtomicBool::new(false))?;
    Ok((files, truncated))
}

/// Below, the line counts of a file list are computed on the calling thread.
const STATS_PARALLEL_MIN: usize = 32;
/// Threads of the line counts of a large file list.
const MAX_STATS_THREADS: usize = 8;
/// gix object cache of each line count thread (the blobs of a commit are rarely read twice).
const STATS_THREAD_CACHE_BYTES: usize = 4 * 1024 * 1024;

struct Row {
    path: BString,
    fc: FileChange,
    submodule: bool,
    old_id: Option<gix::ObjectId>,
    new_id: Option<gix::ObjectId>,
}

/// One side of an entry of a tree comparison: its mode and its object.
type EntrySide = Option<(gix::object::tree::EntryMode, gix::ObjectId)>;

/// An entry of a tree comparison, flattened out of the `Change` of gix.
struct RawChange {
    path: BString,
    old_path: Option<BString>,
    kind: ChangeKind,
    old: EntrySide,
    new: EntrySide,
}

/// A change of mode class (file, link, ...) is a type change, any other modification a plain one.
fn modification_kind(
    previous: gix::object::tree::EntryMode,
    current: gix::object::tree::EntryMode,
) -> ChangeKind {
    if mode_class(previous.value() as u32) != mode_class(current.value() as u32) {
        ChangeKind::Typechange
    } else {
        ChangeKind::Modified
    }
}

fn flatten(change: gix::diff::tree_with_rewrites::Change) -> RawChange {
    use gix::diff::tree_with_rewrites::Change;
    let plain = |path: BString, kind: ChangeKind, old: EntrySide, new: EntrySide| RawChange {
        path,
        old_path: None,
        kind,
        old,
        new,
    };
    match change {
        Change::Addition {
            location,
            entry_mode,
            id,
            ..
        } => plain(location, ChangeKind::Added, None, Some((entry_mode, id))),
        Change::Deletion {
            location,
            entry_mode,
            id,
            ..
        } => plain(location, ChangeKind::Deleted, Some((entry_mode, id)), None),
        Change::Modification {
            location,
            previous_entry_mode,
            previous_id,
            entry_mode,
            id,
        } => {
            let kind = modification_kind(previous_entry_mode, entry_mode);
            let old = Some((previous_entry_mode, previous_id));
            plain(location, kind, old, Some((entry_mode, id)))
        }
        Change::Rewrite {
            source_location,
            source_entry_mode,
            source_id,
            location,
            entry_mode,
            id,
            copy,
            ..
        } => RawChange {
            path: location,
            old_path: Some(source_location),
            kind: if copy {
                ChangeKind::Copied
            } else {
                ChangeKind::Renamed
            },
            old: Some((source_entry_mode, source_id)),
            new: Some((entry_mode, id)),
        },
    }
}

/// The row of a changed file; `None` for a tree entry (its files are listed separately).
fn row_of(change: gix::diff::tree_with_rewrites::Change) -> Option<Row> {
    let c = flatten(change);
    let mode_of = |side: &EntrySide| side.as_ref().map(|(mode, _)| mode.value() as u32);
    let (old_mode, new_mode) = (mode_of(&c.old), mode_of(&c.new));
    if old_mode == Some(0o040000) || new_mode == Some(0o040000) {
        return None;
    }
    let submodule = old_mode == Some(MODE_COMMIT) || new_mode == Some(MODE_COMMIT);
    Some(Row {
        fc: FileChange {
            path: c.path.to_str_lossy().into_owned(),
            old_path: c.old_path.map(|p| p.to_str_lossy().into_owned()),
            change: c.kind,
            additions: None,
            deletions: None,
            binary: false,
            submodule: submodule.then_some(true),
        },
        path: c.path,
        submodule,
        old_id: c.old.map(|(_, id)| id),
        new_id: c.new.map(|(_, id)| id),
    })
}

/// [`tree_changes`] whose line counts stop as soon as `cancel` is raised: the files not yet counted keep
/// `additions` / `deletions` at `None`. Third boolean: `true` if every count was computed (result cacheable).
pub fn tree_changes_cancellable(
    repo: &gix::Repository,
    old: Option<gix::ObjectId>,
    new: Option<gix::ObjectId>,
    renames: Renames,
    cancel: &AtomicBool,
) -> AppResult<(Vec<FileChange>, bool, bool)> {
    let changes = raw_tree_changes(repo, old, new, renames)?;
    let mut rows: Vec<Row> = changes.into_iter().filter_map(row_of).collect();
    rows.sort_by(|a, b| a.path.cmp(&b.path));
    let truncated = rows.len() > MAX_COMMIT_FILES;
    rows.truncate(MAX_COMMIT_FILES);
    let complete = fill_stats(repo, &mut rows, cancel);
    Ok((
        rows.into_iter().map(|r| r.fc).collect(),
        truncated,
        complete,
    ))
}

/// Binary flag and line counts of `rows` (submodules excepted), spread over threads beyond
/// [`STATS_PARALLEL_MIN`] files (model `scan_parallel` of `log.rs`). `false` if `cancel` stopped the work.
fn fill_stats(repo: &gix::Repository, rows: &mut [Row], cancel: &AtomicBool) -> bool {
    let jobs: Vec<usize> = (0..rows.len()).filter(|i| !rows[*i].submodule).collect();
    let apply = |r: &mut Row, (binary, counts): BlobStats| {
        r.fc.binary = binary;
        if let Some((add, del)) = counts {
            r.fc.additions = Some(add);
            r.fc.deletions = Some(del);
        }
    };
    let threads = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1)
        .clamp(1, MAX_STATS_THREADS)
        .min(jobs.len().div_ceil(STATS_PARALLEL_MIN / 2).max(1));
    if jobs.len() < STATS_PARALLEL_MIN || threads == 1 {
        for i in jobs {
            if cancel.load(Ordering::Relaxed) {
                return false;
            }
            let stats = blob_stats(repo, rows[i].old_id, rows[i].new_id);
            apply(&mut rows[i], stats);
        }
        return true;
    }
    let ids: Vec<BlobIds> = jobs
        .iter()
        .map(|i| (rows[*i].old_id, rows[*i].new_id))
        .collect();
    let results = parallel_blob_stats(repo, &ids, threads, cancel);
    let mut done = 0;
    for (k, stats) in results.into_iter().flatten() {
        apply(&mut rows[jobs[k]], stats);
        done += 1;
    }
    done == jobs.len()
}

/// The old and the new blob of a file of a tree comparison.
type BlobIds = (Option<gix::ObjectId>, Option<gix::ObjectId>);

/// [`blob_stats`] of each of `ids` on `threads` threads sharing a counter of jobs: per thread, the `(index in ids,
/// stats)` it computed. A thread that panicked is logged and counts for nothing: its files stay uncounted.
fn parallel_blob_stats(
    repo: &gix::Repository,
    ids: &[BlobIds],
    threads: usize,
    cancel: &AtomicBool,
) -> Vec<Vec<(usize, BlobStats)>> {
    // `gix::Repository` is not `Sync`: one thread-local repository per thread, from the same shared handle
    let shared = repo.clone().into_sync();
    let next = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        let workers: Vec<_> = (0..threads)
            .map(|_| {
                let (shared, next) = (&shared, &next);
                scope.spawn(move || {
                    let mut repo = shared.to_thread_local();
                    repo.object_cache_size_if_unset(STATS_THREAD_CACHE_BYTES);
                    let mut out = Vec::new();
                    loop {
                        let k = next.fetch_add(1, Ordering::Relaxed);
                        if k >= ids.len() || cancel.load(Ordering::Relaxed) {
                            break;
                        }
                        out.push((k, blob_stats(&repo, ids[k].0, ids[k].1)));
                    }
                    out
                })
            })
            .collect();
        workers
            .into_iter()
            .map(|w| {
                w.join().unwrap_or_else(|_| {
                    tracing::warn!("A line count thread panicked: its files keep no counts");
                    Vec::new()
                })
            })
            .collect()
    })
}

//
// commit_details
//

pub(crate) fn signature_of(sig: gix::actor::SignatureRef<'_>) -> Signature {
    let time = sig.time().unwrap_or_else(|e| {
        tracing::debug!(error = %e, "Unreadable signature time, read as the epoch");
        Default::default()
    });
    Signature {
        name: sig.name.to_str_lossy().into_owned(),
        email: sig.email.to_str_lossy().into_owned(),
        time: time.seconds,
        offset_minutes: time.offset / 60,
    }
}

/// Details of a commit: files against the first parent (including merges) or against `against`.
pub fn commit_details_blocking(
    h: &RepoHandle,
    oid: &str,
    against: Option<&str>,
) -> AppResult<Arc<CommitDetails>> {
    let _span = tracing::info_span!("commit_details").entered();
    let key = commit_key(oid, against);
    {
        let mut cache = lock_or_recover(&h.cache);
        cache.sync_shallow(&h.common_dir);
        if let Some(hit) = cache.commits.get(&key).cloned() {
            return Ok(hit);
        }
    }
    let mut repo = h.thread_repo();
    repo.object_cache_size_if_unset(16 * 1024 * 1024);
    let id = resolve_commit_oid(&repo, oid)?;
    let commit = find_commit(&repo, id)?;
    let parents = parent_ids_of(&repo, &commit);
    let tree = commit.tree_id().map_err(gix_err)?.detach();
    let old_tree = match against {
        Some(a) => Some(commit_tree(&repo, resolve_commit_oid(&repo, a)?)?),
        None => parents
            .first()
            .map(|p| commit_tree(&repo, *p))
            .transpose()?,
    };
    // a newer request supersedes this one: its line counts stop and the result is not cached
    let cancel = h.supersede_commit_stats();
    let (files, truncated, complete) =
        tree_changes_cancellable(&repo, old_tree, Some(tree), Renames::Configured, &cancel)?;
    let author = signature_of(commit.author().map_err(gix_err)?);
    let committer = signature_of(commit.committer().map_err(gix_err)?);
    let message = commit
        .message_raw_sloppy()
        .to_str_lossy()
        .trim_end()
        .to_string();
    let details = Arc::new(CommitDetails {
        oid: id.to_string(),
        parents: parents.iter().map(|p| p.to_string()).collect(),
        tree: tree.to_string(),
        author,
        committer,
        message,
        files,
        truncated,
    });
    if complete {
        lock_or_recover(&h.cache).commits.put(key, details.clone());
    }
    Ok(details)
}

//
// Tests unitaires
//

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(h: &Hunk) -> String {
        h.lines
            .iter()
            .map(|l| match l.kind {
                DiffLineKind::Ctx => 'c',
                DiffLineKind::Add => '+',
                DiffLineKind::Del => '-',
                DiffLineKind::Noeol => '\\',
            })
            .collect()
    }

    fn numbered(n: usize) -> String {
        (1..=n).map(|i| format!("line {i}\n")).collect()
    }

    #[test]
    fn commit_not_found_messages_are_english() {
        let e = parse_oid("zzz").unwrap_err();
        assert_eq!(e.code_str(), "NOT_FOUND");
        assert_eq!(e.message, "Commit not found: zzz");
        let e = commit_not_found(gix::ObjectId::null(gix::hash::Kind::Sha1));
        assert!(
            e.message.starts_with("Commit not found: 0000000"),
            "{}",
            e.message
        );
    }

    #[test]
    fn single_change_has_three_lines_of_context() {
        let old = numbered(20);
        let new = old.replace("line 10\n", "LINE 10\n");
        let (hunks, stats) = build_hunks(old.as_bytes(), new.as_bytes(), 3);
        assert_eq!((stats.added, stats.removed), (1, 1));
        assert_eq!(hunks.len(), 1);
        let h = &hunks[0];
        assert_eq!(
            (h.old_start, h.old_lines, h.new_start, h.new_lines),
            (7, 7, 7, 7)
        );
        assert_eq!(h.header, "@@ -7,7 +7,7 @@ line 6");
        assert_eq!(kinds(h), "ccc-+ccc");
        assert_eq!((h.lines[3].old_no, h.lines[3].new_no), (Some(10), None));
        assert_eq!((h.lines[4].old_no, h.lines[4].new_no), (None, Some(10)));
        assert_eq!(h.lines[4].text, "LINE 10");
    }

    #[test]
    fn nearby_changes_merge_into_one_hunk_and_far_ones_split() {
        let old = numbered(40);
        // changes to lines 10 and 17: 6 lines unchanged between them  → one hunk
        let near = old.replace("line 10\n", "A\n").replace("line 17\n", "B\n");
        let (hunks, _) = build_hunks(old.as_bytes(), near.as_bytes(), 3);
        assert_eq!(hunks.len(), 1);
        // lines 10 and 18: 7 lines unchanged → two hunks
        let far = old.replace("line 10\n", "A\n").replace("line 18\n", "B\n");
        let (hunks, _) = build_hunks(old.as_bytes(), far.as_bytes(), 3);
        assert_eq!(hunks.len(), 2);
        assert_eq!((hunks[0].old_start, hunks[0].old_lines), (7, 7));
        assert_eq!((hunks[1].old_start, hunks[1].old_lines), (15, 7));
    }

    #[test]
    fn additions_and_deletions_at_file_edges() {
        let (hunks, stats) = build_hunks(b"", b"a\nb\nc\n", 3);
        assert_eq!((stats.added, stats.removed), (3, 0));
        assert_eq!(hunks[0].header, "@@ -0,0 +1,3 @@");
        assert_eq!(kinds(&hunks[0]), "+++");
        let (hunks, _) = build_hunks(b"a\nb\n", b"", 3);
        assert_eq!(hunks[0].header, "@@ -1,2 +0,0 @@");
        let (hunks, _) = build_hunks(b"", b"", 3);
        assert!(hunks.is_empty());
        let (hunks, _) = build_hunks(b"same\n", b"same\n", 3);
        assert!(hunks.is_empty());
    }

    #[test]
    fn single_line_ranges_omit_the_count() {
        let (hunks, _) = build_hunks(b"a\n", b"b\n", 3);
        assert_eq!(hunks[0].header, "@@ -1 +1 @@");
    }

    #[test]
    fn missing_final_newline_gets_a_noeol_marker() {
        // last line modified, without \n on both sides
        let (hunks, _) = build_hunks(b"a\nb", b"a\nc", 3);
        assert_eq!(kinds(&hunks[0]), "c-\\+\\");
        // only the old side loses its \n
        let (hunks, _) = build_hunks(b"a\nb", b"a\nb\n", 3);
        assert_eq!(kinds(&hunks[0]), "c-\\+");
        // unchanged line without \n on both sides: context and marker
        let (hunks, _) = build_hunks(b"x\na\nlast", b"y\na\nlast", 3);
        assert_eq!(kinds(&hunks[0]), "-+cc\\");
        assert_eq!(
            hunks[0].lines.last().unwrap().text,
            "\\ No newline at end of file"
        );
        assert_eq!(
            (
                hunks[0].lines.last().unwrap().old_no,
                hunks[0].lines.last().unwrap().new_no
            ),
            (None, None)
        );
    }

    #[test]
    fn crlf_lines_keep_their_carriage_return_and_only_changed_lines_differ() {
        let old = "a\r\nb\r\nc\r\n";
        let new = "a\r\nB\r\nc\r\n";
        let (hunks, stats) = build_hunks(old.as_bytes(), new.as_bytes(), 3);
        assert_eq!((stats.added, stats.removed), (1, 1));
        assert_eq!(kinds(&hunks[0]), "c-+c");
        assert_eq!(hunks[0].lines[1].text, "b\r");
        assert_eq!(hunks[0].lines[2].text, "B\r");
    }

    #[test]
    fn funcname_is_the_last_alpha_line_before_the_hunk() {
        let mut old = String::from("fn main() {\n    a;\n");
        for i in 0..20 {
            old.push_str(&format!("    x{i};\n"));
        }
        old.push_str("}\n");
        let new = old.replace("    x15;\n", "    y15;\n");
        let (hunks, _) = build_hunks(old.as_bytes(), new.as_bytes(), 3);
        assert_eq!(hunks[0].header, "@@ -15,7 +15,7 @@ fn main() {");
    }

    #[test]
    fn plain_hunk_lists_every_line_as_context() {
        let hunks = build_plain_hunk(b"a\n<<<<<<< HEAD\nb\n=======\nc\n>>>>>>> x\n");
        assert_eq!(hunks.len(), 1);
        assert_eq!(hunks[0].header, "@@ -1,6 +1,6 @@");
        assert!(hunks[0].lines.iter().all(|l| l.kind == DiffLineKind::Ctx));
        assert_eq!(hunks[0].lines[1].text, "<<<<<<< HEAD");
        assert!(build_plain_hunk(b"").is_empty());
    }

    #[test]
    fn binary_and_lfs_detection() {
        assert!(looks_binary(b"ab\0cd"));
        assert!(!looks_binary(b"simple text"));
        let mut big = vec![b'a'; 9000];
        big.push(0);
        assert!(!looks_binary(&big), "NUL beyond the first 8000 bytes: text");
        assert!(is_lfs_pointer(
            b"version https://git-lfs.github.com/spec/v1\noid sha256:4d7a2146\nsize 12345\n"
        ));
        assert!(!is_lfs_pointer(
            b"version https://git-lfs.github.com/spec/v1\n"
        ));
        assert!(!is_lfs_pointer(b"autre chose\n"));
        assert_eq!(count_lines(b"a\nb\n"), 2);
        assert_eq!(count_lines(b"a\nb"), 2);
        assert_eq!(count_lines(b""), 0);
    }

    fn sample_diff() -> FileDiff {
        let old = numbered(30);
        let new = old
            .replace("line 5\n", "FIVE\n")
            .replace("line 25\n", "TWENTY-FIVE\n");
        let (hunks, stats) = build_hunks(old.as_bytes(), new.as_bytes(), 3);
        let mut d = FileDiff {
            path: "dir/f.txt".into(),
            old_path: None,
            old_mode: None,
            new_mode: None,
            binary: false,
            lossy: false,
            too_large: None,
            old_size: None,
            new_size: None,
            hunks,
            stats,
            hash: String::new(),
            submodule: None,
            lfs_pointer: None,
        };
        d.hash = diff_hash(&d);
        d
    }

    #[test]
    fn hunk_patch_has_headers_and_only_the_selected_hunk() {
        let d = sample_diff();
        assert_eq!(d.hunks.len(), 2);
        let p = hunk_to_patch(&d, 1);
        let header = concat!(
            "diff --git a/dir/f.txt b/dir/f.txt\n",
            "--- a/dir/f.txt\n",
            "+++ b/dir/f.txt\n",
            "@@ -22,7 +22,7 @@",
        );
        assert!(p.starts_with(header), "{p}");
        assert!(p.contains("-line 25\n+TWENTY-FIVE\n"));
        assert!(!p.contains("FIVE\n+") && !p.contains("-line 5\n"));
        assert!(p.ends_with('\n'));
        assert_eq!(hunk_to_patch(&d, 7), "");
        assert!(diff_to_patch(&d).contains("-line 5\n+FIVE\n"));
    }

    #[test]
    fn patch_quotes_special_paths_and_tabs_names_with_spaces() {
        let mut d = sample_diff();
        d.path = "dir avec espace/é.txt".into();
        let p = hunk_to_patch(&d, 0);
        let header = concat!(
            "diff --git a/dir avec espace/é.txt b/dir avec espace/é.txt\n",
            "--- a/dir avec espace/é.txt\t\n",
            "+++ b/dir avec espace/é.txt\t\n",
        );
        assert!(p.starts_with(header), "{p}");
        d.path = "a\"b.txt".into();
        let p = hunk_to_patch(&d, 0);
        assert!(
            p.starts_with("diff --git \"a/a\\\"b.txt\" \"b/a\\\"b.txt\"\n"),
            "{p}"
        );
    }

    #[test]
    fn hash_changes_with_any_hunk_content() {
        let a = sample_diff();
        let mut b = sample_diff();
        assert_eq!(a.hash, diff_hash(&b));
        b.hunks[1].lines[3].text.push('x');
        assert_ne!(a.hash, diff_hash(&b));
        assert_eq!(a.hash.len(), 16);
    }
}
