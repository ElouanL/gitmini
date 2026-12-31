//! HTTP client (`reqwest`, rustls/ring): `GET /user`, `GET /user/repos`, `GET /user/orgs`, `POST` repos, 401
//! management (10 "GitHub: API").
use std::sync::{Arc, Once, OnceLock};
use std::time::Duration;

use regex::Regex;
use reqwest::header::{ACCEPT, AUTHORIZATION, LINK};
use serde::Deserialize;
use serde_json::{Value, json};

use super::credential::encode_segment;
use super::{GithubPrRef, GithubReposResult, GithubState, GithubToken, bearer};
use crate::error::{AppError, AppResult, ErrorCode};
use crate::settings::ProxySetting;
use crate::state::lock_or_recover;
use crate::types::GithubRepo;

pub(crate) const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
const API_VERSION: &str = "2022-11-28";

/// Rustls crypto provider: `ring` (installed once; reqwest is compiled without supplier).
fn install_crypto_provider() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let _ = rustls::crypto::ring::default_provider().install_default();
    });
}

fn build_client(e2e: bool, proxy: &ProxySetting) -> Result<reqwest::Client, String> {
    install_crypto_provider();
    let mut b = reqwest::Client::builder()
        .user_agent(format!("gitmini/{}", env!("CARGO_PKG_VERSION")))
        .timeout(REQUEST_TIMEOUT);
    match proxy {
        // the mock is on 127.0.0.1: never via the proxy of the test machine
        _ if e2e => b = b.no_proxy(),
        ProxySetting::None => b = b.no_proxy(),
        ProxySetting::Manual(url) => {
            b = b.proxy(reqwest::Proxy::all(url).map_err(|e| e.to_string())?);
        }
        ProxySetting::System => {}
    }
    b.build().map_err(|e| e.to_string())
}

impl GithubState {
    pub(crate) fn http(&self) -> AppResult<reqwest::Client> {
        // Lock order: `client`, then `proxy` (as in `set_proxy`).
        let mut slot = lock_or_recover(&self.client);
        slot.get_or_insert_with(|| build_client(self.e2e, &lock_or_recover(&self.proxy)))
            .clone()
            .map_err(|e| AppError::internal(format!("HTTP client unavailable: {e}")))
    }

    /// New proxy: the client is rebuilt at its next use (requests in progress keep the old one).
    pub(crate) fn set_proxy(&self, proxy: ProxySetting) {
        // Lock order: `client`, then `proxy` (as in `http`): the other order could deadlock against a request.
        let mut client = lock_or_recover(&self.client);
        let mut current = lock_or_recover(&self.proxy);
        if *current != proxy {
            *current = proxy;
            *client = None;
        }
    }
}

/// Response HTTP read in full.
pub(crate) struct Reply {
    pub status: u16,
    pub link: Option<String>,
    pub body: Vec<u8>,
}

impl Reply {
    pub fn json(&self, base: &str) -> AppResult<Value> {
        serde_json::from_slice(&self.body).map_err(|_| invalid_response(base))
    }
}

fn host_of(base: &str) -> String {
    base.split("://")
        .nth(1)
        .and_then(|r| r.split('/').next())
        .unwrap_or(base)
        .to_string()
}

pub(crate) fn network_error(base: &str) -> AppError {
    let host = host_of(base);
    AppError::new(
        ErrorCode::Network,
        format!("Cannot reach {host}. Check your connection."),
    )
    .with_details(json!({ "host": host, "url": base }))
}

fn invalid_response(base: &str) -> AppError {
    let host = host_of(base);
    AppError::new(
        ErrorCode::Network,
        format!("Unexpected response from {host}."),
    )
    .with_details(json!({ "host": host, "url": base }))
}

/// Send the request and read the answer. Any transport error (DNS, connection, timeout) is a `NETWORK`.
pub(crate) async fn send(req: reqwest::RequestBuilder, base: &str) -> AppResult<Reply> {
    let resp = req.send().await.map_err(|_| network_error(base))?;
    let status = resp.status().as_u16();
    let link = resp
        .headers()
        .get(LINK)
        .and_then(|v| v.to_str().ok())
        .map(String::from);
    let body = resp
        .bytes()
        .await
        .map_err(|_| network_error(base))?
        .to_vec();
    Ok(Reply { status, link, body })
}

/// `AUTH_REQUIRED { github: true }`: token revoked or absent (picker `logged-out`).
pub(crate) fn auth_required_github(message: &str) -> AppError {
    AppError::new(ErrorCode::AuthRequired, message).with_details(json!({ "github": true }))
}

fn session_expired() -> AppError {
    auth_required_github("Your GitHub session has expired.")
}

/// Process the status of an authenticated API response: a 401 removes the token (keyring and cache).
fn check(gh: &GithubState, base: &str, reply: Reply) -> AppResult<Reply> {
    match reply.status {
        200..=299 => Ok(reply),
        401 => {
            gh.clear_token();
            Err(session_expired())
        }
        403 => {
            let host = host_of(base);
            Err(AppError::new(
                ErrorCode::AuthRequired,
                format!("Access denied by {host}: check your rights."),
            )
            .with_details(json!({ "reason": "forbidden", "host": host })))
        }
        422 => Err(validation_failed(&reply)),
        s => {
            let host = host_of(base);
            Err(AppError::new(
                ErrorCode::Network,
                format!("{host} replied with an error ({s})."),
            )
            .with_details(json!({ "host": host, "url": base, "status": s })))
        }
    }
}

/// 422 "Validation Failed": `ALREADY_EXISTS { what: "github-repo" }` when the name is taken, otherwise
/// `INVALID_ARGUMENT { field }` with GitHub's message (`errors[].message`, else `message`).
fn validation_failed(reply: &Reply) -> AppError {
    let v: Value = serde_json::from_slice(&reply.body).unwrap_or(Value::Null);
    let first = v
        .get("errors")
        .and_then(Value::as_array)
        .and_then(|a| a.first());
    let field = first
        .and_then(|e| e.get("field"))
        .and_then(Value::as_str)
        .unwrap_or("name")
        .to_string();
    let message = first
        .and_then(|e| e.get("message"))
        .and_then(Value::as_str)
        .or_else(|| v.get("message").and_then(Value::as_str))
        .unwrap_or("GitHub refused the request.")
        .to_string();
    if message.to_ascii_lowercase().contains("already exists") {
        return AppError::already_exists("github-repo", message).with_detail("field", field);
    }
    AppError::invalid_argument(&field, message)
}

fn authed(
    gh: &GithubState,
    token: &GithubToken,
    req: reqwest::RequestBuilder,
) -> reqwest::RequestBuilder {
    req.header(ACCEPT, "application/vnd.github+json")
        .header("X-GitHub-Api-Version", API_VERSION)
        .header(AUTHORIZATION, bearer(token))
        .timeout(gh.request_timeout())
}

/// `GET <apiBase><path>` with `Authorization: Bearer`.
pub(crate) async fn authed_get(
    gh: &GithubState,
    token: &GithubToken,
    path: &str,
) -> AppResult<Reply> {
    let base = gh.api_base();
    let req = authed(gh, token, gh.http()?.get(format!("{base}{path}")));
    let reply = send(req, &base).await?;
    check(gh, &base, reply)
}

/// `POST <apiBase><path>` with a JSON body and `Authorization: Bearer`.
pub(crate) async fn authed_post_json(
    gh: &GithubState,
    token: &GithubToken,
    path: &str,
    body: &Value,
) -> AppResult<Reply> {
    let base = gh.api_base();
    let req = authed(
        gh,
        token,
        gh.http()?.post(format!("{base}{path}")).json(body),
    );
    let reply = send(req, &base).await?;
    check(gh, &base, reply)
}

/// Like [`authed_get`], but a 404 or a 422 comes back untouched for the caller to give it a meaning.
async fn authed_get_lenient(gh: &GithubState, token: &GithubToken, path: &str) -> AppResult<Reply> {
    let base = gh.api_base();
    let req = authed(gh, token, gh.http()?.get(format!("{base}{path}")));
    lenient(gh, &base, send(req, &base).await?)
}

/// Like [`authed_post_json`], but a 404 or a 422 comes back untouched for the caller to give it a meaning.
async fn authed_post_json_lenient(
    gh: &GithubState,
    token: &GithubToken,
    path: &str,
    body: &Value,
) -> AppResult<Reply> {
    let base = gh.api_base();
    let req = authed(
        gh,
        token,
        gh.http()?.post(format!("{base}{path}")).json(body),
    );
    lenient(gh, &base, send(req, &base).await?)
}

fn lenient(gh: &GithubState, base: &str, reply: Reply) -> AppResult<Reply> {
    if matches!(reply.status, 404 | 422) {
        return Ok(reply);
    }
    check(gh, base, reply)
}

/// `GET /user`: account login. Powers the 5 min cache.
pub async fn current_user(gh: &GithubState, token: &GithubToken) -> AppResult<String> {
    let reply = authed_get(gh, token, "/user").await?;
    let v = reply.json(&gh.api_base())?;
    let login = v
        .get("login")
        .and_then(Value::as_str)
        .filter(|l| !l.is_empty())
        .ok_or_else(|| invalid_response(&gh.api_base()))?;
    gh.remember_login(login);
    Ok(login.to_string())
}

/// `GET /user/repos`, one page. `hasMore` comes from the `rel="next"` link.
pub async fn list_repos(
    gh: &Arc<GithubState>,
    page: u32,
    per_page: u32,
) -> AppResult<GithubReposResult> {
    if page == 0 {
        return Err(AppError::invalid_argument("page", "Invalid page number."));
    }
    if per_page == 0 || per_page > 100 {
        return Err(AppError::invalid_argument(
            "perPage",
            "perPage must be between 1 and 100.",
        ));
    }
    let token = require_token(gh).await?;
    let path = format!(
        "/user/repos?sort=updated&affiliation=owner,collaborator,organization_member&per_page={per_page}&page={page}"
    );
    let reply = authed_get(gh, &token, &path).await?;
    let has_more = reply.link.as_deref().is_some_and(link_has_next);
    let repos = parse_repos(&reply.json(&gh.api_base())?)
        .ok_or_else(|| invalid_response(&gh.api_base()))?;
    Ok(GithubReposResult { repos, has_more })
}

pub(crate) async fn require_token(gh: &Arc<GithubState>) -> AppResult<GithubToken> {
    gh.ensure_loaded().await;
    gh.token_for_git()
        .ok_or_else(|| auth_required_github("Connection to GitHub required."))
}

/// `GET /user/orgs`, one page of 100: the organizations where a repository can be created.
pub async fn list_orgs(gh: &Arc<GithubState>) -> AppResult<Vec<String>> {
    let token = require_token(gh).await?;
    let reply = authed_get(gh, &token, "/user/orgs?per_page=100").await?;
    let v = reply.json(&gh.api_base())?;
    let orgs = v
        .as_array()
        .ok_or_else(|| invalid_response(&gh.api_base()))?
        .iter()
        .filter_map(|o| o.get("login").and_then(Value::as_str))
        .map(String::from)
        .collect();
    Ok(orgs)
}

/// GitHub repository name: 1 to 100 ASCII letters, digits, `-`, `_`, `.`; never `.` or `..`.
pub(crate) fn valid_repo_name(name: &str) -> bool {
    (1..=100).contains(&name.len())
        && name != "."
        && name != ".."
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

/// `POST /user/repos`, or `POST /orgs/<owner>/repos` when `owner` is an organization. Empty repository
/// (`auto_init: false`): the local branch is pushed onto it.
pub async fn create_repo(
    gh: &Arc<GithubState>,
    owner: Option<&str>,
    name: &str,
    private: bool,
    description: Option<&str>,
) -> AppResult<GithubRepo> {
    if !valid_repo_name(name) {
        return Err(AppError::invalid_argument(
            "name",
            "Repository names can only contain letters, digits, '-', '_' and '.'.",
        ));
    }
    if let Some(o) = owner
        && (o.is_empty() || !o.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))
    {
        return Err(AppError::invalid_argument("owner", "Invalid owner."));
    }
    let token = require_token(gh).await?;
    let mut body = json!({ "name": name, "private": private, "auto_init": false });
    if let Some(d) = description.map(str::trim).filter(|d| !d.is_empty()) {
        body["description"] = json!(d);
    }
    let path = match owner {
        Some(o) => format!("/orgs/{o}/repos"),
        None => "/user/repos".to_string(),
    };
    let reply = authed_post_json(gh, &token, &path, &body).await?;
    let v = reply.json(&gh.api_base())?;
    parse_repos(&Value::Array(vec![v]))
        .and_then(|mut r| r.pop())
        .ok_or_else(|| invalid_response(&gh.api_base()))
}

/// `(owner, repo)` of a `owner/repo` slug read from a remote URL. The slug ends up in an API path: anything that is
/// not a GitHub owner or repository name is refused rather than escaped.
fn split_slug(slug: &str) -> AppResult<(&str, &str)> {
    slug.split_once('/')
        .filter(|(owner, repo)| {
            !owner.is_empty()
                && owner
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
                && valid_repo_name(repo)
        })
        .ok_or_else(|| {
            AppError::invalid_argument("remote", "This remote is not a GitHub repository.")
        })
}

fn repo_not_found(slug: &str) -> AppError {
    AppError::not_found(
        "github-repo",
        format!("GitHub repository {slug} not found, or your account has no access to it."),
    )
    .with_detail("slug", slug)
}

/// `GET /repos/<slug>`: name of the repository's default branch.
pub(crate) async fn repo_default_branch(
    gh: &GithubState,
    token: &GithubToken,
    slug: &str,
) -> AppResult<String> {
    split_slug(slug)?;
    let reply = authed_get_lenient(gh, token, &format!("/repos/{slug}")).await?;
    if reply.status != 200 {
        return Err(if reply.status == 404 {
            repo_not_found(slug)
        } else {
            validation_failed(&reply)
        });
    }
    reply
        .json(&gh.api_base())?
        .get("default_branch")
        .and_then(Value::as_str)
        .filter(|b| !b.is_empty())
        .map(String::from)
        .ok_or_else(|| invalid_response(&gh.api_base()))
}

fn parse_pr_ref(v: &Value) -> Option<GithubPrRef> {
    Some(GithubPrRef {
        number: u32::try_from(v.get("number")?.as_u64()?).ok()?,
        url: v.get("html_url")?.as_str()?.to_string(),
    })
}

/// `GET /repos/<slug>/pulls?head=<owner>:<branch>&state=open`: the open pull request of a branch, if any.
pub(crate) async fn find_open_pr(
    gh: &GithubState,
    token: &GithubToken,
    slug: &str,
    branch: &str,
) -> AppResult<Option<GithubPrRef>> {
    let (owner, _) = split_slug(slug)?;
    let head = encode_segment(&format!("{owner}:{branch}"));
    let path = format!("/repos/{slug}/pulls?state=open&per_page=1&head={head}");
    let reply = authed_get_lenient(gh, token, &path).await?;
    if reply.status != 200 {
        return Err(if reply.status == 404 {
            repo_not_found(slug)
        } else {
            validation_failed(&reply)
        });
    }
    let v = reply.json(&gh.api_base())?;
    let list = v
        .as_array()
        .ok_or_else(|| invalid_response(&gh.api_base()))?;
    Ok(list.first().and_then(parse_pr_ref))
}

/// Contents of the pull request to open.
pub(crate) struct NewPullRequest<'a> {
    pub slug: &'a str,
    /// Branch to merge, in `slug`'s repository.
    pub head: &'a str,
    pub base: &'a str,
    pub title: &'a str,
    pub body: &'a str,
    pub draft: bool,
}

/// `POST /repos/<slug>/pulls`.
pub(crate) async fn create_pull_request(
    gh: &GithubState,
    token: &GithubToken,
    pr: &NewPullRequest<'_>,
) -> AppResult<GithubPrRef> {
    split_slug(pr.slug)?;
    let body = json!({
        "title": pr.title, "head": pr.head, "base": pr.base, "body": pr.body, "draft": pr.draft,
    });
    let reply =
        authed_post_json_lenient(gh, token, &format!("/repos/{}/pulls", pr.slug), &body).await?;
    match reply.status {
        404 => Err(repo_not_found(pr.slug)),
        422 => Err(pr_validation_failed(&reply, pr)),
        _ => parse_pr_ref(&reply.json(&gh.api_base())?)
            .ok_or_else(|| invalid_response(&gh.api_base())),
    }
}

/// 422 on `POST …/pulls`. GitHub's messages are what tells the cases apart:
/// - "A pull request already exists for …" → `ALREADY_EXISTS { what: "github-pr" }`,
/// - "No commits between <base> and <head>" → `INVALID_ARGUMENT { field: "branch", reason: "no-commits" }`,
/// - `head` invalid → the branch is not on GitHub: `NOT_FOUND { what: "remote-branch" }`,
/// - `base` invalid → `INVALID_ARGUMENT { field: "base" }`,
/// - anything else → `INVALID_ARGUMENT { field }` with GitHub's message.
fn pr_validation_failed(reply: &Reply, pr: &NewPullRequest<'_>) -> AppError {
    let v: Value = serde_json::from_slice(&reply.body).unwrap_or(Value::Null);
    let errors: Vec<&Value> = v
        .get("errors")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .collect();
    let top = v.get("message").and_then(Value::as_str).unwrap_or("");
    let messages: Vec<&str> = errors
        .iter()
        .filter_map(|e| e.get("message").and_then(Value::as_str))
        .chain(std::iter::once(top))
        .filter(|m| !m.is_empty())
        .collect();
    let find = |needle: &str| {
        messages
            .iter()
            .copied()
            .find(|m| m.to_ascii_lowercase().contains(needle))
    };
    if let Some(m) = find("already exists") {
        return AppError::already_exists("github-pr", m);
    }
    if let Some(m) = find("no commits between") {
        return AppError::invalid_argument_reason("branch", "no-commits", m);
    }
    let invalid_field = |name: &str| {
        errors.iter().any(|e| {
            e.get("field").and_then(Value::as_str) == Some(name)
                && e.get("code").and_then(Value::as_str) == Some("invalid")
        })
    };
    if invalid_field("head") {
        return AppError::not_found(
            "remote-branch",
            format!("The branch {} is not on GitHub. Push it first.", pr.head),
        )
        .with_detail("name", pr.head);
    }
    if invalid_field("base") {
        return AppError::invalid_argument(
            "base",
            format!("The branch {} does not exist on GitHub.", pr.base),
        );
    }
    let field = errors
        .first()
        .and_then(|e| e.get("field"))
        .and_then(Value::as_str)
        .unwrap_or("title");
    AppError::invalid_argument(
        field,
        messages
            .first()
            .copied()
            .unwrap_or("GitHub refused the pull request."),
    )
}

#[derive(Deserialize)]
struct RawRepo {
    full_name: String,
    clone_url: String,
    ssh_url: String,
    #[serde(default)]
    private: bool,
    #[serde(default)]
    fork: bool,
    description: Option<String>,
    updated_at: Option<String>,
    default_branch: Option<String>,
}

pub(crate) fn parse_repos(v: &Value) -> Option<Vec<GithubRepo>> {
    let raw: Vec<RawRepo> = serde_json::from_value(v.clone())
        .inspect_err(|e| tracing::debug!(error = %e, "unexpected shape of the repositories list"))
        .ok()?;
    Some(
        raw.into_iter()
            .map(|r| GithubRepo {
                full_name: r.full_name,
                clone_url: r.clone_url,
                ssh_url: r.ssh_url,
                private: r.private,
                fork: r.fork,
                description: r.description,
                updated_at: r.updated_at.unwrap_or_default(),
                default_branch: r.default_branch.unwrap_or_else(|| "main".to_string()),
            })
            .collect(),
    )
}

/// True if the `Link` header contains `rel="next"`.
pub(crate) fn link_has_next(link: &str) -> bool {
    static RE: OnceLock<Option<Regex>> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"(?i);\s*rel\s*=\s*"?next"?"#).ok())
        .as_ref()
        // The constant pattern always compiles (the tests run it); without it there is no next page to follow.
        .is_some_and(|re| re.is_match(link))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// reqwest is compiled without crypto supplier: the customer construction (production, including TLS) must not
    /// neither panic or fail once `ring` is installed.
    #[test]
    fn production_client_builds_with_the_ring_provider() {
        let gh =
            GithubState::with_store(false, Box::new(crate::github::keyring::MemoryStore::new()));
        assert!(gh.http().is_ok());
        assert!(GithubState::new(true).http().is_ok());
    }

    #[test]
    fn proxy_change_rebuilds_the_client() {
        let gh =
            GithubState::with_store(false, Box::new(crate::github::keyring::MemoryStore::new()));
        assert!(gh.http().is_ok());
        gh.set_proxy(ProxySetting::Manual("http://127.0.0.1:3128".into()));
        assert!(gh.client.lock().unwrap().is_none());
        assert!(gh.http().is_ok());
        gh.set_proxy(ProxySetting::Manual("socks5h://127.0.0.1:1080".into()));
        assert!(gh.http().is_ok());
        gh.set_proxy(ProxySetting::None);
        assert!(gh.http().is_ok());
    }

    #[test]
    fn link_header_next_detection() {
        assert!(link_has_next(
            r#"<https://api.github.com/user/repos?page=2>; rel="next", <https://api.github.com/user/repos?page=3>; rel="last""#
        ));
        assert!(!link_has_next(
            r#"<https://api.github.com/user/repos?page=1>; rel="prev", <https://api.github.com/user/repos?page=1>; rel="first""#
        ));
        assert!(!link_has_next(""));
        // the URL itself should not make a rel="next"
        assert!(!link_has_next(r#"<https://x.test/?q=next>; rel="last""#));
    }

    #[test]
    fn repos_are_mapped_with_defaults() {
        let v = json!([
            { "full_name": "octo-test/alpha", "clone_url": "https://github.com/octo-test/alpha.git",
              "ssh_url": "git@github.com:octo-test/alpha.git", "private": false, "fork": false,
              "Description": null, "updated_at": "2024-01-02T03:04:05Z", "default_branch": "main", "id": 1 },
            { "full_name": "octo-test/beta", "clone_url": "c", "ssh_url": "s", "private": true, "fork": true,
              "Description": "d" }
        ]);
        let repos = parse_repos(&v).unwrap();
        assert_eq!(repos.len(), 2);
        assert_eq!(repos[0].full_name, "octo-test/alpha");
        assert_eq!(repos[0].description, None);
        assert!(repos[1].private && repos[1].fork);
        assert_eq!(repos[1].default_branch, "main");
        assert_eq!(repos[1].updated_at, "");
        assert!(parse_repos(&json!({"message": "Bad credentials"})).is_none());
    }

    #[test]
    fn repo_names() {
        for ok in ["a", "my-repo", "x.y_z", "A1"] {
            assert!(valid_repo_name(ok), "{ok}");
        }
        for bad in ["", ".", "..", "a b", "é", "a/b", &"x".repeat(101)] {
            assert!(!valid_repo_name(bad), "{bad}");
        }
    }

    #[test]
    fn validation_failed_maps_name_taken_and_other_errors() {
        let gh = GithubState::new(true);
        let reply = |body: Value| Reply {
            status: 422,
            link: None,
            body: serde_json::to_vec(&body).unwrap(),
        };
        let e = check(
            &gh,
            "https://api.github.com",
            reply(json!({ "message": "Repository creation failed.",
                "errors": [{ "resource": "Repository", "code": "custom", "field": "name",
                             "message": "name already exists on this account" }] })),
        )
        .err()
        .unwrap();
        assert_eq!(e.code, ErrorCode::AlreadyExists);
        assert_eq!(e.detail("what").unwrap(), "github-repo");
        let e = check(
            &gh,
            "https://api.github.com",
            reply(json!({ "message": "Validation Failed" })),
        )
        .err()
        .unwrap();
        assert_eq!(e.code, ErrorCode::InvalidArgument);
        assert_eq!(e.message, "Validation Failed");
    }

    #[test]
    fn unauthorized_clears_token_and_asks_for_github_login() {
        let gh = GithubState::new(true);
        gh.store_token("gho_abc").unwrap();
        let err = check(
            &gh,
            "https://api.github.com",
            Reply {
                status: 401,
                link: None,
                body: vec![],
            },
        )
        .err()
        .unwrap();
        assert_eq!(err.code, ErrorCode::AuthRequired);
        assert_eq!(err.detail("github").unwrap(), true);
        assert!(!gh.has_token());
        assert!(gh.stored_token().unwrap().is_none());
    }

    #[test]
    fn other_statuses_map_to_codes() {
        let gh = GithubState::new(true);
        let ok = check(
            &gh,
            "https://api.github.com",
            Reply {
                status: 200,
                link: None,
                body: vec![],
            },
        );
        assert!(ok.is_ok());
        let e = check(
            &gh,
            "https://api.github.com",
            Reply {
                status: 403,
                link: None,
                body: vec![],
            },
        )
        .err()
        .unwrap();
        assert_eq!(
            (e.code, e.detail("reason").unwrap().as_str()),
            (ErrorCode::AuthRequired, Some("forbidden"))
        );
        let e = check(
            &gh,
            "https://api.github.com",
            Reply {
                status: 502,
                link: None,
                body: vec![],
            },
        )
        .err()
        .unwrap();
        assert_eq!(e.code, ErrorCode::Network);
    }
}
