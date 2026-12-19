//! Gitmini Tauri glue: bootstrap, `AppState` `gitmini-core`, events, IPC commands.
//! The whole logic is in `gitmini-core`; this crate has neither git logic nor clean disk access.
use std::sync::Arc;

use gitmini_core::repo::RepoCloseArgs;
use gitmini_core::state::GitInfo;
use gitmini_core::{AppConfig, AppState};
use tauri::webview::PageLoadEvent;
use tauri::{Manager, RunEvent, Runtime, WebviewWindowBuilder, Window, WindowEvent};

pub mod ipc;
pub mod logging;
pub mod perf;
pub mod sink;
pub mod updater;

/// Repository argument: `gitmini [<repository-path> | --repo=<repository-path>]`.
/// The options (`-psn_…` macOS, unknown flags) are not paths.
pub fn initial_path(args: impl IntoIterator<Item = String>) -> Option<String> {
    args.into_iter().find_map(|arg| {
        if let Some(path) = arg.strip_prefix("--repo=") {
            return (!path.is_empty()).then(|| path.to_owned());
        }
        (!arg.is_empty() && !arg.starts_with('-')).then_some(arg)
    })
}

/// Context Tauri generated from `tauri.conf.json` and `capabilities/` (one expansion of `generate_context!`:
/// it embarks `Info.plist` on macOS, a second call in the same crate would fail to edit links).
pub(crate) fn context<R: tauri::Runtime>() -> tauri::Context<R> {
    tauri::generate_context!()
}

/// Tao (0.35) places the traffic lights where `traffic_light_position` says only when its own view is drawn, and the web
/// view that covers it never makes it draw. A resize does: a change of the size and back in one go is not seen, and Tao
/// places the buttons. AppKit puts them back where they were by default whenever the title changes, so this is also done
/// after each one (`ipc::set_window_title`).
#[cfg(target_os = "macos")]
pub(crate) fn place_traffic_lights<R: tauri::Runtime>(window: &tauri::WebviewWindow<R>) {
    if window.is_maximized().unwrap_or(false) || window.is_fullscreen().unwrap_or(false) {
        return;
    }
    if let Ok(size) = window.inner_size() {
        let _ = window.set_size(tauri::PhysicalSize::new(size.width + 2, size.height));
        let _ = window.set_size(size);
    }
}

/// [`place_traffic_lights`] after each delay (in ms), from another thread: the window may not be laid out, or AppKit not
/// be done with the title, at the first one.
#[cfg(target_os = "macos")]
pub(crate) fn place_traffic_lights_later<R: tauri::Runtime>(
    window: tauri::WebviewWindow<R>,
    delays: &'static [u64],
) {
    std::thread::spawn(move || {
        for ms in delays {
            std::thread::sleep(std::time::Duration::from_millis(*ms));
            place_traffic_lights(&window);
        }
    });
}

pub fn run() {
    perf::stamp("main");
    logging::install_panic_hook();

    let initial_path = initial_path(std::env::args().skip(1));
    let perf = perf::PerfTrace::from_env();
    // `git --version` (a subprocess, ) rotates during initialization of Tauri and loop
    // The environment has already been cleaned by `main`.
    let git = std::thread::Builder::new()
        .name("git-detect".into())
        .spawn(GitInfo::detect)
        .ok();

    let app = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(ipc::OpenRepos::default())
        .invoke_handler(ipc::handler())
        .on_page_load(|_webview, payload| match payload.event() {
            PageLoadEvent::Started => perf::stamp("page-load-started"),
            PageLoadEvent::Finished => perf::stamp("page-load-finished"),
        })
        .setup(move |app| {
            perf::stamp("setup-start");
            let e2e = cfg!(feature = "e2e");
            #[cfg(target_os = "linux")]
            let appimage = app.env().appimage.is_some();
            #[cfg(not(target_os = "linux"))]
            let appimage = false;
            app.manage(updater::UpdateState::new(
                app.config().plugins.0.get("updater"),
                cfg!(debug_assertions),
                e2e,
                appimage,
            ));
            logging::init(&app.path().app_log_dir()?, e2e);
            perf::stamp("logging-ready");

            // The runtime tokio Tauri serves all commands; you also enter them during `setup`.
            let runtime = tauri::async_runtime::handle();
            let _in_runtime = runtime.inner().enter();
            let config_dir = app.path().app_config_dir()?;
            if !e2e {
                let legacy_dir = config_dir
                    .parent()
                    .ok_or("configuration folder without parent")?
                    .join("dev.gkl.desktop");
                gitmini_core::settings::migrate_legacy_settings(&config_dir, &legacy_dir)
                    .map_err(|e| format!("Cannot resume old settings: {e}"))?;
            }
            let cfg = AppConfig {
                config_dir,
                app_version: app.package_info().version.to_string(),
                e2e,
                initial_path,
            };
            let git = git
                .and_then(|detection| detection.join().ok())
                .unwrap_or_else(GitInfo::detect);
            perf::stamp("git-detected");
            let state = AppState::with_git(
                cfg,
                Arc::new(sink::TauriSink::new(app.handle().clone())),
                git,
            );
            app.manage(state);
            perf::stamp("state-ready");
            drop(_in_runtime);

            // `create: false` in tauri.conf.json: the window is built here for injection
            // `window.__gitminiPerfSink` before any script of the page when `GITMINI_PERF_TRACE` is set.
            let window_config = app
                .config()
                .app
                .windows
                .first()
                .cloned()
                .ok_or("no windows in tauri.conf.json")?;
            if let Some(perf) = &perf {
                perf.listen(app);
            }
            let handle = app.handle().clone();
            let create_window = move || -> tauri::Result<()> {
                let mut window = WebviewWindowBuilder::from_config(&handle, &window_config)?;
                // macOS: no title bar of its own, the traffic lights sit in the row of the repository tabs
                // (`src/lib/window-chrome.ts`, `RepoTabs.svelte`: left padding and drag region). Windows and Linux
                // keep the system title bar.
                #[cfg(target_os = "macos")]
                {
                    window = window
                        .title_bar_style(tauri::TitleBarStyle::Overlay)
                        .hidden_title(true)
                        .traffic_light_position(tauri::LogicalPosition::new(16.0, 21.0));
                }
                if perf.is_some() {
                    window = window.initialization_script(perf::INIT_SCRIPT);
                }
                let _window = window.build()?;
                #[cfg(target_os = "macos")]
                place_traffic_lights_later(_window.clone(), &[300, 300, 600]);
                #[cfg(all(target_os = "windows", feature = "e2e"))]
                if std::env::var("GITMINI_TEST_MODE").as_deref() == Ok("1") {
                    // Tao initially fits the window to the hosted 1024 px desktop.
                    // Restore the configured logical size so desktop scenarios
                    // exercise the same layout as Linux (1280 px, no overlay).
                    _window.set_size(tauri::LogicalSize::new(
                        window_config.width,
                        window_config.height,
                    ))?;
                }
                perf::stamp("window-built");
                Ok(())
            };
            // WebView2 creation needs the main event loop to process its completion
            // callback. Queue construction from another thread so setup can return.
            #[cfg(target_os = "windows")]
            {
                let handle = app.handle().clone();
                std::thread::Builder::new()
                    .name("main-window".into())
                    .spawn(move || {
                        if let Err(error) = create_window() {
                            tracing::error!(%error, "Cannot create the main window");
                            handle.exit(1);
                        }
                    })?;
            }
            #[cfg(not(target_os = "windows"))]
            create_window()?;
            Ok(())
        })
        .on_window_event(on_window_event)
        .build(context())
        .expect("error when starting gitmini");
    perf::stamp("app-built");

    app.run(|_app, event| {
        if let RunEvent::Exit = event {
            logging::flush();
        }
    });
}

/// Close window releases open repositories: `repo_close` for each.
pub(crate) fn on_window_event<R: Runtime>(window: &Window<R>, event: &WindowEvent) {
    if !matches!(event, WindowEvent::Destroyed) {
        return;
    }
    let app = window.app_handle();
    let (Some(state), Some(open)) = (
        app.try_state::<Arc<AppState>>(),
        app.try_state::<ipc::OpenRepos>(),
    ) else {
        return;
    };
    let ids = open.take_all();
    if ids.is_empty() {
        return;
    }
    tauri::async_runtime::block_on(async {
        for repo_id in ids {
            if let Err(e) = gitmini_core::repo::repo_close(&state, RepoCloseArgs { repo_id }).await
            {
                tracing::warn!(repo_id, error = %e, "repo_close when closing the window");
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::initial_path;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn initial_path_is_the_first_non_option_argument() {
        assert_eq!(initial_path(args(&["/tmp/repo"])), Some("/tmp/repo".into()));
        assert_eq!(
            initial_path(args(&["-psn_0_12345", "/tmp/repo", "autre"])),
            Some("/tmp/repo".into())
        );
        assert_eq!(initial_path(args(&[])), None);
        assert_eq!(initial_path(args(&["--verbose"])), None);
        assert_eq!(
            initial_path(args(&[r"--repo=C:\work repo", "--verbose"])),
            Some(r"C:\work repo".into())
        );
        assert_eq!(
            initial_path(args(&["--repo=", "/tmp/repo"])),
            Some("/tmp/repo".into())
        );
    }
}
