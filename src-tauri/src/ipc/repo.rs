//! repository : `repo_open`, `repo_close`, `repo_recent_list`, `repo_icon`, `repo_clone`, `repo_init`.
//! Open repositoriess are followed in `OpenRepos` to be released when the window closes, and the title
//! native of the window (`<repository> — gitmini`) is placed here, Rust side: the front does not have permission
//! `core:window`.
use std::path::Path;

use gitmini_core::AppError;
use gitmini_core::read::status::RepoArgs;
use gitmini_core::repo::{RepoActivateArgs, RepoCloseArgs, RepoOpenArgs};
use gitmini_core::types::{RecentRepo, RepoInfo};
use gitmini_core::write::clone::RepoCloneArgs;
use gitmini_core::write::init::RepoInitArgs;
use tauri::{Runtime, State, WebviewWindow};

use super::{Args, Core, OpenRepos, call, set_window_title};

#[tauri::command]
pub async fn repo_open<R: Runtime>(
    _window: WebviewWindow<R>,
    state: Core<'_>,
    open: State<'_, OpenRepos>,
    args: Args<RepoOpenArgs>,
) -> Result<RepoInfo, AppError> {
    let info = call("repo_open", gitmini_core::repo::repo_open(&state, args.0)).await?;
    open.insert(info.id);
    Ok(info)
}

#[tauri::command]
pub async fn repo_close<R: Runtime>(
    window: WebviewWindow<R>,
    state: Core<'_>,
    open: State<'_, OpenRepos>,
    args: Args<RepoCloseArgs>,
) -> Result<(), AppError> {
    let repo_id = args.0.repo_id;
    let res = call("repo_close", gitmini_core::repo::repo_close(&state, args.0)).await;
    open.remove(repo_id);
    // Neutral title only if no other repository is opened (a late `repo_close` should not erase the title
    // of the repository that has just been opened).
    if open.is_empty() {
        set_window_title(&window, None);
    }
    res
}

#[tauri::command]
pub async fn repo_recent_list(state: Core<'_>) -> Result<Vec<RecentRepo>, AppError> {
    call(
        "repo_recent_list",
        gitmini_core::repo::repo_recent_list(&state),
    )
    .await
}

/// The favicon or app icon of the repository as a `data:` URL, `None` when it has none.
#[tauri::command]
pub async fn repo_icon(state: Core<'_>, args: Args<RepoArgs>) -> Result<Option<String>, AppError> {
    call(
        "repo_icon",
        gitmini_core::read::icon::repo_icon(&state, args.0),
    )
    .await
}

/// [L]: resolves at the end of the operation; cancelable by `op_cancel { opId }`.
#[tauri::command]
pub async fn repo_clone<R: Runtime>(
    _window: WebviewWindow<R>,
    state: Core<'_>,
    open: State<'_, OpenRepos>,
    args: Args<RepoCloneArgs>,
) -> Result<RepoInfo, AppError> {
    let info = call(
        "repo_clone",
        gitmini_core::write::clone::repo_clone(&state, args.0),
    )
    .await?;
    open.insert(info.id);
    Ok(info)
}

/// `git init` in a plain or new folder (optional initial branch and README), then opens it like `repo_open`.
#[tauri::command]
pub async fn repo_init<R: Runtime>(
    _window: WebviewWindow<R>,
    state: Core<'_>,
    open: State<'_, OpenRepos>,
    args: Args<RepoInitArgs>,
) -> Result<RepoInfo, AppError> {
    let info = call(
        "repo_init",
        gitmini_core::write::init::repo_init(&state, args.0),
    )
    .await?;
    open.insert(info.id);
    Ok(info)
}

#[tauri::command]
pub async fn repo_activate<R: Runtime>(
    window: WebviewWindow<R>,
    state: Core<'_>,
    args: Args<RepoActivateArgs>,
) -> Result<(), AppError> {
    let id = args.0.repo_id;
    call(
        "repo_activate",
        gitmini_core::repo::repo_activate(&state, args.0),
    )
    .await?;
    let name = id
        .map(|id| {
            state
                .repo_unchecked(id)
                .map(|handle| folder_name(&handle.workdir))
        })
        .transpose()?;
    set_window_title(&window, name.as_deref());
    Ok(())
}

/// Name shown in the window title: the last component of the working directory, empty for a path without one
/// (a filesystem root).
fn folder_name(path: &Path) -> String {
    path.file_name()
        .map_or_else(String::new, |name| name.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_name_is_the_last_component() {
        assert_eq!(folder_name(Path::new("/work/gitmini")), "gitmini");
        assert_eq!(folder_name(Path::new("/work/gitmini/")), "gitmini");
        assert_eq!(folder_name(Path::new("/")), "");
    }
}
