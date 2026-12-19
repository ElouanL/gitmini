//! Validate optional GitHub OAuth configuration and declare the Tauri IPC permissions.

use std::error::Error;

/// `Err`: why the build must fail (reported to Cargo by `main`).
fn check_github_client_id() -> Result<(), &'static str> {
    println!("cargo:rerun-if-env-changed=GITMINI_GITHUB_CLIENT_ID");
    println!("cargo:rerun-if-env-changed=VITE_GITMINI_GITHUB_LOGIN");
    println!("cargo:rerun-if-env-changed=GITMINI_REQUIRE_CLIENT_ID");
    if std::env::var("VITE_GITMINI_GITHUB_LOGIN").as_deref() != Ok("1") {
        return Ok(());
    }
    let provided = std::env::var("GITMINI_GITHUB_CLIENT_ID").is_ok_and(|id| !id.trim().is_empty());
    if provided {
        return Ok(());
    }
    if std::env::var("GITMINI_REQUIRE_CLIENT_ID").as_deref() == Ok("1") {
        return Err("GitHub login is enabled but GITMINI_GITHUB_CLIENT_ID is missing");
    }
    if std::env::var("PROFILE").as_deref() == Ok("release") {
        println!(
            "cargo:warning=GitHub login has no OAuth client ID; configure it before distributing an enabled build"
        );
    }
    Ok(())
}

fn main() -> Result<(), Box<dyn Error>> {
    if let Err(message) = check_github_client_id() {
        // Fails the build once the script is over, with this message.
        println!("cargo::error={message}");
        return Ok(());
    }

    // Embed the same Common Controls v6 dependency in the app and its test executables.
    // Tauri's resource compiler only embeds its manifest in binary targets; mixing that
    // resource with /MANIFEST:EMBED produces a duplicate manifest in the app executable.
    let windows_msvc = std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows")
        && std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc");
    if windows_msvc {
        println!("cargo:rerun-if-changed=windows-app-manifest.xml");
        println!("cargo:rustc-link-arg=/MANIFEST:EMBED");
        let manifest_dir =
            std::env::var("CARGO_MANIFEST_DIR").map_err(|e| format!("CARGO_MANIFEST_DIR: {e}"))?;
        println!(
            "cargo:rustc-link-arg=/MANIFESTINPUT:{}",
            std::path::Path::new(&manifest_dir)
                .join("windows-app-manifest.xml")
                .display()
        );
    }

    println!("cargo:rerun-if-changed=commands.txt");
    // `AppManifest::commands` requires `&'static str`: the build script is a short process, we let it leak.
    let list: &'static str = Box::leak(
        std::fs::read_to_string("commands.txt")
            .map_err(|e| format!("commands.txt: {e}"))?
            .into_boxed_str(),
    );
    let commands: &'static [&'static str] = Box::leak(
        list.lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .collect::<Vec<_>>()
            .into_boxed_slice(),
    );
    let mut attrs = tauri_build::Attributes::new()
        .app_manifest(tauri_build::AppManifest::new().commands(commands));
    if windows_msvc {
        attrs =
            attrs.windows_attributes(tauri_build::WindowsAttributes::new_without_app_manifest());
    }
    tauri_build::try_build(attrs)?;
    Ok(())
}
