use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=shell-app.manifest");

    let manifest_dir =
        PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let out_dir = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR"));
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let target_env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();

    if target_os == "windows" && target_env == "msvc" {
        let manifest = manifest_dir.join("shell-app.manifest");
        println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
        println!(
            "cargo:rustc-link-arg-bins=/MANIFESTINPUT:{}",
            manifest.display()
        );
        // Reserve 8 MiB on the main thread stack (MSVC default 1 MiB risks overflow in deep
        // DComp/Winit/Rune startup frames on Windows 11).
        println!("cargo:rustc-link-arg-bins=/STACK:8388608");
    }

    build_and_stage_tray_tap_dll(&manifest_dir, &out_dir, &target_os);
}

fn emit_rerun_tree_sorted(dir: &Path) {
    println!("cargo:rerun-if-changed={}", dir.display());
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    paths.sort();
    for path in paths {
        if path.is_dir() {
            emit_rerun_tree_sorted(&path);
        } else {
            println!("cargo:rerun-if-changed={}", path.display());
        }
    }
}

fn write_if_changed(dest: &Path, bytes: &[u8]) {
    if let Ok(existing) = fs::read(dest)
        && existing == bytes
    {
        return;
    }
    fs::write(dest, bytes).unwrap_or_else(|e| {
        panic!("failed to stage embedded tray_tap.dll to {}: {e}", dest.display())
    });
}

fn validate_pe_dll_bytes(path: &Path, bytes: &[u8]) {
    assert!(
        bytes.len() >= 64 && bytes.starts_with(b"MZ"),
        "staged tray_tap.dll at {} is not a valid non-empty PE DLL (len={})",
        path.display(),
        bytes.len()
    );
}

fn build_and_stage_tray_tap_dll(manifest_dir: &Path, out_dir: &Path, target_os: &str) {
    let staged_dll = out_dir.join("tray_tap.dll");
    if target_os != "windows" {
        write_if_changed(&staged_dll, &[]);
        return;
    }

    println!("cargo:rerun-if-env-changed=RUNE_EMBED_TRAY_TAP_DLL_PATH");
    let workspace_root = manifest_dir
        .parent()
        .and_then(Path::parent)
        .expect("workspace root above crates/shell-app");
    let tap_crate_dir = manifest_dir.parent().expect("crates dir").join("tray-tap-dll");
    println!(
        "cargo:rerun-if-changed={}",
        tap_crate_dir.join("Cargo.toml").display()
    );
    println!(
        "cargo:rerun-if-changed={}",
        workspace_root.join("Cargo.lock").display()
    );
    emit_rerun_tree_sorted(&tap_crate_dir.join("src"));

    if let Some(override_path) = std::env::var_os("RUNE_EMBED_TRAY_TAP_DLL_PATH")
        .map(|v| v.to_string_lossy().trim().to_string())
        .filter(|v| !v.is_empty())
    {
        let src = PathBuf::from(&override_path);
        println!("cargo:rerun-if-changed={}", src.display());
        let bytes = fs::read(&src).unwrap_or_else(|e| {
            panic!(
                "failed to read RUNE_EMBED_TRAY_TAP_DLL_PATH={}: {e}",
                src.display()
            )
        });
        validate_pe_dll_bytes(&src, &bytes);
        write_if_changed(&staged_dll, &bytes);
        return;
    }

    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let profile = std::env::var("PROFILE").unwrap_or_else(|_| "debug".to_string());
    let target = std::env::var("TARGET").unwrap_or_default();
    let host = std::env::var("HOST").unwrap_or_default();
    let nested_target_dir = out_dir.join("tt");

    let mut cmd = Command::new(cargo);
    cmd.arg("build")
        .arg("--manifest-path")
        .arg(workspace_root.join("Cargo.toml"))
        .arg("-p")
        .arg("tray-tap-dll")
        .arg("--lib")
        .arg("--target-dir")
        .arg(&nested_target_dir);

    let profile_dir = match profile.as_str() {
        "release" => {
            cmd.arg("--release");
            "release"
        }
        "debug" | "dev" => "debug",
        custom => {
            cmd.arg("--profile").arg(custom);
            custom
        }
    };

    let use_target_triple = !target.is_empty() && target != host;
    if use_target_triple {
        cmd.arg("--target").arg(&target);
    }

    for var in [
        "CARGO_TARGET_DIR",
        "CARGO_BUILD_TARGET_DIR",
        "RUSTC_WORKSPACE_WRAPPER",
        "CLIPPY_ARGS",
        "CARGO_MAKEFLAGS",
        "CARGO_ENCODED_RUSTFLAGS",
        "RUSTFLAGS",
    ] {
        cmd.env_remove(var);
    }
    if std::env::var_os("RUSTC_WRAPPER")
        .is_some_and(|w| w.to_string_lossy().to_ascii_lowercase().contains("clippy"))
    {
        cmd.env_remove("RUSTC_WRAPPER");
    }

    let output = cmd.output().expect("failed to spawn cargo build for tray-tap-dll");
    assert!(
        output.status.success(),
        "nested `cargo build -p tray-tap-dll --lib` failed ({:?}):\n--- stdout ---\n{}\n--- stderr ---\n{}",
        output.status.code(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );

    let built_dll = if use_target_triple {
        nested_target_dir
            .join(&target)
            .join(profile_dir)
            .join("tray_tap.dll")
    } else {
        nested_target_dir.join(profile_dir).join("tray_tap.dll")
    };
    let bytes = fs::read(&built_dll).unwrap_or_else(|e| {
        panic!(
            "missing compiled embedded tray_tap.dll at {}: {e}",
            built_dll.display()
        )
    });
    validate_pe_dll_bytes(&built_dll, &bytes);
    write_if_changed(&staged_dll, &bytes);
}
