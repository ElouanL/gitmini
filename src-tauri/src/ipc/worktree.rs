//! Worktrees: `worktree_list` [R].
use gitmini_core::AppError;
use gitmini_core::read::status::RepoArgs;
use gitmini_core::types::WorktreeInfo;

use super::{Args, Core, call};

#[tauri::command]
pub async fn worktree_list(
    state: Core<'_>,
    args: Args<RepoArgs>,
) -> Result<Vec<WorktreeInfo>, AppError> {
    call(
        "worktree_list",
        gitmini_core::read::worktrees::worktree_list(&state, args.0),
    )
    .await
}
