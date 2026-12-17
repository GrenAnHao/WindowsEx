#![forbid(unsafe_code)]

use std::fs;
use std::path::{Path, PathBuf};

fn main() {
    let manifest_dir =
        PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let ico_path = manifest_dir
        .parent()
        .expect("crates dir")
        .join("shell-app")
        .join("windowsex-icon.ico");
    println!("cargo:rerun-if-changed={}", ico_path.display());

    let out_dir = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR"));
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let target_env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();

    if target_os == "windows" && target_env == "msvc" {
        let ico_bytes = fs::read(&ico_path).unwrap_or_else(|e| {
            panic!("failed to read shared app icon {}: {e}", ico_path.display())
        });
        let res_bytes = build_ico_res(&ico_bytes);
        let res_path = out_dir.join("windowsex-icon.res");
        write_if_changed(&res_path, &res_bytes);
        println!("cargo:rustc-link-arg-bins={}", res_path.display());
    }
}

fn write_if_changed(dest: &Path, bytes: &[u8]) {
    if let Ok(existing) = fs::read(dest)
        && existing == bytes
    {
        return;
    }
    fs::write(dest, bytes)
        .unwrap_or_else(|e| panic!("failed to write {}: {e}", dest.display()));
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
    append_res_record(&mut res, 0xFFFF, 0, 0, 0, &[]);

    let mut group = Vec::with_capacity(6 + (count as usize) * 14);
    group.extend_from_slice(&0u16.to_le_bytes());
    group.extend_from_slice(&1u16.to_le_bytes());
    group.extend_from_slice(&count.to_le_bytes());

    for idx in 0..count {
        let base = 6 + (idx as usize) * 16;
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
        append_res_record(&mut res, 3, icon_id, 0x0409, 0x1030, &ico[start..end]);

        group.extend_from_slice(&ico[base..base + 12]);
        group.extend_from_slice(&icon_id.to_le_bytes());
    }

    append_res_record(&mut res, 14, 1, 0x0409, 0x1030, &group);
    res
}

fn append_res_record(
    out: &mut Vec<u8>,
    type_id: u16,
    name_id: u16,
    lang_id: u16,
    memory_flags: u16,
    data: &[u8],
) {
    let type_tag: u16 = 0xFFFF;
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out.extend_from_slice(&32u32.to_le_bytes());
    out.extend_from_slice(&type_tag.to_le_bytes());
    out.extend_from_slice(&type_id.to_le_bytes());
    out.extend_from_slice(&type_tag.to_le_bytes());
    out.extend_from_slice(&name_id.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&memory_flags.to_le_bytes());
    out.extend_from_slice(&lang_id.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(data);
    while !out.len().is_multiple_of(4) {
        out.push(0);
    }
}
