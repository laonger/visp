use std::path::{Path, PathBuf};

fn main() {
    // tauri.conf.json declares `binaries/visp-daemon` as a resource, and
    // tauri_build::build() checks at compile time that the file exists.
    // The daemon binary is NOT checked into git; it lives in the cargo target
    // dir. We must copy it into binaries/ before tauri_build runs so that
    // plain `cargo build` / `cargo clippy` work without the dev.sh wrapper.
    ensure_daemon_binary();

    tauri_build::build()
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
        if !dest.exists()
            && std::fs::create_dir_all(dest.parent().unwrap()).is_ok()
        {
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
