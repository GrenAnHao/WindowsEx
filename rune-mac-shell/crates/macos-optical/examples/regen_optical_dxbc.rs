//! Regenerates precompiled DX12 bytecode (`.dxbc` stages under `shaders/dxbc/`) and their
//! source WGSL BLAKE3 hashes (`src/dxbc_hash.rs`) using `wgpu_hal`'s Naga HLSL logs and Win32 FXC.
//!
//! Run on Windows via:
//! `cargo gc run -p macos-optical --example regen_optical_dxbc`

#[cfg(target_os = "windows")]
fn main() {
    log::set_logger(&Capture).expect("the only logger");
    log::set_max_level(log::LevelFilter::Debug);

    let gpu = rune::render::Gpu::headless();
    let root = env!("CARGO_MANIFEST_DIR");
    let dxbc_dir = format!("{root}/shaders/dxbc");
    std::fs::create_dir_all(&dxbc_dir).unwrap();

    let find_stage = |slice: &[String], name: &str| -> String {
        let prefix = format!("Naga generated shader for \"{name}\"");
        let text = slice
            .iter()
            .rev()
            .find(|t| t.starts_with(&prefix))
            .unwrap_or_else(|| panic!("missing Naga HLSL log for entry `{name}`"));
        text.split_once(":\n").unwrap().1.to_owned()
    };

    let blur_start = HLSL.lock().unwrap().len();
    macos_optical::compile_wgsl_stage_now(&gpu.device, macos_optical::OpticalShaderStage::BackdropBlur);
    let (blur_vs, blur_down, blur_up) = {
        let logged = HLSL.lock().unwrap();
        let slice = &logged[blur_start..];
        (
            fxc(&find_stage(slice, "vs"), "vs", "vs_5_1"),
            fxc(&find_stage(slice, "fs_down"), "fs_down", "ps_5_1"),
            fxc(&find_stage(slice, "fs_up"), "fs_up", "ps_5_1"),
        )
    };
    std::fs::write(format!("{dxbc_dir}/backdrop_blur.vs.dxbc"), &blur_vs).unwrap();
    std::fs::write(format!("{dxbc_dir}/backdrop_blur.fs_down.dxbc"), &blur_down).unwrap();
    std::fs::write(format!("{dxbc_dir}/backdrop_blur.fs_up.dxbc"), &blur_up).unwrap();

    let read = |path: &str| {
        std::fs::read_to_string(format!("{root}/shaders/{path}"))
            .unwrap()
            .replace("\r\n", "\n")
    };
    let clip = read("clip.wgsl");
    let blur_hash = blake3::hash(read("backdrop_blur.wgsl").as_bytes()).to_hex();

    let effects = [
        (
            macos_optical::OpticalShaderStage::LiquidGlass,
            "liquid_glass",
            "liquid_glass.wgsl",
            "LIQUID_GLASS_DXBC_WGSL_BLAKE3",
        ),
        (
            macos_optical::OpticalShaderStage::ProgressiveBlur,
            "progressive_blur",
            "progressive_blur.wgsl",
            "PROGRESSIVE_BLUR_DXBC_WGSL_BLAKE3",
        ),
        (
            macos_optical::OpticalShaderStage::ConicWheel,
            "conic_wheel",
            "conic_wheel.wgsl",
            "CONIC_WHEEL_DXBC_WGSL_BLAKE3",
        ),
        (
            macos_optical::OpticalShaderStage::SquircleIcon,
            "squircle_icon",
            "squircle_icon.wgsl",
            "SQUIRCLE_ICON_DXBC_WGSL_BLAKE3",
        ),
        (
            macos_optical::OpticalShaderStage::AnalyticDot,
            "analytic_dot",
            "analytic_dot.wgsl",
            "ANALYTIC_DOT_DXBC_WGSL_BLAKE3",
        ),
    ];

    let mut hash_file = String::from(
        "// Written by `cargo gc run -p macos-optical --example regen_optical_dxbc` on Windows.\n",
    );
    hash_file.push_str(&format!(
        "pub(crate) const BACKDROP_BLUR_DXBC_WGSL_BLAKE3: &str = \"{blur_hash}\";\n"
    ));

    for (stage_kind, name, wgsl_file, const_name) in effects {
        let start = HLSL.lock().unwrap().len();
        macos_optical::compile_wgsl_stage_now(&gpu.device, stage_kind);
        let (vs_hlsl, fs_hlsl) = {
            let logged = HLSL.lock().unwrap();
            let slice = &logged[start..];
            (find_stage(slice, "vs"), find_stage(slice, "fs"))
        };
        let vs = fxc(&vs_hlsl, "vs", "vs_5_1");
        let fs = fxc(&fs_hlsl, "fs", "ps_5_1");
        std::fs::write(format!("{dxbc_dir}/{name}.vs.dxbc"), &vs).unwrap();
        std::fs::write(format!("{dxbc_dir}/{name}.fs.dxbc"), &fs).unwrap();
        let hash = blake3::hash(format!("{clip}\n{}", read(wgsl_file)).as_bytes()).to_hex();
        hash_file.push_str(&format!("pub(crate) const {const_name}: &str = \"{hash}\";\n"));
        println!(
            "{name}.vs.dxbc {} bytes, {name}.fs.dxbc {} bytes, WGSL {hash}",
            vs.len(),
            fs.len()
        );
    }
    println!(
        "backdrop_blur.{{vs,fs_down,fs_up}}.dxbc {} bytes total, WGSL {blur_hash}",
        blur_vs.len() + blur_down.len() + blur_up.len()
    );
    std::fs::write(format!("{root}/src/dxbc_hash.rs"), hash_file).unwrap();
}

#[cfg(not(target_os = "windows"))]
fn main() {
    eprintln!("regen_optical_dxbc runs on Windows where FXC is available");
}

#[cfg(target_os = "windows")]
static HLSL: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

#[cfg(target_os = "windows")]
struct Capture;

#[cfg(target_os = "windows")]
impl log::Log for Capture {
    fn enabled(&self, metadata: &log::Metadata) -> bool {
        metadata.target().starts_with("wgpu_hal")
    }
    fn log(&self, record: &log::Record) {
        let text = record.args().to_string();
        if text.starts_with("Naga generated shader for") {
            HLSL.lock().unwrap().push(text);
        }
    }
    fn flush(&self) {}
}

#[cfg(target_os = "windows")]
fn fxc(source: &str, entry: &str, target: &str) -> Vec<u8> {
    use windows::Win32::Graphics::Direct3D::Fxc::{D3DCOMPILE_ENABLE_STRICTNESS, D3DCompile};
    use windows::Win32::Graphics::Direct3D::ID3DBlob;
    use windows::core::PCSTR;

    let entry_c = std::ffi::CString::new(entry).unwrap();
    let target_c = std::ffi::CString::new(target).unwrap();
    let mut code: Option<ID3DBlob> = None;
    let mut errors: Option<ID3DBlob> = None;

    // SAFETY: `source` bytes remain valid for the duration of `D3DCompile`, and returned COM blobs
    // are read via documented ID3DBlob methods before dropping.
    let res = unsafe {
        D3DCompile(
            source.as_ptr().cast(),
            source.len(),
            PCSTR::null(),
            None,
            None,
            PCSTR(entry_c.as_ptr().cast()),
            PCSTR(target_c.as_ptr().cast()),
            D3DCOMPILE_ENABLE_STRICTNESS,
            0,
            &mut code,
            Some(&mut errors),
        )
    };
    if let Err(err) = res {
        let msg = errors
            .as_ref()
            .map(|b| unsafe {
                let ptr = b.GetBufferPointer().cast::<u8>();
                let len = b.GetBufferSize();
                String::from_utf8_lossy(std::slice::from_raw_parts(ptr, len)).into_owned()
            })
            .unwrap_or_default();
        panic!("FXC failed for {entry} ({target}): {err}: {msg}");
    }
    let blob = code.expect("FXC succeeded without output blob");
    // SAFETY: valid ID3DBlob buffer pointer and size returned by D3DCompile.
    unsafe {
        let ptr = blob.GetBufferPointer().cast::<u8>();
        let len = blob.GetBufferSize();
        std::slice::from_raw_parts(ptr, len).to_vec()
    }
}
