//! Desktop-only updater. Downloads and restart authority stay outside the WebView.
use std::io::{Read, Seek, SeekFrom, Write};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use base64::Engine;
use gitmini_core::settings::ProxySetting;
use serde::Serialize;
use serde_json::Value;
use tauri::{AppHandle, Manager, Runtime};
use tauri_plugin_updater::{Update, UpdaterExt};
use tempfile::NamedTempFile;

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateStatus {
    pub enabled: bool,
    pub reason: Option<String>,
    pub phase: String,
    pub version: Option<String>,
    pub notes: Option<String>,
    pub error: Option<UpdateError>,
    pub downloaded: u64,
    pub total: Option<u64>,
}

#[derive(Clone, Debug, Serialize)]
pub struct UpdateError {
    pub code: String,
    pub message: String,
}

impl UpdateError {
    pub fn new(code: &str, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }

    pub fn plugin(error: tauri_plugin_updater::Error, fallback: &str) -> Self {
        use tauri_plugin_updater::Error;
        let code = match &error {
            Error::Minisign(_)
            | Error::Base64(_)
            | Error::SignatureUtf8(_)
            | Error::SignedVersionMismatch { .. }
            | Error::MissingSignedVersion => "SIGNATURE",
            Error::Reqwest(e) if !e.is_decode() => "NETWORK",
            Error::Network(_) | Error::ReleaseNotFound => "NETWORK",
            Error::Serialization(_)
            | Error::Semver(_)
            | Error::TargetNotFound(_)
            | Error::TargetsNotFound(_) => "INVALID_MANIFEST",
            _ => fallback,
        };
        Self::new(code, error.to_string())
    }
}

#[derive(Default)]
pub struct PreparedUpdate {
    pub update: Option<Update>,
    pub package: Option<NamedTempFile>,
    pub rejected_version: Option<String>,
    /// Channel the update above was found on; empty until the first check.
    pub channel: String,
}

impl PreparedUpdate {
    /// Drops everything prepared on another channel, so the next check starts clean.
    /// Returns whether something was dropped.
    pub fn sync_channel(&mut self, channel: &str) -> bool {
        if self.channel == channel {
            return false;
        }
        let dropped =
            self.update.is_some() || self.package.is_some() || self.rejected_version.is_some();
        *self = Self {
            channel: channel.to_owned(),
            ..Self::default()
        };
        dropped
    }
}

/// Same rule for every updater endpoint: `https://` followed by a non-empty host.
pub fn is_https_endpoint(url: &str) -> bool {
    url.starts_with("https://") && url.len() > "https://".len()
}

/// Endpoint of the beta channel: only for `"beta"`, and only when the build-time URL is a valid https URL.
/// `None` keeps the configured (stable) endpoint.
pub fn beta_endpoint(channel: &str, configured: Option<&str>) -> Option<tauri::Url> {
    let url = configured?.trim();
    if channel != "beta" || !is_https_endpoint(url) {
        return None;
    }
    let url: tauri::Url = url.parse().ok()?;
    (url.scheme() == "https" && url.host_str().is_some_and(|h| !h.is_empty())).then_some(url)
}

/// Current `updates.channel` (`"stable"` or `"beta"`), `"stable"` when unknown.
pub fn channel<R: Runtime>(app: &AppHandle<R>) -> String {
    let beta = app
        .try_state::<std::sync::Arc<gitmini_core::AppState>>()
        .is_some_and(|state| {
            // The settings are replaced by whole steps: a panic elsewhere cannot leave them half-written.
            let settings = state
                .settings
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            settings.get("updates.channel") == Some(&Value::from("beta"))
        });
    if beta { "beta" } else { "stable" }.into()
}

pub struct UpdateState {
    status: Mutex<UpdateStatus>,
    pub operation: tokio::sync::Mutex<PreparedUpdate>,
    pub pubkey: String,
}

pub fn decode_key(key: &str) -> Result<minisign_verify::PublicKey, UpdateError> {
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(key.trim())
        .map_err(|e| UpdateError::new("SIGNATURE", e.to_string()))?;
    let text =
        String::from_utf8(decoded).map_err(|e| UpdateError::new("SIGNATURE", e.to_string()))?;
    minisign_verify::PublicKey::decode(&text)
        .map_err(|e| UpdateError::new("SIGNATURE", e.to_string()))
}

pub fn verify_package(bytes: &[u8], signature: &str, key: &str) -> Result<(), UpdateError> {
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(signature.trim())
        .map_err(|e| UpdateError::new("SIGNATURE", e.to_string()))?;
    let signature =
        String::from_utf8(decoded).map_err(|e| UpdateError::new("SIGNATURE", e.to_string()))?;
    let signature = minisign_verify::Signature::decode(&signature)
        .map_err(|e| UpdateError::new("SIGNATURE", e.to_string()))?;
    decode_key(key)?
        .verify(bytes, &signature, true)
        .map_err(|e| UpdateError::new("SIGNATURE", e.to_string()))
}

impl UpdateState {
    pub fn new(config: Option<&Value>, development: bool, e2e: bool, appimage: bool) -> Self {
        // No `pubkey` key: the empty key, which the checks below report as an unconfigured or invalid updater.
        let pubkey = config
            .and_then(|c| c["pubkey"].as_str())
            .map_or_else(String::new, |key| key.trim().to_owned());
        let endpoints = config.and_then(|c| c["endpoints"].as_array());
        let empty_endpoints = endpoints.is_none_or(Vec::is_empty);
        let reason = if e2e {
            Some("test")
        } else if development {
            Some("development")
        } else if cfg!(target_os = "linux") && !appimage {
            Some("package-manager")
        } else if pubkey.is_empty() && empty_endpoints {
            Some("unconfigured")
        } else if pubkey.is_empty()
            || empty_endpoints
            || decode_key(&pubkey).is_err()
            || endpoints.is_some_and(|urls| {
                urls.iter()
                    .any(|url| url.as_str().is_none_or(|url| !is_https_endpoint(url)))
            })
            || config.is_some_and(|c| {
                [
                    "dangerousInsecureTransportProtocol",
                    "dangerousAcceptInvalidCerts",
                    "dangerousAcceptInvalidHostnames",
                    "allowDowngrades",
                ]
                .iter()
                .any(|flag| c[flag].as_bool() == Some(true))
            })
        {
            Some("invalid-configuration")
        } else {
            None
        };
        Self {
            status: Mutex::new(UpdateStatus {
                enabled: reason.is_none(),
                reason: reason.map(str::to_owned),
                phase: if reason.is_some() { "disabled" } else { "idle" }.into(),
                version: None,
                notes: None,
                error: None,
                downloaded: 0,
                total: None,
            }),
            operation: tokio::sync::Mutex::new(PreparedUpdate::default()),
            pubkey,
        }
    }

    /// The status is a plain record of independent fields that the UI re-reads on every command: if an edit
    /// panicked, the next command must still be able to read and correct it, so a poisoned lock is taken back.
    fn lock_status(&self) -> MutexGuard<'_, UpdateStatus> {
        self.status.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn snapshot(&self) -> UpdateStatus {
        self.lock_status().clone()
    }

    pub fn change(&self, edit: impl FnOnce(&mut UpdateStatus)) -> UpdateStatus {
        let mut status = self.lock_status();
        edit(&mut status);
        status.clone()
    }

    pub fn require_enabled(&self) -> Result<(), UpdateError> {
        let status = self.snapshot();
        if status.enabled {
            return Ok(());
        }
        // A disabled updater always carries its reason (`new`): the empty message is only a fallback.
        Err(UpdateError::new(
            "UNAVAILABLE",
            status.reason.unwrap_or_default(),
        ))
    }

    pub fn fail(&self, error: UpdateError) -> UpdateError {
        tracing::warn!(target: "gitmini::updater", code = %error.code, message = %error.message, "update failed");
        self.change(|s| {
            s.phase = "error".into();
            s.error = Some(error.clone());
        });
        error
    }
}

/// Called after a successful macOS/Linux installation, immediately before restart.
pub fn cleanup<R: Runtime>(app: &AppHandle<R>) {
    if let (Some(state), Some(open)) = (
        app.try_state::<std::sync::Arc<gitmini_core::AppState>>(),
        app.try_state::<crate::ipc::OpenRepos>(),
    ) {
        let ids = open.take_all();
        tauri::async_runtime::block_on(async {
            for repo_id in ids {
                let _ = gitmini_core::repo::repo_close(
                    &state,
                    gitmini_core::repo::RepoCloseArgs { repo_id },
                )
                .await;
            }
        });
    }
    crate::logging::flush();
}

pub fn builder<R: Runtime>(
    app: &AppHandle<R>,
) -> tauri_plugin_updater::Result<tauri_plugin_updater::UpdaterBuilder> {
    let builder = app.updater_builder().timeout(Duration::from_secs(30));
    // Beta reads its own manifest. Downgrades stay forbidden: going back to Stable waits for the next stable release.
    let builder = match beta_endpoint(&channel(app), option_env!("GITMINI_UPDATER_BETA_ENDPOINT")) {
        Some(url) => builder.endpoints(vec![url])?,
        None => builder,
    };
    // same proxy as git and the GitHub API (`network.proxy.*`)
    let proxy = app
        .try_state::<std::sync::Arc<gitmini_core::AppState>>()
        .map_or(ProxySetting::System, |state| state.shared.proxy());
    let builder = match proxy {
        ProxySetting::System => builder,
        ProxySetting::None => builder.no_proxy(),
        ProxySetting::Manual(url) => match url.parse() {
            Ok(url) => builder.proxy(url),
            Err(_) => builder,
        },
    };
    #[cfg(windows)]
    let builder = builder
        // This hook also runs before a failed ShellExecuteW. Keep repositories and Tauri
        // resources intact so the UI can recover; Windows releases handles on process exit.
        .on_before_exit(crate::logging::flush)
        .restart_after_install(true);
    Ok(builder)
}

pub fn cache_package(bytes: &[u8]) -> Result<NamedTempFile, UpdateError> {
    let mut file = NamedTempFile::new().map_err(|e| UpdateError::new("DOWNLOAD", e.to_string()))?;
    file.write_all(bytes)
        .map_err(|e| UpdateError::new("DOWNLOAD", e.to_string()))?;
    file.flush()
        .map_err(|e| UpdateError::new("DOWNLOAD", e.to_string()))?;
    Ok(file)
}

pub fn read_package(file: &mut std::fs::File) -> Result<Vec<u8>, UpdateError> {
    file.seek(SeekFrom::Start(0))
        .map_err(|e| UpdateError::new("INSTALL", e.to_string()))?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)
        .map_err(|e| UpdateError::new("INSTALL", e.to_string()))?;
    Ok(bytes)
}

#[cfg(test)]
mod tests;
