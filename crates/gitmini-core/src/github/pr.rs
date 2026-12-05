//! Pull requests of a published branch (10 "Open a PR").
//! - `github_open_pr`: opens the "comparative" page of GitHub. Without lock or write; no network call (remote can be
//!   `github.com` without token).
//! - `github_pr_defaults` and `github_create_pr`: the same branch, through the API (needs the GitHub token): what the
//!   form is prefilled with, then the pull request itself. Neither touches the repository.
use gix::bstr::ByteSlice;

use super::api::{self, NewPullRequest};
use super::credential::{GithubHost, encode_branch_path, parse_remote_url, remote_info};
use super::{
    GithubCreatePrArgs, GithubOpenPrArgs, GithubOpenPrResult, GithubPrDefaults,
    GithubPrDefaultsArgs, GithubPrRef,
};
use crate::error::{AppError, AppResult, gix_err};
use crate::state::AppState;
use crate::types::OpenTarget;
use crate::write::remote::{read, remote_names, remote_urls, upstream_of, valid_branch_name};

/// Where the pull request of a branch goes: the GitHub repository its upstream lives in.
struct GithubTarget {
    /// `owner/repo`.
    slug: String,
    /// `https://github.com`, or the mock web host.
    web: String,
    /// The branch's name on that remote.
    remote_branch: String,
}

/// The GitHub repository of a branch: its upstream's remote if that is GitHub, otherwise `origin`; remote name of
/// the upstream if it is on this remote, if not `branch`. `base` = GitHub base recognized (`github.com` or mock).
/// The branch must be published (its remote-tracking ref exists).
fn github_target(r: &gix::Repository, base: &str, branch: &str) -> AppResult<GithubTarget> {
    let host = GithubHost::from_base(base);
    let upstream = upstream_of(r, branch);
    let names = remote_names(r);
    let is_github = |name: &str| -> Option<(String, String)> {
        let (fetch, push) = remote_urls(r, name)?;
        let info = remote_info(name, &fetch, &push, base);
        let slug = info.github_slug.filter(|_| info.is_github)?;
        let web = parse_remote_url(&fetch)
            .filter(|u| host.as_ref().is_some_and(|h| h.matches(u)))?
            .web_base();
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
        .find_map(|n| is_github(n).map(|s| (n, s)))
    else {
        return Err(AppError::not_found("github-remote", "No remote GitHub."));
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
    Ok(GithubTarget {
        slug,
        web,
        remote_branch,
    })
}

/// URL `compare` of a branch (see [`github_target`]).
fn compare_url(r: &gix::Repository, base: &str, branch: &str) -> AppResult<String> {
    let t = github_target(r, base, branch)?;
    Ok(format!(
        "{}/{}/compare/{}?expand=1",
        t.web,
        t.slug,
        encode_branch_path(&t.remote_branch)
    ))
}

fn branch_arg(field: &str, name: &str) -> AppResult<()> {
    if valid_branch_name(name) {
        return Ok(());
    }
    Err(AppError::invalid_argument(
        field,
        format!("Invalid branch name: \"{name}\"."),
    ))
}

pub(crate) async fn open_pr(
    state: &AppState,
    args: GithubOpenPrArgs,
) -> AppResult<GithubOpenPrResult> {
    let repo = state.repo(args.repo_id)?;
    repo.ensure_present()?;
    branch_arg("branch", &args.branch)?;
    let base = state.shared.github.credential_base();
    let branch = args.branch.clone();
    let url = read(&repo, move |r| compare_url(r, &base, &branch)).await?;

    // Opening: by the path of `open_external` (journalized in `GITMINI_OPEN_URL_LOG` in built e2e), except
    // Opener injected by a test.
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

/// Subject and body of the commit a local branch points to, to prefill the title and the description.
fn tip_message(r: &gix::Repository, branch: &str) -> AppResult<(String, String)> {
    let name = format!("refs/heads/{branch}");
    let not_found = || {
        AppError::not_found("ref", format!("The branch \"{branch}\" no longer exists."))
            .with_detail("name", branch)
    };
    let mut reference = r
        .try_find_reference(name.as_str())
        .map_err(gix_err)?
        .ok_or_else(not_found)?;
    let commit = reference.peel_to_commit().map_err(gix_err)?;
    let message = commit.message().map_err(gix_err)?;
    let subject = message.title.to_str_lossy().trim().to_string();
    let body = message
        .body
        .map(|b| b.to_str_lossy().trim().to_string())
        .unwrap_or_default();
    Ok((subject, body))
}

/// What the "create a pull request" form starts with: the repository's default branch, the tip commit's message and
/// the branch's open pull request when there is one.
pub(crate) async fn pr_defaults(
    state: &AppState,
    args: GithubPrDefaultsArgs,
) -> AppResult<GithubPrDefaults> {
    let repo = state.repo(args.repo_id)?;
    repo.ensure_present()?;
    branch_arg("branch", &args.branch)?;
    let gh = &state.shared.github;
    let base = gh.credential_base();
    let branch = args.branch.clone();
    let (target, (title, body)) = read(&repo, move |r| {
        Ok((github_target(r, &base, &branch)?, tip_message(r, &branch)?))
    })
    .await?;
    let token = api::require_token(gh).await?;
    let default_branch = api::repo_default_branch(gh, &token, &target.slug).await?;
    let existing = api::find_open_pr(gh, &token, &target.slug, &target.remote_branch).await?;
    Ok(GithubPrDefaults {
        slug: target.slug,
        base: default_branch,
        title,
        body,
        existing,
    })
}

/// GitHub's limits on a pull request.
const MAX_TITLE: usize = 256;
const MAX_BODY: usize = 65_536;

/// Opens a pull request from the published branch `args.branch` into `args.base`, in the repository the branch was
/// pushed to (a pull request from a fork is not supported).
pub(crate) async fn create_pr(
    state: &AppState,
    args: GithubCreatePrArgs,
) -> AppResult<GithubPrRef> {
    let repo = state.repo(args.repo_id)?;
    repo.ensure_present()?;
    branch_arg("branch", &args.branch)?;
    branch_arg("base", &args.base)?;
    let title = args.title.trim();
    if title.is_empty() || title.chars().count() > MAX_TITLE {
        return Err(AppError::invalid_argument(
            "title",
            format!("The title must be between 1 and {MAX_TITLE} characters."),
        ));
    }
    let body = args.body.as_deref().map(str::trim).unwrap_or("");
    if body.chars().count() > MAX_BODY {
        return Err(AppError::invalid_argument(
            "body",
            format!("The description is limited to {MAX_BODY} characters."),
        ));
    }
    let gh = &state.shared.github;
    let base = gh.credential_base();
    let branch = args.branch.clone();
    let target = read(&repo, move |r| github_target(r, &base, &branch)).await?;
    let token = api::require_token(gh).await?;
    api::create_pull_request(
        gh,
        &token,
        &NewPullRequest {
            slug: &target.slug,
            head: &target.remote_branch,
            base: &args.base,
            title,
            body,
            draft: args.draft,
        },
    )
    .await
}
