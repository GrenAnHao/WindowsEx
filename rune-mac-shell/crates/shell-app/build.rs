use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=shell-app.manifest");
    println!("cargo:rerun-if-changed=windowsex-icon.ico");

    let manifest_dir =
        PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let out_dir = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR"));
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let target_env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();

    if target_os == "windows" && target_env == "msvc" {
        let manifest = manifest_dir.join("shell-app.manifest");
        let icon_res = out_dir.join("windowsex-icon.res");
        embed_app_icon_resource(&manifest_dir.join("windowsex-icon.ico"), &icon_res);
        println!("cargo:rustc-link-arg-bins={}", icon_res.display());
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

fn embed_app_icon_resource(ico_path: &Path, res_path: &Path) {
    let ico_bytes = fs::read(ico_path).unwrap_or_else(|e| {
        panic!("failed to read app icon {}: {e}", ico_path.display())
    });
    let res_bytes = build_ico_res(&ico_bytes);
    write_if_changed(res_path, &res_bytes);
}

fn build_ico_res(ico: &[u8]) -> Vec<u8> {
    assert!(ico.len() >= 6, "invalid ICO header length");
    let reserved = u16::from_le_bytes([ico[0], ico[1]]);
    let ico_type = u16::from_le_bytes([ico[2], ico[3]]);
    let count = u16::from_le_bytes([ico[4], ico[5]]);
    assert!(
        reserved == 0 && ico_type == 1 && count >= 1,
        "invalid ICO directory: reserved={reserved}, type={ico_type}, count={count}"
    );
    let dir_end = 6usize + (count as usize) * 16;
    assert!(ico.len() >= dir_end, "truncated ICO directory entries");

    let mut res = Vec::with_capacity(ico.len() + 512);
    // Win32 .res mandatory 32-byte null header record.
    append_res_record(&mut res, 0xFFFF, 0, 0xFFFF, 0, 0, 0, &[]);

    let mut group = Vec::with_capacity(6 + (count as usize) * 14);
    group.extend_from_slice(&0u16.to_le_bytes());
    group.extend_from_slice(&1u16.to_le_bytes());
    group.extend_from_slice(&count.to_le_bytes());

    for idx in 0..count {
        let base = 6 + (idx as usize) * 16;
        let width = ico[base];
        let height = ico[base + 1];
        let color_count = ico[base + 2];
        let entry_reserved = ico[base + 3];
        let planes = u16::from_le_bytes([ico[base + 4], ico[base + 5]]);
        let bit_count = u16::from_le_bytes([ico[base + 6], ico[base + 7]]);
        let bytes_in_res =
            u32::from_le_bytes([ico[base + 8], ico[base + 9], ico[base + 10], ico[base + 11]]);
        let offset =
            u32::from_le_bytes([ico[base + 12], ico[base + 13], ico[base + 14], ico[base + 15]]);

        let start = offset as usize;
        let end = start
            .checked_add(bytes_in_res as usize)
            .expect("ICO entry offset overflow");
        assert!(end <= ico.len(), "ICO entry {idx} out of bounds");

        let icon_id = idx + 1;
        // RT_ICON = 3, memory_flags = MOVEABLE | PURE (0x1030), language = en-US (0x0409).
        append_res_record(
            &mut res,
            3,
            icon_id,
            0x0409,
            0x1030,
            0,
            0,
            &ico[start..end],
        );

        group.push(width);
        group.push(height);
        group.push(color_count);
        group.push(entry_reserved);
        group.extend_from_slice(&planes.to_le_bytes());
        group.extend_from_slice(&bit_count.to_le_bytes());
        group.extend_from_slice(&bytes_in_res.to_le_bytes());
        group.extend_from_slice(&icon_id.to_le_bytes());
    }

    // RT_GROUP_ICON = 14, resource ID = 1.
    append_res_record(&mut res, 14, 1, 0x0409, 0x1030, 0, 0, &group);
    res
}

#[allow(clippy::too_many_arguments)]
fn append_res_record(
    out: &mut Vec<u8>,
    type_id: u16,
    name_id: u16,
    lang_id: u16,
    memory_flags: u16,
    version: u32,
    characteristics: u32,
    data: &[u8],
) {
    append_res_record_header(
        out,
        data.len() as u32,
        type_id,
        name_id,
        lang_id,
        memory_flags,
        version,
        characteristics,
    );
    out.extend_from_slice(data);
    while !out.len().is_multiple_of(4) {
        out.push(0);
    }
}

#[allow(clippy::too_many_arguments)]
fn append_res_record_header(
    out: &mut Vec<u8>,
    data_size: u32,
    type_id: u16,
    name_id: u16,
    lang_id: u16,
    memory_flags: u16,
    version: u32,
    characteristics: u32,
) {
    let type_tag: u16 = 0xFFFF;
    out.extend_from_slice(&data_size.to_le_bytes());
    out.extend_from_slice(&32u32.to_le_bytes());
    out.extend_from_slice(&type_tag.to_le_bytes());
    out.extend_from_slice(&type_id.to_le_bytes());
    out.extend_from_slice(&type_tag.to_le_bytes());
    out.extend_from_slice(&name_id.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&memory_flags.to_le_bytes());
    out.extend_from_slice(&lang_id.to_le_bytes());
    out.extend_from_slice(&version.to_le_bytes());
    out.extend_from_slice(&characteristics.to_le_bytes());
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
