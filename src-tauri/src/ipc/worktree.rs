//! Worktrees: `worktree_list`, `worktree_changes` [R] ; `worktree_add`, `worktree_remove`, `worktree_prune` [W].
use gitmini_core::AppError;
use gitmini_core::read::status::RepoArgs;
use gitmini_core::read::worktrees::WorktreeChangesArgs;
use gitmini_core::types::{WorktreeChanges, WorktreeInfo};
use gitmini_core::write::worktree::{
    WorktreeAddArgs, WorktreePruneArgs, WorktreePruneResult, WorktreeRemoveArgs,
    WorktreeRemoveResult,
};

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

#[tauri::command]
pub async fn worktree_changes(
    state: Core<'_>,
    args: Args<WorktreeChangesArgs>,
) -> Result<Vec<WorktreeChanges>, AppError> {
    call(
        "worktree_changes",
        gitmini_core::read::worktrees::worktree_changes(&state, args.0),
    )
    .await
}

#[tauri::command]
pub async fn worktree_add(
    state: Core<'_>,
    args: Args<WorktreeAddArgs>,
) -> Result<WorktreeInfo, AppError> {
    call(
        "worktree_add",
        gitmini_core::write::worktree::worktree_add(&state, args.0),
    )
    .await
}

#[tauri::command]
pub async fn worktree_remove(
    state: Core<'_>,
    args: Args<WorktreeRemoveArgs>,
) -> Result<WorktreeRemoveResult, AppError> {
    call(
        "worktree_remove",
        gitmini_core::write::worktree::worktree_remove(&state, args.0),
    )
    .await
}

#[tauri::command]
pub async fn worktree_prune(
    state: Core<'_>,
    args: Args<WorktreePruneArgs>,
) -> Result<WorktreePruneResult, AppError> {
    call(
        "worktree_prune",
        gitmini_core::write::worktree::worktree_prune(&state, args.0),
    )
    .await
}
