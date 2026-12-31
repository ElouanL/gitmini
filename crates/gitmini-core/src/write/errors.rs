//! Git output match → `AppError` . Pure function, tested with
//! true git stderr. The state rule of §7.3 (CONFLICT) is applied by the command layer.
use std::sync::OnceLock;

use regex::Regex;
use serde_json::json;

use crate::error::{AppError, ErrorCode};
use crate::write::runner::{GitOutput, RunOpts, STDERR_TAIL, tail};

struct Patterns {
    untracked: Regex,
    dirty: Regex,
    dirty_entry: Regex,
    identity: Regex,
    auth_403: Regex,
    host_key: Regex,
    publickey: Regex,
    auth_creds: Regex,
    rejected_stale: Regex,
    rejected_nff: Regex,
    not_ff: Regex,
    lock: Regex,
    dubious: Regex,
    checked_out: Regex,
    network: Regex,
    remote_rejected: Regex,
    index_conflict: Regex,
    patch_failed: Regex,
    url: Regex,
}

impl Patterns {
    fn compile() -> Result<Self, regex::Error> {
        let ci = |s: &str| Regex::new(&format!("(?i){s}"));
        Ok(Self {
            untracked: ci(
                r"untracked working tree files would be overwritten|already exists, no checkout",
            )?,
            dirty: ci(concat!(
                r"would be overwritten by (merge|checkout)|",
                r"Please commit your changes or stash them|You have unstaged changes",
            ))?,
            dirty_entry: ci(r"Entry '(.+)' not uptodate\. Cannot merge\.")?,
            identity: ci(r"Please tell me who you are|Author identity unknown|empty ident name")?,
            auth_403: ci(r"returned error: 403")?,
            host_key: ci(r"Host key verification failed")?,
            publickey: ci(r"Permission denied \(publickey")?,
            auth_creds: ci(
                r"Authentication failed|could not read Username|terminal prompts disabled",
            )?,
            rejected_stale: ci(
                r"\[rejected\].*\((stale info|remote ref updated since checkout)\)",
            )?,
            rejected_nff: ci(r"\[rejected\].*\((non-fast-forward|fetch first)\)")?,
            not_ff: ci(r"Not possible to fast-forward")?,
            lock: ci(r"Unable to create '(?P<lock>[^']+\.lock)': File exists")?,
            dubious: ci(r"detected dubious ownership")?,
            checked_out: ci(concat!(
                r"(is already checked out|is already used by worktree|used by worktree|checked out)",
                r" at '(?P<path>[^']+)'",
            ))?,
            network: ci(concat!(
                r"Could not resolve host|Connection timed out|Failed to connect|",
                r"Operation too slow|Could not read from remote repository",
            ))?,
            remote_rejected: Regex::new(r"(?i)\[remote rejected\] .* \((?P<reason>.*)\)")?,
            index_conflict: ci(r"Conflicts in index\. Try without --index")?,
            patch_failed: ci(r"patch does not apply|patch failed")?,
            url: Regex::new(r"'(?P<url>https?://[^'\s]+)'")?,
        })
    }
}

/// The compiled patterns, or the internal error that a built-in pattern which does not compile amounts to.
fn patterns() -> Result<&'static Patterns, AppError> {
    static P: OnceLock<Result<Patterns, regex::Error>> = OnceLock::new();
    P.get_or_init(Patterns::compile).as_ref().map_err(|e| {
        AppError::internal(format!(
            "A built-in git error pattern does not compile: {e}"
        ))
    })
}

/// Paths listed by git: lines indented by a tab (20 first for `DIRTY_WORKTREE`).
pub fn tab_indented_paths(stderr: &str) -> Vec<String> {
    stderr
        .lines()
        .filter_map(|l| l.strip_prefix('\t').map(|s| s.trim_end().to_string()))
        .filter(|s| !s.is_empty())
        .collect()
}

/// What a failure is matched against: the patterns, the options of the command, and the stderr with the tail of it
/// that goes in `details`.
struct Failure<'a> {
    pat: &'a Patterns,
    opts: &'a RunOpts,
    stderr: &'a str,
    stderr_tail: &'a str,
}

/// One row of the table of §7.2: the error it maps to, or `None` when the failure is not of its kind.
type Step = fn(&Failure<'_>) -> Option<AppError>;

/// The table of §7.2 in the order it applies (the order-specific cases first): the first step that
/// recognises the failure wins.
const STEPS: &[Step] = &[
    command_specific,
    untracked,
    dirty,
    identity,
    auth,
    rejected_update,
    lock,
    dubious,
    checked_out,
    network,
];

/// Translates a git failure (code and 0). `args` = logical arguments (without `-c` prefix), never token.
pub fn map_failure(args: &[String], out: &GitOutput, opts: &RunOpts) -> AppError {
    let pat = match patterns() {
        Ok(pat) => pat,
        Err(e) => return e,
    };
    let failure = Failure {
        pat,
        opts,
        stderr: &out.stderr,
        stderr_tail: tail(&out.stderr, STDERR_TAIL),
    };
    STEPS
        .iter()
        .find_map(|step| step(&failure))
        .unwrap_or_else(|| failure.other(out.code, args))
}

/// Order-specific cases, tested before the table.
fn command_specific(f: &Failure<'_>) -> Option<AppError> {
    let command = f.opts.command.unwrap_or("");
    if matches!(command, "stash_apply" | "stash_pop") && f.pat.index_conflict.is_match(f.stderr) {
        return Some(
            AppError::new(
                ErrorCode::IndexConflict,
                "The index cannot be restored: try again without restoring the index.",
            )
            .with_details(json!({})),
        );
    }
    if matches!(command, "stage_hunk" | "unstage_hunk" | "discard_hunk")
        && f.pat.patch_failed.is_match(f.stderr)
    {
        return Some(AppError::stale("diff"));
    }
    None
}

/// 1.
fn untracked(f: &Failure<'_>) -> Option<AppError> {
    if !f.pat.untracked.is_match(f.stderr) {
        return None;
    }
    let paths = tab_indented_paths(f.stderr);
    Some(
        AppError::new(
            ErrorCode::UntrackedWouldBeOverwritten,
            "Untracked files would be overwritten. Move or delete them.",
        )
        .with_details(json!({ "paths": paths, "stderr": f.stderr_tail })),
    )
}

/// 2.
fn dirty(f: &Failure<'_>) -> Option<AppError> {
    let pat = f.pat;
    if !(pat.dirty.is_match(f.stderr) || pat.dirty_entry.is_match(f.stderr)) {
        return None;
    }
    let mut paths = tab_indented_paths(f.stderr);
    if let Some(c) = pat.dirty_entry.captures(f.stderr) {
        paths.push(c[1].to_string());
    }
    paths.truncate(20);
    Some(
        AppError::new(
            ErrorCode::DirtyWorktree,
            "Local changes prevent the operation. Commit or stash them first.",
        )
        .with_details(json!({ "paths": paths, "stderr": f.stderr_tail })),
    )
}

/// 3.
fn identity(f: &Failure<'_>) -> Option<AppError> {
    f.pat
        .identity
        .is_match(f.stderr)
        .then(super::identity::identity_error)
}

/// 4. The first pattern that matches gives the `reason`.
fn auth(f: &Failure<'_>) -> Option<AppError> {
    let pat = f.pat;
    let (_, reason) = [
        (&pat.auth_403, "forbidden"),
        (&pat.host_key, "host-key"),
        (&pat.publickey, "publickey"),
        (&pat.auth_creds, "credentials"),
    ]
    .into_iter()
    .find(|(re, _)| re.is_match(f.stderr))?;
    let url = f.url();
    let host = url.as_deref().and_then(host_of);
    let mut d = json!({ "reason": reason, "stderr": f.stderr_tail });
    if let Some(u) = url {
        d["url"] = json!(u);
    }
    if let Some(h) = host {
        d["host"] = json!(h);
    }
    Some(
        AppError::new(
            ErrorCode::AuthRequired,
            "Authentication required or refused.",
        )
        .with_details(d),
    )
}

/// 5.
fn rejected_update(f: &Failure<'_>) -> Option<AppError> {
    let (pat, tail) = (f.pat, f.stderr_tail);
    if pat.rejected_stale.is_match(f.stderr) {
        return Some(rejected(f.opts, "push", true, false, tail));
    }
    if pat.rejected_nff.is_match(f.stderr) {
        return Some(rejected(f.opts, "push", false, false, tail));
    }
    if pat.not_ff.is_match(f.stderr) {
        let op = f.opts.rejected_operation.unwrap_or("merge");
        return Some(rejected(f.opts, op, false, op == "pull", tail));
    }
    None
}

/// 6.
fn lock(f: &Failure<'_>) -> Option<AppError> {
    let c = f.pat.lock.captures(f.stderr)?;
    let lock = c["lock"].to_string();
    Some(
        AppError::busy(
            "lock",
            format!("git left {lock}; remove it if no Git process is running."),
        )
        .with_detail("lockFile", lock),
    )
}

/// 7.
fn dubious(f: &Failure<'_>) -> Option<AppError> {
    f.pat.dubious.is_match(f.stderr).then(|| {
        AppError::new(
            ErrorCode::NotARepo,
            "Owner of the unsure repository (dubious ownership).",
        )
        .with_details(json!({ "reason": "dubious-ownership" }))
    })
}

/// 8.
fn checked_out(f: &Failure<'_>) -> Option<AppError> {
    let c = f.pat.checked_out.captures(f.stderr)?;
    Some(
        AppError::invalid_argument_reason(
            "branch",
            "checked-out-elsewhere",
            "This branch is already extracted in another worktree.",
        )
        .with_detail("path", c["path"].to_string()),
    )
}

/// 9.
fn network(f: &Failure<'_>) -> Option<AppError> {
    if !f.pat.network.is_match(f.stderr) {
        return None;
    }
    let mut d = json!({ "stderr": f.stderr_tail });
    if let Some(u) = f.url() {
        if let Some(h) = host_of(&u) {
            d["host"] = json!(h);
        }
        d["url"] = json!(u);
    }
    Some(
        AppError::new(
            ErrorCode::Network,
            "Unavailable or unreachable host network.",
        )
        .with_details(d),
    )
}

impl Failure<'_> {
    /// Another failure.
    fn other(&self, code: i32, args: &[String]) -> AppError {
        let e = AppError::git_failed(code, self.stderr_tail, args);
        match self.pat.remote_rejected.captures(self.stderr) {
            Some(c) => e.with_detail("reason", c["reason"].to_string()),
            None => e,
        }
    }

    /// The first quoted `http(s)` URL of the stderr.
    fn url(&self) -> Option<String> {
        self.pat
            .url
            .captures(self.stderr)
            .map(|c| c["url"].to_string())
    }
}

fn rejected(
    opts: &RunOpts,
    operation: &str,
    stale: bool,
    diverged: bool,
    stderr: &str,
) -> AppError {
    let operation = if operation == "push" {
        opts.rejected_operation.unwrap_or("push")
    } else {
        operation
    };
    let mut d = json!({ "operation": operation, "stale": stale, "stderr": stderr });
    if diverged {
        d["diverged"] = json!(true);
    }
    AppError::new(
        ErrorCode::RejectedNonFf,
        "Updated denied: this is not a quick advance.",
    )
    .with_details(d)
}

fn host_of(url: &str) -> Option<String> {
    let rest = url.split("://").nth(1)?;
    let host = rest.split('/').next()?;
    let host = host.rsplit('@').next()?;
    Some(host.to_string())
}

#[cfg(test)]
mod tests;
