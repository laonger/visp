use std::path::{Path, PathBuf};

fn main() {
    // tauri.conf.json declares `binaries/visp-daemon` as a resource, and
    // tauri_build::build() checks at compile time that the file exists.
    // The daemon binary is NOT checked into git; it lives in the cargo target
    // dir. We must copy it into binaries/ before tauri_build runs so that
    // plain `cargo build` / `cargo clippy` work without the dev.sh wrapper.
    ensure_daemon_binary();
    // The bundled app needs a run_home inside the crate so Tauri can package
    // it without `..` relative paths (which it flattens to `_up_`). The
    // source of truth stays in visp-web/run_home; this is a build-time mirror.
    ensure_run_home_resources();

    tauri_build::build()
}

/// Copy the `run_home` config directory from `visp-web/` into
/// `crates/visp-desktop/run_home` so it can be bundled as a Tauri resource.
///
/// `visp-web/run_home` is the single source of truth (dev mode uses it
/// directly). This mirror exists only so the release bundle can reference
/// `run_home` without `../` path components, which Tauri flattens to `_up_`.
fn ensure_run_home_resources() {
    let manifest_dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let src = manifest_dir
        .join("..")
        .join("..")
        .join("visp-web")
        .join("run_home");
    let dest = manifest_dir.join("run_home");

    println!("cargo:rerun-if-changed={}", src.display());

    if !src.exists() {
        // Source missing: create a minimal placeholder so tauri_build doesn't
        // hard-fail. The daemon will fall back to its default config dir.
        println!(
            "cargo:warning=run_home source directory not found at {}, created placeholder",
            src.display()
        );
        if std::fs::create_dir_all(&dest).is_ok() {
            let gitkeep = dest.join(".gitkeep");
            if !gitkeep.exists() {
                std::fs::write(&gitkeep, b"").ok();
            }
        }
        return;
    }

    // Re-copy from scratch so deleted/renamed files don't linger in the bundle.
    let _ = std::fs::remove_dir_all(&dest);
    if let Err(e) = copy_run_home_dir(&src, &dest) {
        println!("cargo:warning=failed to copy run_home resources: {e}");
    }
}

/// Recursively copy the contents of `src_dir` into `dest_dir`.
///
/// Excludes `.DS_Store` files, `.env` files (which may contain secrets),
/// and `__pycache__` directories.
fn copy_run_home_dir(src_dir: &Path, dest_dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dest_dir)?;
    for entry in std::fs::read_dir(src_dir)? {
        let entry = entry?;
        let name = entry.file_name();
        let name_str = name.to_string_lossy();

        // Skip excluded entries.
        if name_str == ".DS_Store" || name_str == ".env" {
            continue;
        }
        let file_type = entry.file_type()?;
        if file_type.is_dir() && name_str == "__pycache__" {
            continue;
        }

        let src_path = entry.path();
        let dest_path = dest_dir.join(&name);
        if file_type.is_dir() {
            copy_run_home_dir(&src_path, &dest_path)?;
        } else {
            std::fs::copy(&src_path, &dest_path)?;
        }
    }
    Ok(())
}

/// Locate the compiled `visp-daemon` binary and copy it to
/// `crates/visp-desktop/binaries/visp-daemon` if missing or stale.
fn ensure_daemon_binary() {
    let manifest_dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let dest = manifest_dir.join("binaries").join("visp-daemon");

    // OUT_DIR = <target>/<profile>/build/<crate-hash>/out
    // We need <target>/<profile>/visp-daemon, which is ancestors().nth(3).
    let src = std::env::var("OUT_DIR")
        .ok()
        .map(PathBuf::from)
        .and_then(|d| d.ancestors().nth(3).map(Path::to_path_buf))
        .map(|profile_dir| profile_dir.join("visp-daemon"));

    let Some(src) = src else {
        // Can't determine target dir; leave whatever is there.
        return;
    };

    if !src.exists() {
        // Binary not built yet. Create a placeholder so tauri_build doesn't
        // hard-fail; the real binary will be copied after `cargo build -p
        // visp-daemon` triggers a rebuild of this script.
        if !dest.exists() && std::fs::create_dir_all(dest.parent().unwrap()).is_ok() {
            std::fs::write(&dest, b"#!/bin/sh\necho 'visp-daemon not built yet'\n").ok();
            println!(
                "cargo:warning=visp-daemon binary not found at {}, created placeholder",
                src.display()
            );
        }
        println!("cargo:rerun-if-changed={}", src.display());
        return;
    }

    // Copy if missing, stale (source newer), or dest is a placeholder.
    let needs_copy = match std::fs::metadata(&dest) {
        Ok(dest_meta) => {
            // Placeholder is ~43 bytes; real binary is ~74 MB. If dest is
            // tiny, it's a placeholder from a previous build and must be
            // replaced even if mtime says it's newer.
            if dest_meta.len() < 1024 {
                true
            } else {
                let src_mtime = std::fs::metadata(&src).and_then(|m| m.modified()).ok();
                let dest_mtime = dest_meta.modified().ok();
                match (src_mtime, dest_mtime) {
                    (Some(s), Some(d)) => s > d,
                    _ => true,
                }
            }
        }
        Err(_) => true,
    };

    if !needs_copy {
        println!("cargo:rerun-if-changed={}", src.display());
        return;
    }

    // Ensure the binaries/ directory exists before copying.
    let _ = std::fs::create_dir_all(dest.parent().unwrap());
    if let Err(e) = std::fs::copy(&src, &dest) {
        println!("cargo:warning=failed to copy daemon binary: {e}");
    }

    println!("cargo:rerun-if-changed={}", src.display());
}
