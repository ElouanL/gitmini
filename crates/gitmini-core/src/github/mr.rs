//! `gitlab_open_mr`: Opens the "new merge request" page of GitLab for a published branch.
//! Without lock or write; no network call (mirror of `github_open_pr`).
use super::credential::{encode_segment, is_gitlab_url, parse_remote_url, remote_info};
use super::{GithubOpenPrArgs, GithubOpenPrResult};
use crate::error::{AppError, AppResult, gix_err};
use crate::state::AppState;
use crate::types::OpenTarget;
use crate::write::remote::{read, remote_names, remote_urls, upstream_of, valid_branch_name};

/// URL `merge_requests/new` of a branch: the upstream remote if it is GitLab, otherwise `origin`.
fn mr_url(r: &gix::Repository, base: &str, branch: &str) -> AppResult<String> {
    let upstream = upstream_of(r, branch);
    let names = remote_names(r);
    let is_gitlab = |name: &str| -> Option<(String, String)> {
        let (fetch, push) = remote_urls(r, name)?;
        let info = remote_info(name, &fetch, &push, base);
        let slug = info.gitlab_slug.filter(|_| info.is_gitlab)?;
        let web = parse_remote_url(&fetch).filter(is_gitlab_url)?.web_base();
        Some((slug, web))
    };

    let mut candidates: Vec<&str> = Vec::new();
    if let Some(u) = &upstream
        && names.contains(&u.remote)
    {
        candidates.push(&u.remote);
    }
    if names.iter().any(|n| n == "origin") {
        candidates.push("origin");
    }
    let Some((remote, (slug, web))) = candidates
        .into_iter()
        .find_map(|n| is_gitlab(n).map(|s| (n, s)))
    else {
        return Err(AppError::not_found("gitlab-remote", "No remote GitLab."));
    };

    let remote_branch = match &upstream {
        Some(u) if u.remote == remote => u.branch().to_string(),
        _ => branch.to_string(),
    };
    let tracking = format!("refs/remotes/{remote}/{remote_branch}");
    if r.try_find_reference(tracking.as_str())
        .map_err(gix_err)?
        .is_none()
    {
        return Err(AppError::not_found(
            "remote-branch",
            format!("The {branch} branch is not published on {remote}. Push it first."),
        )
        .with_detail("name", branch));
    }
    Ok(format!(
        "{web}/{slug}/-/merge_requests/new?merge_request[source_branch]={}",
        encode_segment(&remote_branch)
    ))
}

pub(crate) async fn open_mr(
    state: &AppState,
    args: GithubOpenPrArgs,
) -> AppResult<GithubOpenPrResult> {
    let repo = state.repo(args.repo_id)?;
    repo.ensure_present()?;
    if !valid_branch_name(&args.branch) {
        return Err(AppError::invalid_argument(
            "branch",
            format!("Invalid branch name: \"{}\".", args.branch),
        ));
    }
    let base = state.shared.github.credential_base();
    let branch = args.branch.clone();
    let url = read(&repo, move |r| mr_url(r, &base, &branch)).await?;

    if let Some(open) = state.shared.github.url_opener() {
        open(&url)?;
    } else {
        crate::repo::open_external(
            state,
            crate::repo::OpenExternalArgs {
                repo_id: Some(args.repo_id),
                target: OpenTarget::Url { url: url.clone() },
            },
        )
        .await?;
    }
    Ok(GithubOpenPrResult { url })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gitlab_remote_info_and_branch_encoding() {
        let i = remote_info(
            "origin",
            "git@gitlab.com:o/r.git",
            "git@gitlab.com:o/r.git",
            "https://github.com",
        );
        assert!(i.is_gitlab && !i.is_github);
        assert_eq!(i.gitlab_slug.as_deref(), Some("o/r"));
        let i = remote_info(
            "origin",
            "https://github.com/o/r.git",
            "",
            "https://github.com",
        );
        assert!(!i.is_gitlab && i.gitlab_slug.is_none());
        let i = remote_info("origin", "/tmp/x.git", "", "https://github.com");
        assert!(!i.is_gitlab);
        assert_eq!(encode_segment("feat/x y"), "feat%2Fx%20y");
    }
}
