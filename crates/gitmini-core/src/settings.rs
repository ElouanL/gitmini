//! `settings.json` and list of recent repositories. Property of the
//!
//! File format: a flat JSON object.
//! - a key by setting (`"theme"`, `"pull.mode"`, `"editor.command"`, `"graph.dimUnreachable"`, `"fetch.auto"`,
//!   `"diff.contextLines"`, `"palette.recent"`, `"layout"`), only those that the user has modified (the default
//!   values in §5.5 complete the reading);
//! - `"recent"`: table `[{ "path", "name", "lastOpened" }]` (10 max, more recent first), managed by the backend
//!   alone: this is not a setting (`settings_set` refuses it, `settings_get` does not return it).
//!
//! Any writing rereads the file, only changes its key and writes it atomicly (temporary file in the
//! same folder, then `rename`): if two instances of gitmini turn, the last writer wins **by key**.
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Deserialize;
use serde_json::{Map, Value, json};
use specta::Type;

use crate::error::{AppError, AppResult};
use crate::state::{AppState, lock_or_recover};
use crate::types::{RecentRepo, Settings};

pub const SETTINGS_FILE: &str = "settings.json";
pub const SETTINGS_BACKUP_FILE: &str = "settings.json.bak";
/// Key to the recent list in `settings.json` (never exhibited by `settings_get` / `settings_set`).
pub const RECENT_KEY: &str = "recent";
pub const MAX_RECENT: usize = 10;

#[derive(Debug, Clone, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct SettingsSetArgs {
    pub key: String,
    #[specta(type = serde_json::Value)]
    pub value: serde_json::Value,
}

// - - Default values and validation (§5.5)
/// Default values of the table in §5.5 (`layout`: default of 03).
pub fn defaults() -> Settings {
    let mut m = Settings::new();
    m.insert("theme".into(), json!("system"));
    m.insert("updates.auto".into(), json!(true));
    m.insert("updates.channel".into(), json!("stable"));
    m.insert("pull.mode".into(), json!("ff-only"));
    m.insert("editor.command".into(), Value::Null);
    m.insert("graph.dimUnreachable".into(), json!(true));
    m.insert("layout".into(), default_layout());
    m.insert("workspace.tabs".into(), Value::Null);
    m.insert("network.proxy.mode".into(), json!("system"));
    m.insert("network.proxy.url".into(), Value::Null);
    m.insert("fetch.auto".into(), json!(2));
    m.insert("diff.contextLines".into(), json!(DIFF_CONTEXT_DEFAULT));
    m.insert("palette.recent".into(), json!([]));
    m
}

fn default_layout() -> Value {
    json!({ "left": 240, "right": 360, "leftCollapsed": false, "rightCollapsed": false })
}

fn invalid_value(message: impl Into<String>) -> AppError {
    AppError::invalid_argument("value", message)
}

fn expect_enum(key: &str, value: &Value, allowed: &[&str]) -> AppResult<Value> {
    match value.as_str() {
        Some(s) if allowed.contains(&s) => Ok(value.clone()),
        _ => Err(invalid_value(format!(
            "Invalid value for {key}: expected {}.",
            allowed.join(", ")
        ))),
    }
}

/// Minutes between two background fetches (`fetch.auto`), `0` = never. The frontend offers exactly these.
pub const FETCH_AUTO_MINUTES: &[u64] = &[0, 2, 5, 15, 30];

fn expect_fetch_auto(key: &str, value: &Value) -> AppResult<Value> {
    match value.as_u64() {
        Some(m) if FETCH_AUTO_MINUTES.contains(&m) => Ok(json!(m)),
        _ => Err(invalid_value(format!(
            "Invalid value for {key}: expected a number of minutes among {}.",
            FETCH_AUTO_MINUTES
                .iter()
                .map(u64::to_string)
                .collect::<Vec<_>>()
                .join(", ")
        ))),
    }
}

/// Unchanged lines shown around each change of a diff (`diff.contextLines`). The frontend offers exactly these; the
/// diff commands themselves take any number from 1 to `read::diff::MAX_CONTEXT_LINES`.
pub const DIFF_CONTEXT_CHOICES: &[u64] = &[1, 3, 5, 10, 25];
/// Default of `diff.contextLines`: what `git diff` shows.
pub const DIFF_CONTEXT_DEFAULT: u64 = crate::read::diff::CONTEXT_LINES as u64;

fn expect_diff_context(key: &str, value: &Value) -> AppResult<Value> {
    match value.as_u64() {
        Some(n) if DIFF_CONTEXT_CHOICES.contains(&n) => Ok(json!(n)),
        _ => Err(invalid_value(format!(
            "Invalid value for {key}: expected a number of lines among {}.",
            DIFF_CONTEXT_CHOICES
                .iter()
                .map(u64::to_string)
                .collect::<Vec<_>>()
                .join(", ")
        ))),
    }
}

/// Commands the palette remembers (`palette.recent`), most recent first. The frontend keeps fewer
/// (`MAX_RECENT_COMMANDS`); this only bounds what a hand-edited or newer `settings.json` can make us hold.
pub const PALETTE_RECENT_MAX: usize = 20;
/// Longest action id accepted in `palette.recent` (`git.pullFfOnly`...).
pub const PALETTE_COMMAND_ID_MAX: usize = 100;

/// A list of command ids: each a non-empty string, repeated ids collapse onto their first (most recent) occurrence.
fn expect_palette_recent(key: &str, value: &Value) -> AppResult<Value> {
    let invalid = || {
        invalid_value(format!(
            "Invalid value for {key}: expected a list of at most {PALETTE_RECENT_MAX} command ids."
        ))
    };
    let items = value.as_array().ok_or_else(invalid)?;
    let mut ids: Vec<&str> = Vec::with_capacity(items.len());
    for item in items {
        let id = item
            .as_str()
            .filter(|id| !id.is_empty() && id.len() <= PALETTE_COMMAND_ID_MAX)
            .ok_or_else(invalid)?;
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    if ids.len() > PALETTE_RECENT_MAX {
        return Err(invalid());
    }
    Ok(json!(ids))
}

fn expect_bool(key: &str, value: &Value) -> AppResult<Value> {
    match value {
        Value::Bool(_) => Ok(value.clone()),
        _ => Err(invalid_value(format!(
            "Invalid value for \"{key}\": a Boolean is expected."
        ))),
    }
}

/// Accepted widths for `layout` (px). Closer terminal front (left 180–400, right 280–600, 03); backend
/// refuses only the absurd and leaves room for wide or narrow windows.
pub const LAYOUT_LEFT_RANGE: (f64, f64) = (160.0, 600.0);
pub const LAYOUT_RIGHT_RANGE: (f64, f64) = (240.0, 900.0);

fn expect_layout(value: &Value) -> AppResult<Value> {
    let bad = || {
        invalid_value(
            "Invalid value for \"layout\": { left, right, leftCollapsed, rightCollapsed } expected.",
        )
    };
    let obj = value.as_object().ok_or_else(bad)?;
    if obj.len() != 4 {
        return Err(bad());
    }
    for (width, (min, max)) in [("left", LAYOUT_LEFT_RANGE), ("right", LAYOUT_RIGHT_RANGE)] {
        match obj.get(width).and_then(Value::as_f64) {
            Some(w) if w.is_finite() && (min..=max).contains(&w) => {}
            _ => {
                return Err(invalid_value(format!(
                    "Invalid width for \"layout.{width}\": between {min} and {max} px."
                )));
            }
        }
    }
    for flag in ["leftCollapsed", "rightCollapsed"] {
        if !obj.get(flag).is_some_and(Value::is_boolean) {
            return Err(bad());
        }
    }
    Ok(value.clone())
}

/// Cuts the `editor.command` template to argv (`shlex`, never shell, ).
/// decoupable, without `{path}`, or whose program (first word) would contain `{path}` / `{line}` (this
/// run the file to open).
pub fn parse_editor_template(template: &str) -> AppResult<Vec<String>> {
    let argv = shlex::split(template)
        .ok_or_else(|| invalid_value("Invalid editor command: quotation marks are not closed."))?;
    let Some(program) = argv.first() else {
        return Err(invalid_value("Empty editor command."));
    };
    if program.contains("{path}") || program.contains("{line}") {
        return Err(invalid_value(
            "The editor's program name cannot contain {path} or {line}.",
        ));
    }
    if !argv.iter().any(|a| a.contains("{path}")) {
        return Err(invalid_value(
            "The editor command must contain {path} (e.g. code -g {path}:{line}).",
        ));
    }
    Ok(argv)
}

/// Checks a proxy URL: `http`, `https`, `socks5` or `socks5h` scheme, a host, no path.
fn parse_proxy_url(s: &str) -> AppResult<url::Url> {
    let invalid = || {
        invalid_value(
            "Invalid proxy URL: expected scheme://host:port (http, https, socks5 or socks5h).",
        )
    };
    let url = url::Url::parse(s).map_err(|_| invalid())?;
    if !matches!(url.scheme(), "http" | "https" | "socks5" | "socks5h")
        || url.host_str().is_none_or(str::is_empty)
        || !matches!(url.path(), "" | "/")
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(invalid());
    }
    Ok(url)
}

/// Visual themes accepted by the `theme` setting.
const THEMES: [&str; 7] = [
    "system",
    "light",
    "dark",
    "octobre-rose",
    "retro",
    "ocean",
    "foret",
];

/// `editor.command`: `null` or text. Blank text is `null`; anything else must be a valid template.
fn expect_editor_command(value: &Value) -> AppResult<Value> {
    match value {
        Value::Null => Ok(Value::Null),
        Value::String(s) if s.trim().is_empty() => Ok(Value::Null),
        Value::String(s) => {
            parse_editor_template(s)?;
            Ok(value.clone())
        }
        _ => Err(invalid_value(
            "Invalid value for editor.command: expected text or null.",
        )),
    }
}

/// `network.proxy.url`: `null` or text. Blank text is `null`; anything else must be a valid proxy URL (trimmed).
fn expect_proxy_url(value: &Value) -> AppResult<Value> {
    match value {
        Value::Null => Ok(Value::Null),
        Value::String(s) if s.trim().is_empty() => Ok(Value::Null),
        Value::String(s) => {
            parse_proxy_url(s.trim())?;
            Ok(json!(s.trim()))
        }
        _ => Err(invalid_value(
            "Invalid value for network.proxy.url: expected text or null.",
        )),
    }
}

/// `workspace.tabs`: `null`, or `{ paths: [non-empty text], activePath: null | text }`.
fn expect_workspace_tabs(value: &Value) -> AppResult<Value> {
    if value.is_null() {
        return Ok(Value::Null);
    }
    let Some(paths) = value.get("paths").and_then(Value::as_array) else {
        return Err(invalid_value(
            "workspace.tabs.paths: list of paths expected.",
        ));
    };
    if !paths
        .iter()
        .all(|p| p.as_str().is_some_and(|p| !p.is_empty()))
        || !matches!(
            value.get("activePath"),
            Some(Value::Null | Value::String(_))
        )
    {
        return Err(invalid_value(
            "workspace.tabs: invalid paths or active tab.",
        ));
    }
    Ok(value.clone())
}

/// Validates and normalizes a key value. Unknown key (including `recent`) → `INVALID_ARGUMENT { field: "key" }`,
/// valeur invalide → `INVALID_ARGUMENT { field: "value" }`. `editor.command` vide vaut `null`.
pub fn validate(key: &str, value: &Value) -> AppResult<Value> {
    match key {
        "updates.auto" | "graph.dimUnreachable" => expect_bool(key, value),
        "updates.channel" => expect_enum(key, value, &["stable", "beta"]),
        "theme" => expect_enum(key, value, &THEMES),
        "pull.mode" => expect_enum(key, value, &["ff-only", "rebase"]),
        "editor.command" => expect_editor_command(value),
        "fetch.auto" => expect_fetch_auto(key, value),
        "diff.contextLines" => expect_diff_context(key, value),
        "palette.recent" => expect_palette_recent(key, value),
        "network.proxy.mode" => expect_enum(key, value, &["system", "none", "manual"]),
        "network.proxy.url" => expect_proxy_url(value),
        "layout" => expect_layout(value),
        "workspace.tabs" => expect_workspace_tabs(value),
        _ => Err(AppError::invalid_argument(
            "key",
            format!("Unknown setting: \"{key}\"."),
        )),
    }
}

// - - - File
pub fn settings_path(config_dir: &Path) -> PathBuf {
    config_dir.join(SETTINGS_FILE)
}

/// Imports the previous application's settings once, preserving unknown keys and the source file.
/// The desktop bootstrap supplies both paths; tests and the development bridge never call this.
pub fn migrate_legacy_settings(config_dir: &Path, legacy_dir: &Path) -> std::io::Result<()> {
    for file in [SETTINGS_FILE, SETTINGS_BACKUP_FILE] {
        match std::fs::symlink_metadata(config_dir.join(file)) {
            Ok(_) => return Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    let bytes = match std::fs::read(settings_path(legacy_dir)) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    std::fs::create_dir_all(config_dir)?;
    let mut tmp = tempfile::Builder::new()
        .prefix(".settings-migration-")
        .suffix(".tmp")
        .tempfile_in(config_dir)?;
    tmp.write_all(&bytes)?;
    tmp.as_file().sync_all()?;
    match tmp.persist_noclobber(settings_path(config_dir)) {
        Ok(_) => Ok(()),
        // Another instance has already created its configuration. It takes precedence.
        Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
        Err(e) => Err(e.error),
    }
}

enum FileState {
    Missing,
    Unreadable,
    Corrupt,
    Map(Map<String, Value>),
}

fn read_file(config_dir: &Path) -> FileState {
    match std::fs::read(settings_path(config_dir)) {
        Ok(bytes) => match serde_json::from_slice::<Value>(&bytes) {
            Ok(Value::Object(map)) => FileState::Map(map),
            _ => FileState::Corrupt,
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => FileState::Missing,
        Err(_) => FileState::Unreadable,
    }
}

/// Renames an unreadable `settings.json` in `settings.json.bak` (crushes an old `.bak`).
fn backup_corrupt(config_dir: &Path) {
    let _ = std::fs::rename(
        settings_path(config_dir),
        config_dir.join(SETTINGS_BACKUP_FILE),
    );
}

/// Charge `settings.json` (default values of §5.5 for absent or invalid keys). Boolean is `true`
/// if the file was corrupted and was renamed to `settings.json.bak`.
pub fn load(config_dir: &Path) -> (Settings, bool) {
    let mut settings = defaults();
    match read_file(config_dir) {
        FileState::Map(map) => {
            for (key, value) in map {
                if key == RECENT_KEY {
                    continue;
                }
                if let Ok(valid) = validate(&key, &value) {
                    settings.insert(key, valid);
                }
            }
            (settings, false)
        }
        FileState::Corrupt => {
            backup_corrupt(config_dir);
            (settings, true)
        }
        FileState::Missing | FileState::Unreadable => (settings, false),
    }
}

/// Atomic Writing: Temporary file in the same folder, `fsync`, then `rename`.
fn write_atomic(config_dir: &Path, map: &Map<String, Value>, durable: bool) -> std::io::Result<()> {
    std::fs::create_dir_all(config_dir)?;
    let mut tmp = tempfile::Builder::new()
        .prefix(".settings-")
        .suffix(".tmp")
        .tempfile_in(config_dir)?;
    serde_json::to_writer_pretty(&mut tmp, map)?;
    tmp.write_all(b"\n")?;
    if durable {
        // `fsync` complete : several ms (macOS : F_FULLFSYNC awaits the emptying of the entire disk, so the
        // buildings of other processes); reserved for settings chosen by the user, never to recent ones.
        tmp.as_file().sync_all()?;
    }
    tmp.persist(settings_path(config_dir))
        .map_err(|e| e.error)?;
    Ok(())
}

/// Reread the file, apply `f` and rewritten atomically (the file is never written since memory:
/// the keys of another instance or a more recent version are retained).
fn update_file(
    config_dir: &Path,
    durable: bool,
    f: impl FnOnce(&mut Map<String, Value>),
) -> AppResult<()> {
    let mut map = match read_file(config_dir) {
        FileState::Map(map) => map,
        FileState::Corrupt => {
            backup_corrupt(config_dir);
            Map::new()
        }
        FileState::Missing => Map::new(),
        // file present but unreadable (right): do not overwrite it
        FileState::Unreadable => {
            return Err(AppError::internal(
                "Unable to read settings (settings.json inaccessible).",
            ));
        }
    };
    f(&mut map);
    write_atomic(config_dir, &map, durable)
        .map_err(|e| AppError::internal(format!("Could not write settings: {e}")))
}

// ── Commandes

/// Actual settings (default values of §5.5 supplemented by file). A corrupt `settings.json` in
/// Startup is reported by `AppInfo.settingsRecovered`, not here.
pub async fn settings_get(state: &AppState) -> AppResult<Settings> {
    Ok(lock_or_recover(&state.settings).clone())
}

pub async fn settings_set(state: &AppState, args: SettingsSetArgs) -> AppResult<()> {
    let value = validate(&args.key, &args.value)?;
    let io_lock = state.settings_file_lock();
    let _io = lock_or_recover(&io_lock);
    let mut current = lock_or_recover(&state.settings);
    update_file(&state.shared.cfg.config_dir, true, |map| {
        map.insert(args.key.clone(), value.clone());
    })?;
    let proxy_changed = args.key.starts_with("network.proxy.");
    current.insert(args.key, value);
    if proxy_changed {
        state.shared.set_proxy(proxy_from(&current));
    }
    Ok(())
}

/// Current `editor.command` (uncut gabarit), `None` if not defined.
pub fn editor_command(state: &AppState) -> Option<String> {
    match lock_or_recover(&state.settings).get("editor.command") {
        Some(Value::String(s)) if !s.trim().is_empty() => Some(s.clone()),
        _ => None,
    }
}

/// Effective proxy for network traffic (git, GitHub API, updater).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum ProxySetting {
    /// Environment, `~/.gitconfig` and OS proxy (behavior without gitmini setting).
    #[default]
    System,
    /// Direct connection, even if a proxy is configured elsewhere.
    None,
    /// Explicit proxy URL (validated by `validate`).
    Manual(String),
}

/// `network.proxy.*` of a settings map. `manual` without URL is `System`.
pub fn proxy_from(settings: &Settings) -> ProxySetting {
    match settings.get("network.proxy.mode").and_then(Value::as_str) {
        Some("none") => ProxySetting::None,
        Some("manual") => match settings.get("network.proxy.url") {
            Some(Value::String(url)) if !url.is_empty() => ProxySetting::Manual(url.clone()),
            _ => ProxySetting::System,
        },
        _ => ProxySetting::System,
    }
}

/// Current `pull.mode` (`"ff-only"` or `"rebase"`), default `"ff-only"`.
pub fn pull_mode(state: &AppState) -> String {
    match lock_or_recover(&state.settings).get("pull.mode") {
        Some(Value::String(s)) if s == "rebase" => "rebase".into(),
        _ => "ff-only".into(),
    }
}

// ── Recents

/// Recent as written in the file (unreadable entries ignored, max 10).
pub fn recent_list_from_file(config_dir: &Path) -> Vec<RecentRepo> {
    let FileState::Map(map) = read_file(config_dir) else {
        return Vec::new();
    };
    let Some(Value::Array(items)) = map.get(RECENT_KEY) else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|v| serde_json::from_value::<RecentRepo>(v.clone()).ok())
        .take(MAX_RECENT)
        .collect()
}

fn same_path(a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }
    match (Path::new(a).canonicalize(), Path::new(b).canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// `list` as the JSON array stored under [`RECENT_KEY`]. Plain strings: serialization is not expected to fail; if it
/// ever did, it is logged and the list is taken as empty.
fn recent_json(list: &[RecentRepo]) -> Value {
    serde_json::to_value(list).unwrap_or_else(|e| {
        tracing::warn!("recent: list not serialized: {e}");
        Value::Array(Vec::new())
    })
}

fn write_recent(config_dir: &Path, f: impl FnOnce(&mut Vec<RecentRepo>)) -> AppResult<()> {
    let mut list = recent_list_from_file(config_dir);
    let before = recent_json(&list);
    f(&mut list);
    list.truncate(MAX_RECENT);
    let after = recent_json(&list);
    if after == before {
        return Ok(());
    }
    // no `fsync`: a recent lost during a power cut is without consequence
    update_file(config_dir, false, |map| {
        map.insert(RECENT_KEY.into(), after);
    })
}

fn touch_entry(list: &mut Vec<RecentRepo>, path: String, name: String) {
    list.retain(|r| !same_path(&r.path, &path));
    list.insert(
        0,
        RecentRepo {
            path,
            name,
            last_opened: now_iso8601(),
        },
    );
}

/// Place `workdir` at the top of the recent (it replaces its possible previous entry). Synchronous.
pub fn recent_touch(state: &AppState, workdir: &Path, name: &str) -> AppResult<()> {
    let io_lock = state.settings_file_lock();
    let _io = lock_or_recover(&io_lock);
    let path = workdir.to_string_lossy().into_owned();
    write_recent(&state.shared.cfg.config_dir, |list| {
        touch_entry(list, path, name.to_string())
    })
}

/// Remove `path` from the recent (opening refused: non-repository, repository bare, path disappeared). Synchronous.
pub fn recent_forget(state: &AppState, path: &str) -> AppResult<()> {
    let io_lock = state.settings_file_lock();
    let _io = lock_or_recover(&io_lock);
    write_recent(&state.shared.cfg.config_dir, |list| {
        list.retain(|r| !same_path(&r.path, path))
    })
}

/// Like [`recent_touch`], **without waiting** the disc: writing starts in `spawn_blocking` and
/// [`recent_list_flushed`] is waiting for it. `repo_open` should never depend on file writing.
pub fn recent_touch_background(state: &AppState, workdir: &Path, name: &str) {
    let lock = state.settings_file_lock();
    let dir = state.shared.cfg.config_dir.clone();
    let (path, name) = (workdir.to_string_lossy().into_owned(), name.to_string());
    state.track_recent_write(tokio::task::spawn_blocking(move || {
        let _io = lock_or_recover(&lock);
        if let Err(e) = write_recent(&dir, |list| touch_entry(list, path, name)) {
            tracing::warn!("recent: {e}");
        }
    }));
}

/// Like [`recent_forget`], without waiting for the disc (see [`recent_touch_background`]).
pub fn recent_forget_background(state: &AppState, path: &str) {
    let lock = state.settings_file_lock();
    let dir = state.shared.cfg.config_dir.clone();
    let path = path.to_string();
    state.track_recent_write(tokio::task::spawn_blocking(move || {
        let _io = lock_or_recover(&lock);
        if let Err(e) = write_recent(&dir, |list| list.retain(|r| !same_path(&r.path, &path))) {
            tracing::warn!("recent: {e}");
        }
    }));
}

/// List of recent (release on disk: also reflects another instance of gitmini).
pub fn recent_list(state: &AppState) -> Vec<RecentRepo> {
    let io_lock = state.settings_file_lock();
    let _io = lock_or_recover(&io_lock);
    recent_list_from_file(&state.shared.cfg.config_dir)
}

/// Wait for the writings of recent launches in the background, then read the list.
pub async fn recent_list_flushed(state: &AppState) -> Vec<RecentRepo> {
    for write in state.take_recent_writes() {
        let _ = write.await;
    }
    recent_list(state)
}

// ── Dates

/// `2026-10-02T12:34:56Z` for `secs` seconds from epoch (UTC).
pub fn iso8601_utc(secs: i64) -> String {
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

pub fn now_iso8601() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    iso8601_utc(secs)
}

/// Days since 1970-01-01 → (year, month, day) of the Gregorian calendar (algorithm of H. Hinnant).
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    ((yoe + era * 400) + i64::from(m <= 2), m, d)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iso8601_known_dates() {
        assert_eq!(iso8601_utc(0), "1970-01-01T00:00:00Z");
        assert_eq!(iso8601_utc(951_782_400), "2000-02-29T00:00:00Z");
        assert_eq!(iso8601_utc(1_700_000_000), "2023-11-14T22:13:20Z");
        assert_eq!(iso8601_utc(4_102_444_799), "2099-12-31T23:59:59Z");
        assert_eq!(iso8601_utc(-1), "1969-12-31T23:59:59Z");
    }

    #[test]
    fn update_channel_is_stable_or_beta() {
        assert_eq!(defaults()["updates.channel"], json!("stable"));
        for ok in ["stable", "beta"] {
            assert_eq!(validate("updates.channel", &json!(ok)).unwrap(), json!(ok));
        }
        for bad in [json!("nightly"), json!("Beta"), json!(true), Value::Null] {
            assert!(validate("updates.channel", &bad).is_err());
        }
    }

    #[test]
    fn editor_template_rules() {
        assert_eq!(
            parse_editor_template("code -g {path}:{line}").unwrap(),
            vec!["code", "-g", "{path}:{line}"]
        );
        assert_eq!(
            parse_editor_template("'my editor' --open \"{path}\"").unwrap()[0],
            "my editor"
        );
        for bad in [
            "code -g file.txt",
            "code '{path}",
            "",
            "   ",
            "{path}",
            "{line} {path}",
            "ed{path}itor x",
        ] {
            let err = parse_editor_template(bad).unwrap_err();
            assert_eq!(
                err.detail("field").and_then(Value::as_str),
                Some("value"),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn validate_theme_pull_mode_and_flags() {
        assert!(validate("theme", &json!("dark")).is_ok());
        for named in ["octobre-rose", "retro", "ocean", "foret"] {
            assert!(validate("theme", &json!(named)).is_ok(), "{named}");
        }
        assert!(validate("theme", &json!("blue")).is_err());
        assert!(validate("theme", &json!(1)).is_err());
        assert!(validate("pull.mode", &json!("rebase")).is_ok());
        assert!(validate("pull.mode", &json!("merge")).is_err());
        assert!(validate("graph.dimUnreachable", &json!(false)).is_ok());
        assert!(validate("graph.dimUnreachable", &json!("yes")).is_err());
    }

    #[test]
    fn validate_fetch_auto_and_diff_context() {
        for minutes in FETCH_AUTO_MINUTES {
            assert_eq!(
                validate("fetch.auto", &json!(minutes)).unwrap(),
                json!(minutes)
            );
        }
        for bad in [
            json!(1),
            json!(10),
            json!(-5),
            json!(5.5),
            json!("5"),
            json!(true),
            Value::Null,
        ] {
            assert!(validate("fetch.auto", &bad).is_err(), "{bad}");
        }
        for lines in DIFF_CONTEXT_CHOICES {
            assert_eq!(
                validate("diff.contextLines", &json!(lines)).unwrap(),
                json!(lines)
            );
        }
        for bad in [
            json!(0),
            json!(2),
            json!(30),
            json!(-1),
            json!(3.5),
            json!("3"),
            Value::Null,
        ] {
            assert!(validate("diff.contextLines", &bad).is_err(), "{bad}");
        }
        assert!(DIFF_CONTEXT_CHOICES.contains(&DIFF_CONTEXT_DEFAULT));
    }

    #[test]
    fn validate_palette_recent() {
        assert_eq!(
            validate("palette.recent", &json!(["git.fetch", "theme.toggle"])).unwrap(),
            json!(["git.fetch", "theme.toggle"])
        );
        assert_eq!(
            validate(
                "palette.recent",
                &json!(["git.fetch", "theme.toggle", "git.fetch"])
            )
            .unwrap(),
            json!(["git.fetch", "theme.toggle"]),
            "a repeated id collapses onto its first occurrence"
        );
        assert_eq!(validate("palette.recent", &json!([])).unwrap(), json!([]));
        let too_many: Vec<String> = (0..=PALETTE_RECENT_MAX)
            .map(|i| format!("cmd.{i}"))
            .collect();
        for bad in [
            json!("git.fetch"),
            json!([""]),
            json!([1]),
            json!([null]),
            json!({ "git.fetch": true }),
            json!(["x".repeat(PALETTE_COMMAND_ID_MAX + 1)]),
            json!(too_many),
            Value::Null,
        ] {
            assert!(validate("palette.recent", &bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn validate_editor_layout_and_unknown_keys() {
        assert_eq!(
            validate("editor.command", &json!("  ")).unwrap(),
            Value::Null
        );
        assert!(validate("layout", &default_layout()).is_ok());
        assert!(
            validate(
                "layout",
                &json!({ "left": 240, "right": 360, "leftCollapsed": false })
            )
            .is_err()
        );
        assert!(validate(
            "layout",
            &json!({ "left": "x", "right": 360, "leftCollapsed": false, "rightCollapsed": false })
        )
        .is_err());
        assert!(validate(
            "layout",
            &json!({ "left": -1, "right": 360, "leftCollapsed": false, "rightCollapsed": false })
        )
        .is_err());
        let err = validate("recent", &json!([])).unwrap_err();
        assert_eq!(err.detail("field").and_then(Value::as_str), Some("key"));
    }

    #[test]
    fn layout_widths_are_bounded() {
        let layout = |left: f64, right: f64| {
            json!({
                "left": left,
                "right": right,
                "leftCollapsed": false,
                "rightCollapsed": true,
            })
        };
        // bornes incluses (160..600, 240..900)
        for (l, r) in [
            (160.0, 240.0),
            (600.0, 900.0),
            (240.0, 360.0),
            (180.5, 280.0),
        ] {
            assert!(validate("layout", &layout(l, r)).is_ok(), "{l} / {r}");
        }
        for (l, r) in [
            (159.0, 360.0),
            (601.0, 360.0),
            (240.0, 239.0),
            (240.0, 901.0),
            (0.0, 360.0),
            (240.0, 10_000.0),
            (f64::MAX, 360.0),
        ] {
            let err = validate("layout", &layout(l, r)).unwrap_err();
            assert_eq!(
                err.detail("field").and_then(Value::as_str),
                Some("value"),
                "{l} / {r}"
            );
        }
    }
}
