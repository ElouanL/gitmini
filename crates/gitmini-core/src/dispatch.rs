//! Generic IPC command splitter: `invoke(state, "stage_paths", json)`.
//!
//! Serves at the HTTP (`gitmini-bridge`) and contract tests. `src-tauri` exposes the same
//! 89 commands via `#[tauri::command]`. The list [`COMMANDS`] is that of the contract.
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::error::{AppError, AppResult};
use crate::state::AppState;

/// The 89 orders in the contract.
pub const COMMANDS: [&str; 89] = [
    "app_info",
    "repo_open",
    "repo_close",
    "repo_activate",
    "repo_recent_list",
    "repo_icon",
    "settings_get",
    "settings_set",
    "open_external",
    "log_page",
    "log_search",
    "commit_details",
    "status_get",
    "diff_file",
    "file_log",
    "file_blame",
    "refs_list",
    "reflog_list",
    "branch_compare",
    "rebase_todo_preview",
    "stash_list",
    "stash_show",
    "remote_list",
    "worktree_list",
    "worktree_changes",
    "undo_peek",
    "stage_paths",
    "stage_all",
    "unstage_paths",
    "discard_paths",
    "discard_list",
    "discard_restore",
    "resolve_paths",
    "resolve_chunk",
    "stage_hunk",
    "unstage_hunk",
    "discard_hunk",
    "commit_create",
    "config_set_identity",
    "branch_create",
    "branch_checkout",
    "branch_rename",
    "branch_delete",
    "branch_reset",
    "worktree_add",
    "worktree_remove",
    "worktree_prune",
    "tag_create",
    "tag_delete",
    "tag_push",
    "merge_preview",
    "merge_branch",
    "merge_continue",
    "merge_abort",
    "rebase_start",
    "rebase_interactive_start",
    "rebase_continue",
    "rebase_skip",
    "rebase_abort",
    "stash_save",
    "stash_apply",
    "stash_pop",
    "stash_drop",
    "stash_branch",
    "cherry_pick",
    "revert_commit",
    "sequencer_continue",
    "sequencer_skip",
    "sequencer_abort",
    "remote_fetch",
    "remote_pull",
    "remote_push",
    "remote_add",
    "remote_remove",
    "github_status",
    "github_login_start",
    "github_login_poll",
    "github_logout",
    "github_repos",
    "github_open_pr",
    "gitlab_open_mr",
    "github_pr_defaults",
    "github_create_pr",
    "github_orgs",
    "github_create_repo",
    "repo_clone",
    "repo_init",
    "undo_last",
    "op_cancel",
];

/// Reads the arguments of a command: `{}` for a command without argument, `null` is treated as `{}`.
/// The arguments are taken out of `args`, so a command group that does not own the command leaves them for the next.
fn de<T: DeserializeOwned>(args: &mut Value) -> AppResult<T> {
    let args = std::mem::take(args);
    let args = if args.is_null() {
        Value::Object(Default::default())
    } else {
        args
    };
    serde_json::from_value(args)
        .map_err(|e| AppError::invalid_argument("args", format!("Invalid arguments: {e}")))
}

fn ser<T: serde::Serialize>(v: T) -> AppResult<Value> {
    serde_json::to_value(v).map_err(AppError::from)
}

/// Runs a command by its name (snake_case) with its arguments JSON (camelCase object).
/// Unknown command → `INVALID_ARGUMENT { field: "command" }`.
///
/// The commands are split into groups, each in its own function: a group answers `Ok(Some(value))` for a command
/// it owns and `Ok(None)` (arguments untouched) for any other, and the next group is tried.
pub async fn invoke(state: &AppState, command: &str, mut args: Value) -> AppResult<Value> {
    let args = &mut args;
    if let Some(value) = repo_commands(state, command, args).await? {
        return Ok(value);
    }
    if let Some(value) = history_commands(state, command, args).await? {
        return Ok(value);
    }
    if let Some(value) = refs_commands(state, command, args).await? {
        return Ok(value);
    }
    if let Some(value) = index_commands(state, command, args).await? {
        return Ok(value);
    }
    if let Some(value) = branch_commands(state, command, args).await? {
        return Ok(value);
    }
    if let Some(value) = merge_commands(state, command, args).await? {
        return Ok(value);
    }
    if let Some(value) = stash_pick_commands(state, command, args).await? {
        return Ok(value);
    }
    if let Some(value) = remote_commands(state, command, args).await? {
        return Ok(value);
    }
    if let Some(value) = github_commands(state, command, args).await? {
        return Ok(value);
    }
    Err(AppError::invalid_argument(
        "command",
        format!("Unknown command: {command}"),
    ))
}

/// Opening, closing and settings of the app and its repositories.
async fn repo_commands(
    state: &AppState,
    command: &str,
    args: &mut Value,
) -> AppResult<Option<Value>> {
    let result = match command {
        "app_info" => ser(crate::repo::app_info(state).await?),
        "repo_open" => ser(crate::repo::repo_open(state, de(args)?).await?),
        "repo_activate" => ser(crate::repo::repo_activate(state, de(args)?).await?),
        "repo_close" => ser(crate::repo::repo_close(state, de(args)?).await?),
        "repo_recent_list" => ser(crate::repo::repo_recent_list(state).await?),
        "repo_icon" => ser(crate::read::icon::repo_icon(state, de(args)?).await?),
        "settings_get" => ser(crate::settings::settings_get(state).await?),
        "settings_set" => ser(crate::settings::settings_set(state, de(args)?).await?),
        "open_external" => ser(crate::repo::open_external(state, de(args)?).await?),
        _ => return Ok(None),
    };
    result.map(Some)
}

/// Reading the history: log, commit details, status, diffs, file history and blame.
async fn history_commands(
    state: &AppState,
    command: &str,
    args: &mut Value,
) -> AppResult<Option<Value>> {
    let result = match command {
        "log_page" => ser(crate::read::log::log_page(state, de(args)?).await?),
        "log_search" => ser(crate::read::log::log_search(state, de(args)?).await?),
        "commit_details" => ser(crate::read::diff::commit_details(state, de(args)?).await?),
        "status_get" => ser(crate::read::status::status_get(state, de(args)?).await?),
        "diff_file" => ser(crate::read::diff::diff_file(state, de(args)?).await?),
        "file_log" => ser(crate::read::history::file_log(state, de(args)?).await?),
        "file_blame" => ser(crate::read::history::file_blame(state, de(args)?).await?),
        _ => return Ok(None),
    };
    result.map(Some)
}

/// Reading the refs, stashes, remotes and worktrees, and the undo peek.
async fn refs_commands(
    state: &AppState,
    command: &str,
    args: &mut Value,
) -> AppResult<Option<Value>> {
    let result = match command {
        "refs_list" => ser(crate::read::refs::refs_list(state, de(args)?).await?),
        "reflog_list" => ser(crate::read::refs::reflog_list(state, de(args)?).await?),
        "branch_compare" => ser(crate::read::refs::branch_compare(state, de(args)?).await?),
        "rebase_todo_preview" => {
            ser(crate::write::rebase::rebase_todo_preview(state, de(args)?).await?)
        }
        "stash_list" => ser(crate::read::refs::stash_list(state, de(args)?).await?),
        "stash_show" => ser(crate::read::refs::stash_show(state, de(args)?).await?),
        "remote_list" => ser(crate::read::refs::remote_list(state, de(args)?).await?),
        "worktree_list" => ser(crate::read::worktrees::worktree_list(state, de(args)?).await?),
        "worktree_changes" => {
            ser(crate::read::worktrees::worktree_changes(state, de(args)?).await?)
        }
        "undo_peek" => ser(crate::undo::undo_peek(state, de(args)?).await?),
        _ => return Ok(None),
    };
    result.map(Some)
}

/// Staging, discarding and conflict resolution.
async fn index_commands(
    state: &AppState,
    command: &str,
    args: &mut Value,
) -> AppResult<Option<Value>> {
    let result = match command {
        "stage_paths" => ser(crate::write::index::stage_paths(state, de(args)?).await?),
        "stage_all" => ser(crate::write::index::stage_all(state, de(args)?).await?),
        "unstage_paths" => ser(crate::write::index::unstage_paths(state, de(args)?).await?),
        "discard_paths" => ser(crate::write::index::discard_paths(state, de(args)?).await?),
        "discard_list" => ser(crate::trash::discard_list(state, de(args)?).await?),
        "discard_restore" => ser(crate::write::restore::discard_restore(state, de(args)?).await?),
        "resolve_paths" => ser(crate::write::index::resolve_paths(state, de(args)?).await?),
        "resolve_chunk" => ser(crate::write::index::resolve_chunk(state, de(args)?).await?),
        "stage_hunk" => ser(crate::write::index::stage_hunk(state, de(args)?).await?),
        "unstage_hunk" => ser(crate::write::index::unstage_hunk(state, de(args)?).await?),
        "discard_hunk" => ser(crate::write::index::discard_hunk(state, de(args)?).await?),
        _ => return Ok(None),
    };
    result.map(Some)
}

/// Commits, identity, branches, worktrees and tags.
async fn branch_commands(
    state: &AppState,
    command: &str,
    args: &mut Value,
) -> AppResult<Option<Value>> {
    let result = match command {
        "commit_create" => ser(crate::write::commit::commit_create(state, de(args)?).await?),
        "config_set_identity" => {
            ser(crate::write::commit::config_set_identity(state, de(args)?).await?)
        }
        "branch_create" => ser(crate::write::branch::branch_create(state, de(args)?).await?),
        "branch_checkout" => ser(crate::write::branch::branch_checkout(state, de(args)?).await?),
        "branch_rename" => ser(crate::write::branch::branch_rename(state, de(args)?).await?),
        "branch_delete" => ser(crate::write::branch::branch_delete(state, de(args)?).await?),
        "branch_reset" => ser(crate::write::reset::branch_reset(state, de(args)?).await?),
        "worktree_add" => ser(crate::write::worktree::worktree_add(state, de(args)?).await?),
        "worktree_remove" => ser(crate::write::worktree::worktree_remove(state, de(args)?).await?),
        "worktree_prune" => ser(crate::write::worktree::worktree_prune(state, de(args)?).await?),
        "tag_create" => ser(crate::write::tag::tag_create(state, de(args)?).await?),
        "tag_delete" => ser(crate::write::tag::tag_delete(state, de(args)?).await?),
        "tag_push" => ser(crate::write::tag::tag_push(state, de(args)?).await?),
        _ => return Ok(None),
    };
    result.map(Some)
}

/// Merges and rebases.
async fn merge_commands(
    state: &AppState,
    command: &str,
    args: &mut Value,
) -> AppResult<Option<Value>> {
    let result = match command {
        "merge_preview" => ser(crate::write::merge::merge_preview(state, de(args)?).await?),
        "merge_branch" => ser(crate::write::merge::merge_branch(state, de(args)?).await?),
        "merge_continue" => ser(crate::write::merge::merge_continue(state, de(args)?).await?),
        "merge_abort" => ser(crate::write::merge::merge_abort(state, de(args)?).await?),
        "rebase_start" => ser(crate::write::rebase::rebase_start(state, de(args)?).await?),
        "rebase_interactive_start" => {
            ser(crate::write::rebase::rebase_interactive_start(state, de(args)?).await?)
        }
        "rebase_continue" => ser(crate::write::rebase::rebase_continue(state, de(args)?).await?),
        "rebase_skip" => ser(crate::write::rebase::rebase_skip(state, de(args)?).await?),
        "rebase_abort" => ser(crate::write::rebase::rebase_abort(state, de(args)?).await?),
        _ => return Ok(None),
    };
    result.map(Some)
}

/// Stashes, cherry-picks, reverts and the sequencer.
async fn stash_pick_commands(
    state: &AppState,
    command: &str,
    args: &mut Value,
) -> AppResult<Option<Value>> {
    let result = match command {
        "stash_save" => ser(crate::write::stash::stash_save(state, de(args)?).await?),
        "stash_apply" => ser(crate::write::stash::stash_apply(state, de(args)?).await?),
        "stash_pop" => ser(crate::write::stash::stash_pop(state, de(args)?).await?),
        "stash_drop" => ser(crate::write::stash::stash_drop(state, de(args)?).await?),
        "stash_branch" => ser(crate::write::stash::stash_branch(state, de(args)?).await?),
        "cherry_pick" => ser(crate::write::pick::cherry_pick(state, de(args)?).await?),
        "revert_commit" => ser(crate::write::pick::revert_commit(state, de(args)?).await?),
        "sequencer_continue" => {
            ser(crate::write::pick::sequencer_continue(state, de(args)?).await?)
        }
        "sequencer_skip" => ser(crate::write::pick::sequencer_skip(state, de(args)?).await?),
        "sequencer_abort" => ser(crate::write::pick::sequencer_abort(state, de(args)?).await?),
        _ => return Ok(None),
    };
    result.map(Some)
}

/// Remotes, clone, init, undo and cancellation.
async fn remote_commands(
    state: &AppState,
    command: &str,
    args: &mut Value,
) -> AppResult<Option<Value>> {
    let result = match command {
        "remote_fetch" => ser(crate::write::remote::remote_fetch(state, de(args)?).await?),
        "remote_pull" => ser(crate::write::remote::remote_pull(state, de(args)?).await?),
        "remote_push" => ser(crate::write::remote::remote_push(state, de(args)?).await?),
        "remote_add" => ser(crate::write::remote::remote_add(state, de(args)?).await?),
        "remote_remove" => ser(crate::write::remote::remote_remove(state, de(args)?).await?),
        "repo_clone" => ser(crate::write::clone::repo_clone(state, de(args)?).await?),
        "repo_init" => ser(crate::write::init::repo_init(state, de(args)?).await?),
        "undo_last" => ser(crate::write::undo::undo_last(state, de(args)?).await?),
        "op_cancel" => ser(crate::ops::op_cancel(state, de(args)?).await?),
        _ => return Ok(None),
    };
    result.map(Some)
}

/// GitHub and GitLab.
async fn github_commands(
    state: &AppState,
    command: &str,
    args: &mut Value,
) -> AppResult<Option<Value>> {
    let result = match command {
        "github_status" => ser(crate::github::github_status(state).await?),
        "github_login_start" => ser(crate::github::github_login_start(state).await?),
        "github_login_poll" => ser(crate::github::github_login_poll(state, de(args)?).await?),
        "github_logout" => ser(crate::github::github_logout(state).await?),
        "github_repos" => ser(crate::github::github_repos(state, de(args)?).await?),
        "github_open_pr" => ser(crate::github::github_open_pr(state, de(args)?).await?),
        "gitlab_open_mr" => ser(crate::github::gitlab_open_mr(state, de(args)?).await?),
        "github_pr_defaults" => ser(crate::github::github_pr_defaults(state, de(args)?).await?),
        "github_create_pr" => ser(crate::github::github_create_pr(state, de(args)?).await?),
        "github_orgs" => ser(crate::github::github_orgs(state).await?),
        "github_create_repo" => ser(crate::github::github_create_repo(state, de(args)?).await?),
        _ => return Ok(None),
    };
    result.map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eighty_nine_unique_commands() {
        let mut v = COMMANDS.to_vec();
        v.sort_unstable();
        v.dedup();
        assert_eq!(v.len(), 89);
    }
}
