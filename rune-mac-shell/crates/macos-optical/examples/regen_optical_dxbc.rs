//! Regenerates precompiled DX12 bytecode (`.dxbc` stages under `shaders/dxbc/`) and their
//! source WGSL BLAKE3 hashes (`src/dxbc_hash.rs`) using `rune-gpu`'s WGSL->HLSL translator and
//! System32 FXC (`d3dcompiler_47.dll`).
//!
//! Run on Windows via:
//! `cargo gc run -p macos-optical --example regen_optical_dxbc`

#[cfg(target_os = "windows")]
fn main() {
    use rune::wgpu::dx12::shader::{Dx12WgslCompilerHooks, register_wgsl_compiler};

    assert!(
        register_wgsl_compiler(Dx12WgslCompilerHooks {
            compile: capture_and_compile_dx12,
        }),
        "regen_optical_dxbc must register its DX12 WGSL hook before runtime compilation"
    );

    let gpu = rune::render::Gpu::headless();
    let root = env!("CARGO_MANIFEST_DIR");
    let dxbc_dir = format!("{root}/shaders/dxbc");
    std::fs::create_dir_all(&dxbc_dir).unwrap();

    let find_stage = |slice: &[(String, Vec<u8>)], name: &str| -> Vec<u8> {
        slice
            .iter()
            .rev()
            .find(|(ep, _)| ep == name)
            .map(|(_, bytes)| bytes.clone())
            .unwrap_or_else(|| panic!("missing compiled DXBC for entry `{name}`"))
    };

    let blur_start = CAPTURED.lock().unwrap().len();
    macos_optical::compile_wgsl_stage_now(&gpu.device, macos_optical::OpticalShaderStage::BackdropBlur);
    let (blur_vs, blur_down, blur_up) = {
        let logged = CAPTURED.lock().unwrap();
        let slice = &logged[blur_start..];
        (
            find_stage(slice, "vs"),
            find_stage(slice, "fs_down"),
            find_stage(slice, "fs_up"),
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
        let start = CAPTURED.lock().unwrap().len();
        macos_optical::compile_wgsl_stage_now(&gpu.device, stage_kind);
        let (vs, fs) = {
            let logged = CAPTURED.lock().unwrap();
            let slice = &logged[start..];
            (find_stage(slice, "vs"), find_stage(slice, "fs"))
        };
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
static CAPTURED: std::sync::Mutex<Vec<(String, Vec<u8>)>> = std::sync::Mutex::new(Vec::new());

#[cfg(target_os = "windows")]
fn capture_and_compile_dx12(
    source: &str,
    entry_point: &str,
    stage: rune::wgpu::dx12::shader::ShaderStageKind,
    bindings: &rune::wgpu::dx12::shader::RootSignatureBindings,
    constants: &[(&str, f64)],
) -> Result<Vec<u8>, String> {
    use rune::wgpu::dx12::shader::{ShaderStageKind, compile_hlsl_fxc};
    use rune::wgpu::wgsl::{HlslOptions, compile_to_hlsl};

    let mut opts = HlslOptions {
        entry_point: Some(entry_point.to_owned()),
        immediates_register: bindings.immediates.map(|(sp, reg, _)| (sp, reg)),
        ..Default::default()
    };
    for &(k, v) in constants {
        opts.overrides.insert(k.to_owned(), v);
    }
    for &(gb, sr) in &bindings.resource_map {
        opts.resource_map.insert(gb, sr);
    }
    for &(g, sr) in &bindings.sampler_index_buffers {
        opts.sampler_index_buffers.insert(g, sr);
    }
    let hlsl = compile_to_hlsl(source, &opts).map_err(|e| e.to_string())?;
    let profile = match stage {
        ShaderStageKind::Vertex => "vs_5_1",
        ShaderStageKind::Fragment => "ps_5_1",
        ShaderStageKind::Compute => "cs_5_1",
    };
    let bytes = compile_hlsl_fxc(&hlsl.source, entry_point, profile).map_err(|e| e.to_string())?;
    CAPTURED
        .lock()
        .unwrap()
        .push((entry_point.to_owned(), bytes.clone()));
    Ok(bytes)
}
