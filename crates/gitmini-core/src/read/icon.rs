//! `repo_icon`: the picture that stands for a repository on its tab (the favicon of the site it is, or the icon of
//! the app).
//!
//! Looked for in the working tree, with no subprocess, in this order: the `<link rel="icon">` of its page, the icons
//! its Tauri configuration lists, then the usual file names. The answer is a `data:` URL: the page's policy lets
//! images in with `data:` only, and the front has no access to files. Nothing found, or anything doubtful (too big,
//! not what its bytes say, outside the repository), is `None`: the tab keeps its letter.
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use regex::Regex;

use crate::error::AppResult;
use crate::read::status::RepoArgs;
use crate::state::AppState;

/// Larger than this is not an icon: a favicon is a few KB, an app icon a few tens.
const MAX_BYTES: u64 = 256 * 1024;
/// A page is read for its `<head>` only; this much is more than any head.
const MAX_PAGE_BYTES: u64 = 512 * 1024;

/// Where the page of a front end usually is, from the repository root.
const PAGE_DIRS: [&str; 6] = ["", "public", "web", "web/public", "frontend", "app"];
/// Where its icons usually are (what a page calls `/favicon.svg` lives in `public/` or `static/`).
const ASSET_DIRS: [&str; 10] = [
    "",
    "public",
    "static",
    "web/public",
    "web",
    "app/public",
    "frontend/public",
    "assets",
    "src/assets",
    "src-tauri/icons",
];
/// The usual names, the best first: vector, then the larger rasters, then `.ico`.
const NAMES: [&str; 8] = [
    "favicon.svg",
    "icon.svg",
    "logo.svg",
    "icon.png",
    "favicon.png",
    "apple-touch-icon.png",
    "logo.png",
    "favicon.ico",
];

/// Compiles one of the built-in patterns. One that does not compile is logged, once, and its users find no icon.
fn compile(pattern: &str) -> Option<Regex> {
    match Regex::new(pattern) {
        Ok(re) => Some(re),
        Err(e) => {
            tracing::error!(error = %e, pattern, "A repository icon pattern does not compile");
            None
        }
    }
}

static LINK_TAG: LazyLock<Option<Regex>> = LazyLock::new(|| compile(r"(?is)<link\b[^>]*>"));
static ATTRIBUTE: LazyLock<Option<Regex>> =
    LazyLock::new(|| compile(r#"(?is)\b(rel|href)\s*=\s*(?:"([^"]*)"|'([^']*)')"#));

pub async fn repo_icon(state: &AppState, args: RepoArgs) -> AppResult<Option<String>> {
    let repo = state.repo(args.repo_id)?;
    repo.ensure_present()?;
    let root = repo.workdir.clone();
    Ok(tokio::task::spawn_blocking(move || find_icon(&root)).await?)
}

/// The icon of the repository whose working tree is `root`, as a `data:` URL.
pub fn find_icon(root: &Path) -> Option<String> {
    let root = root.canonicalize().ok()?;
    from_pages(&root)
        .or_else(|| from_tauri(&root))
        .or_else(|| from_names(&root))
}

/// The icons the `index.html` of the front end declares: `rel="icon"` first, then the touch icons.
fn from_pages(root: &Path) -> Option<String> {
    let (link_tag, attribute) = (LINK_TAG.as_ref()?, ATTRIBUTE.as_ref()?);
    for dir in PAGE_DIRS {
        let page_dir = root.join(dir);
        let Some(html) = read_text(&page_dir.join("index.html"), root) else {
            continue;
        };
        let found = icon_links(link_tag, attribute, &html)
            .iter()
            .flat_map(|href| page_paths(root, &page_dir, href))
            .find_map(|path| load(root, &path));
        if found.is_some() {
            return found;
        }
    }
    None
}

/// The `href`s of the icon links of `html`: the `rel="icon"` ones first, then the touch icons, in document order
/// inside each kind.
fn icon_links(link_tag: &Regex, attribute: &Regex, html: &str) -> Vec<String> {
    let mut links: Vec<(bool, String)> = Vec::new();
    for tag in link_tag.find_iter(html) {
        let (Some(rel), Some(href)) = rel_and_href(attribute, tag.as_str()) else {
            continue;
        };
        let has = |kind: &str| rel.split_whitespace().any(|r| r == kind);
        if has("icon") {
            links.push((false, href));
        } else if has("apple-touch-icon") {
            links.push((true, href));
        }
    }
    links.sort_by_key(|(touch, _)| *touch); // stable: the document order is kept inside each kind
    links.into_iter().map(|(_, href)| href).collect()
}

/// The `rel` (lower-cased) and the `href` of a `<link>` tag; the last occurrence of an attribute wins.
fn rel_and_href(attribute: &Regex, tag: &str) -> (Option<String>, Option<String>) {
    let (mut rel, mut href) = (None, None);
    for cap in attribute.captures_iter(tag) {
        let value = cap
            .get(2)
            .or_else(|| cap.get(3))
            .map_or("", |m| m.as_str())
            .to_string();
        match cap[1].to_ascii_lowercase().as_str() {
            "rel" => rel = Some(value.to_ascii_lowercase()),
            _ => href = Some(value),
        }
    }
    (rel, href)
}

/// Where the file a page's `href` names can be: next to the page, or where the build serves `/…` from.
fn page_paths(root: &Path, page_dir: &Path, href: &str) -> Vec<PathBuf> {
    let href = href.split(['?', '#']).next().unwrap_or("").trim();
    let href = href.strip_prefix("%PUBLIC_URL%").unwrap_or(href);
    if href.is_empty()
        || href.contains("://")
        || href.starts_with("//")
        || href.starts_with("data:")
    {
        return Vec::new();
    }
    let rooted = href.starts_with('/');
    let relative = href.trim_start_matches('/');
    if relative.split('/').any(|part| part == "..") {
        return Vec::new();
    }
    let mut out = vec![
        page_dir.join("public").join(relative),
        page_dir.join(relative),
    ];
    if rooted {
        out.push(root.join("public").join(relative));
        out.push(root.join(relative));
    }
    out
}

/// The PNGs of `bundle.icon` in `tauri.conf.json`, the one named `icon.png` or 128 px first.
fn from_tauri(root: &Path) -> Option<String> {
    for conf in ["src-tauri/tauri.conf.json", "tauri.conf.json"] {
        let path = root.join(conf);
        let Some(text) = read_text(&path, root) else {
            continue;
        };
        let Ok(json) = serde_json::from_str::<serde_json::Value>(&text) else {
            continue;
        };
        let icons = json
            .pointer("/bundle/icon")
            .or_else(|| json.pointer("/tauri/bundle/icon"))
            .and_then(|v| v.as_array());
        let Some(icons) = icons else { continue };
        let base = path.parent()?.to_path_buf();
        let mut pngs: Vec<&str> = icons
            .iter()
            .filter_map(|v| v.as_str())
            .filter(|s| s.to_ascii_lowercase().ends_with(".png"))
            .collect();
        let rank = |s: &&str| {
            let name = s.rsplit('/').next().unwrap_or(s);
            if name.eq_ignore_ascii_case("icon.png") {
                0
            } else if name.starts_with("128x128") {
                1
            } else {
                2
            }
        };
        pngs.sort_by_key(rank); // stable: the order of the file is kept inside each rank
        for icon in pngs {
            if icon.split(['/', '\\']).any(|part| part == "..") {
                continue;
            }
            if let Some(url) = load(root, &base.join(icon)) {
                return Some(url);
            }
        }
    }
    None
}

fn from_names(root: &Path) -> Option<String> {
    for name in NAMES {
        for dir in ASSET_DIRS {
            if let Some(url) = load(root, &root.join(dir).join(name)) {
                return Some(url);
            }
        }
    }
    None
}

/// A text file of the repository, if it is there and not huge.
fn read_text(path: &Path, root: &Path) -> Option<String> {
    let bytes = read_inside(path, root, MAX_PAGE_BYTES)?;
    String::from_utf8(bytes).ok()
}

/// The bytes of `path` when it is a regular file inside `root` (a link out of the repository is not followed) of at
/// most `max` bytes.
fn read_inside(path: &Path, root: &Path, max: u64) -> Option<Vec<u8>> {
    let real = path.canonicalize().ok()?;
    if !real.starts_with(root) {
        return None;
    }
    let meta = std::fs::metadata(&real).ok()?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > max {
        return None;
    }
    std::fs::read(&real).ok()
}

/// `data:` URL of the image at `path`, if it is one the page can show and its bytes agree.
fn load(root: &Path, path: &Path) -> Option<String> {
    let bytes = read_inside(path, root, MAX_BYTES)?;
    let mime = sniff(&bytes)?;
    Some(format!("data:{mime};base64,{}", STANDARD.encode(bytes)))
}

/// What the bytes are, not what the name says. Only images a web view shows in an `<img>` and that run nothing there.
fn sniff(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
        Some("image/png")
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("image/jpeg")
    } else if bytes.starts_with(b"GIF8") {
        Some("image/gif")
    } else if bytes.len() > 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else if bytes.starts_with(&[0, 0, 1, 0]) {
        Some("image/x-icon")
    } else {
        let head = String::from_utf8_lossy(&bytes[..bytes.len().min(4096)]).to_ascii_lowercase();
        head.contains("<svg").then_some("image/svg+xml")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PNG: &[u8] = &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 1, 2, 3];
    const SVG: &str =
        r#"<?xml version="1.0"?><svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1 1"/>"#;

    fn write(root: &Path, rel: &str, bytes: &[u8]) {
        let path = root.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    fn mime(url: &str) -> &str {
        url.strip_prefix("data:")
            .unwrap()
            .split(';')
            .next()
            .unwrap()
    }

    #[test]
    fn nothing_found_is_none() {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), "README.md", b"# hello");
        assert_eq!(find_icon(dir.path()), None);
    }

    #[test]
    fn the_icon_a_page_declares_wins_over_the_usual_names() {
        let dir = tempfile::tempdir().unwrap();
        write(
            dir.path(),
            "index.html",
            br#"<html><head><LINK rel='icon' href="/brand.png?v=3"></head></html>"#,
        );
        write(dir.path(), "public/brand.png", PNG);
        write(dir.path(), "public/favicon.svg", SVG.as_bytes());
        let url = find_icon(dir.path()).unwrap();
        assert_eq!(mime(&url), "image/png");
        assert_eq!(
            url,
            format!("data:image/png;base64,{}", STANDARD.encode(PNG))
        );
    }

    #[test]
    fn a_page_in_a_subfolder_and_the_touch_icon_after_the_icon() {
        let dir = tempfile::tempdir().unwrap();
        write(
            dir.path(),
            "web/index.html",
            br#"<link rel="apple-touch-icon" href="/touch.png"><link rel="shortcut icon" href="/site.svg">"#,
        );
        write(dir.path(), "web/public/touch.png", PNG);
        write(dir.path(), "web/public/site.svg", SVG.as_bytes());
        assert_eq!(mime(&find_icon(dir.path()).unwrap()), "image/svg+xml");
    }

    #[test]
    fn a_remote_or_inline_href_is_not_followed() {
        let dir = tempfile::tempdir().unwrap();
        write(
            dir.path(),
            "index.html",
            br#"<link rel="icon" href="https://example.com/a.png"><link rel="icon" href="data:image/png;base64,AAAA">"#,
        );
        assert_eq!(find_icon(dir.path()), None);
    }

    #[test]
    fn the_tauri_configuration_gives_the_png_named_icon() {
        let dir = tempfile::tempdir().unwrap();
        write(
            dir.path(),
            "src-tauri/tauri.conf.json",
            br#"{"bundle":{"icon":["icons/32x32.png","icons/icon.icns","icons/icon.png","icons/icon.ico"]}}"#,
        );
        write(dir.path(), "src-tauri/icons/32x32.png", b"\x89PNGsmall");
        write(dir.path(), "src-tauri/icons/icon.png", PNG);
        let url = find_icon(dir.path()).unwrap();
        assert_eq!(
            url,
            format!("data:image/png;base64,{}", STANDARD.encode(PNG))
        );
    }

    #[test]
    fn the_usual_names_are_tried_best_first() {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), "favicon.ico", &[0, 0, 1, 0, 1, 0]);
        write(dir.path(), "static/icon.png", PNG);
        assert_eq!(mime(&find_icon(dir.path()).unwrap()), "image/png");
        write(dir.path(), "public/favicon.svg", SVG.as_bytes());
        assert_eq!(mime(&find_icon(dir.path()).unwrap()), "image/svg+xml");
    }

    #[test]
    fn what_the_bytes_say_counts_not_the_name() {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), "favicon.svg", b"<script>alert(1)</script>");
        write(dir.path(), "icon.png", b"not a png");
        assert_eq!(find_icon(dir.path()), None);
        // An icon in an unsupported format is skipped, the next candidate is used.
        write(dir.path(), "src-tauri/icons/icon.png", PNG);
        assert_eq!(mime(&find_icon(dir.path()).unwrap()), "image/png");
    }

    #[test]
    fn a_file_that_is_too_big_or_empty_is_not_an_icon() {
        let dir = tempfile::tempdir().unwrap();
        let mut big = PNG.to_vec();
        big.resize(MAX_BYTES as usize + 1, 0);
        write(dir.path(), "icon.png", &big);
        write(dir.path(), "favicon.png", b"");
        assert_eq!(find_icon(dir.path()), None);
        big.truncate(MAX_BYTES as usize);
        write(dir.path(), "icon.png", &big);
        assert!(find_icon(dir.path()).is_some());
    }

    #[cfg(unix)]
    #[test]
    fn a_link_out_of_the_repository_is_not_followed() {
        let outside = tempfile::tempdir().unwrap();
        write(outside.path(), "secret.png", PNG);
        let dir = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(
            outside.path().join("secret.png"),
            dir.path().join("icon.png"),
        )
        .unwrap();
        assert_eq!(find_icon(dir.path()), None);
        // A link that stays inside is fine.
        write(dir.path(), "assets/real.png", PNG);
        std::os::unix::fs::symlink(
            dir.path().join("assets/real.png"),
            dir.path().join("favicon.png"),
        )
        .unwrap();
        assert!(find_icon(dir.path()).is_some());
    }

    #[test]
    fn a_parent_folder_in_an_href_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let inner = dir.path().join("repo");
        write(
            &inner,
            "index.html",
            br#"<link rel="icon" href="../outside.png">"#,
        );
        write(dir.path(), "outside.png", PNG);
        assert_eq!(find_icon(&inner), None);
    }
}
