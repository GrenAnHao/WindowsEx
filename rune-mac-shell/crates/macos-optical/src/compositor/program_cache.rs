use std::collections::HashMap;
use std::mem::size_of;
use std::sync::{Condvar, Mutex};

use rune::wgpu;

use super::descriptors::{dyn_uniform_entry, make_pipeline, sampler_entry, tex_entry};
use crate::dxbc::{self, Shaders};
use crate::spec::{
    AnalyticDotUniform, ConicWheelUniform, LiquidGlassUniform, ProgressiveBlurUniform,
    SlotFrameUniform, SquircleIconUniform, analytic_dot_wgsl, conic_wheel_wgsl, liquid_glass_wgsl,
    progressive_blur_wgsl, squircle_icon_wgsl,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ProgramKind {
    LiquidGlass,
    ProgressiveBlur,
    ConicWheel,
    SquircleIcon,
    AnalyticDot,
}

impl ProgramKind {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::LiquidGlass => "liquid glass",
            Self::ProgressiveBlur => "progressive blur",
            Self::ConicWheel => "conic wheel",
            Self::SquircleIcon => "squircle icon",
            Self::AnalyticDot => "analytic dot",
        }
    }

    pub(super) fn wgsl(self) -> String {
        match self {
            Self::LiquidGlass => liquid_glass_wgsl(),
            Self::ProgressiveBlur => progressive_blur_wgsl(),
            Self::ConicWheel => conic_wheel_wgsl(),
            Self::SquircleIcon => squircle_icon_wgsl(),
            Self::AnalyticDot => analytic_dot_wgsl(),
        }
    }

    #[cfg(target_os = "windows")]
    fn load_dxbc(self, device: &wgpu::Device) -> Option<Shaders> {
        let wgsl = self.wgsl();
        match self {
            Self::LiquidGlass => dxbc::liquid_glass(device, &wgsl),
            Self::ProgressiveBlur => dxbc::progressive_blur(device, &wgsl),
            Self::ConicWheel => dxbc::conic_wheel(device, &wgsl),
            Self::SquircleIcon => dxbc::squircle_icon(device, &wgsl),
            Self::AnalyticDot => dxbc::analytic_dot(device, &wgsl),
        }
    }

    pub(super) fn create_bind_layout(self, device: &wgpu::Device) -> wgpu::BindGroupLayout {
        match self {
            Self::LiquidGlass => device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("liquid glass"),
                entries: &[
                    tex_entry(0),
                    tex_entry(1),
                    sampler_entry(2),
                    dyn_uniform_entry(
                        3,
                        wgpu::ShaderStages::VERTEX_FRAGMENT,
                        size_of::<LiquidGlassUniform>(),
                    ),
                    dyn_uniform_entry(
                        4,
                        wgpu::ShaderStages::VERTEX_FRAGMENT,
                        size_of::<SlotFrameUniform>(),
                    ),
                ],
            }),
            Self::ProgressiveBlur => {
                device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                    label: Some("progressive blur"),
                    entries: &[
                        tex_entry(0),
                        tex_entry(1),
                        sampler_entry(2),
                        dyn_uniform_entry(
                            3,
                            wgpu::ShaderStages::FRAGMENT,
                            size_of::<ProgressiveBlurUniform>(),
                        ),
                        dyn_uniform_entry(
                            4,
                            wgpu::ShaderStages::FRAGMENT,
                            size_of::<crate::pyramid::Level>(),
                        ),
                        dyn_uniform_entry(
                            5,
                            wgpu::ShaderStages::VERTEX_FRAGMENT,
                            size_of::<SlotFrameUniform>(),
                        ),
                    ],
                })
            }
            Self::ConicWheel => device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("conic wheel"),
                entries: &[
                    dyn_uniform_entry(
                        0,
                        wgpu::ShaderStages::VERTEX_FRAGMENT,
                        size_of::<SlotFrameUniform>(),
                    ),
                    dyn_uniform_entry(
                        1,
                        wgpu::ShaderStages::FRAGMENT,
                        size_of::<ConicWheelUniform>(),
                    ),
                ],
            }),
            Self::SquircleIcon => device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("squircle icon"),
                entries: &[
                    tex_entry(0),
                    sampler_entry(1),
                    dyn_uniform_entry(
                        2,
                        wgpu::ShaderStages::VERTEX_FRAGMENT,
                        size_of::<SlotFrameUniform>(),
                    ),
                    dyn_uniform_entry(
                        3,
                        wgpu::ShaderStages::FRAGMENT,
                        size_of::<SquircleIconUniform>(),
                    ),
                ],
            }),
            Self::AnalyticDot => device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("analytic dot"),
                entries: &[
                    dyn_uniform_entry(
                        0,
                        wgpu::ShaderStages::VERTEX_FRAGMENT,
                        size_of::<SlotFrameUniform>(),
                    ),
                    dyn_uniform_entry(
                        1,
                        wgpu::ShaderStages::FRAGMENT,
                        size_of::<AnalyticDotUniform>(),
                    ),
                ],
            }),
        }
    }
}

#[derive(Default)]
struct ProgramState {
    #[cfg(target_os = "windows")]
    precompiled_shaders: Option<Shaders>,
    #[cfg(target_os = "windows")]
    precompiled_checked: bool,
    #[cfg(target_os = "windows")]
    precompiled_refused: bool,
    wgsl_shaders: Option<Shaders>,
    bind_layout: Option<wgpu::BindGroupLayout>,
    pipe_layout: Option<wgpu::PipelineLayout>,
    shader_building: bool,
    pipe_layout_building: bool,
    pipelines: HashMap<wgpu::TextureFormat, wgpu::RenderPipeline>,
    in_flight: Vec<wgpu::TextureFormat>,
}

pub(crate) struct SharedProgramCache {
    kind: ProgramKind,
    state: Mutex<ProgramState>,
    ready: Condvar,
}

impl SharedProgramCache {
    pub(super) fn new(kind: ProgramKind) -> Self {
        Self {
            kind,
            state: Mutex::new(ProgramState::default()),
            ready: Condvar::new(),
        }
    }

    pub(crate) fn ensure_bind_layout(&self, device: &wgpu::Device) -> wgpu::BindGroupLayout {
        {
            let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(layout) = &st.bind_layout {
                return layout.clone();
            }
        }
        let created = self.kind.create_bind_layout(device);
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(existing) = &st.bind_layout {
            return existing.clone();
        }
        st.bind_layout = Some(created.clone());
        created
    }

    fn ensure_pipe_layout(
        &self,
        device: &wgpu::Device,
        bind_layout: &wgpu::BindGroupLayout,
    ) -> wgpu::PipelineLayout {
        struct Guard<'a> {
            cache: &'a SharedProgramCache,
            active: bool,
        }
        impl Drop for Guard<'_> {
            fn drop(&mut self) {
                if self.active {
                    let mut st = self.cache.state.lock().unwrap_or_else(|e| e.into_inner());
                    st.pipe_layout_building = false;
                    self.cache.ready.notify_all();
                }
            }
        }

        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if let Some(pl) = &st.pipe_layout {
                return pl.clone();
            }
            if st.pipe_layout_building {
                st = self.ready.wait(st).unwrap_or_else(|e| e.into_inner());
                continue;
            }
            st.pipe_layout_building = true;
            break;
        }
        drop(st);

        let mut guard = Guard {
            cache: self,
            active: true,
        };
        let created = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some(self.kind.label()),
            bind_group_layouts: &[Some(bind_layout)],
            immediate_size: 0,
        });

        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.pipe_layout = Some(created.clone());
        st.pipe_layout_building = false;
        guard.active = false;
        self.ready.notify_all();
        created
    }

    #[cfg(target_os = "windows")]
    fn ensure_precompiled_shaders(&self, device: &wgpu::Device) -> Option<Shaders> {
        struct Guard<'a> {
            cache: &'a SharedProgramCache,
            active: bool,
        }
        impl Drop for Guard<'_> {
            fn drop(&mut self) {
                if self.active {
                    let mut st = self.cache.state.lock().unwrap_or_else(|e| e.into_inner());
                    st.shader_building = false;
                    self.cache.ready.notify_all();
                }
            }
        }

        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if st.precompiled_refused {
                return None;
            }
            if let Some(shaders) = &st.precompiled_shaders {
                return Some(shaders.clone());
            }
            if st.precompiled_checked {
                return None;
            }
            if st.shader_building {
                st = self.ready.wait(st).unwrap_or_else(|e| e.into_inner());
                continue;
            }
            st.shader_building = true;
            break;
        }
        drop(st);

        let mut guard = Guard {
            cache: self,
            active: true,
        };
        let loaded = self.kind.load_dxbc(device);

        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.precompiled_checked = true;
        if !st.precompiled_refused {
            st.precompiled_shaders = loaded.clone();
        }
        st.shader_building = false;
        guard.active = false;
        self.ready.notify_all();
        if st.precompiled_refused { None } else { loaded }
    }

    fn ensure_wgsl_shaders(&self, device: &wgpu::Device) -> Shaders {
        struct Guard<'a> {
            cache: &'a SharedProgramCache,
            active: bool,
        }
        impl Drop for Guard<'_> {
            fn drop(&mut self) {
                if self.active {
                    let mut st = self.cache.state.lock().unwrap_or_else(|e| e.into_inner());
                    st.shader_building = false;
                    self.cache.ready.notify_all();
                }
            }
        }

        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if let Some(shaders) = &st.wgsl_shaders {
                return shaders.clone();
            }
            if st.shader_building {
                st = self.ready.wait(st).unwrap_or_else(|e| e.into_inner());
                continue;
            }
            st.shader_building = true;
            break;
        }
        drop(st);

        let mut guard = Guard {
            cache: self,
            active: true,
        };
        wgpu::wgsl::register_runtime_hooks();
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some(self.kind.label()),
            source: wgpu::ShaderSource::Wgsl(self.kind.wgsl().into()),
        });
        let shaders = Shaders::one(module);

        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.wgsl_shaders = Some(shaders.clone());
        st.shader_building = false;
        guard.active = false;
        self.ready.notify_all();
        shaders
    }

    pub(crate) fn pipeline(
        &self,
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
    ) -> (wgpu::BindGroupLayout, wgpu::RenderPipeline) {
        #[cfg(target_os = "windows")]
        if !dxbc::enabled() {
            wgpu::wgsl::register_runtime_hooks();
            let bind_layout = self.ensure_bind_layout(device);
            let pipe_layout = self.ensure_pipe_layout(device, &bind_layout);
            let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some(self.kind.label()),
                source: wgpu::ShaderSource::Wgsl(self.kind.wgsl().into()),
            });
            let pipeline = make_pipeline(
                device,
                self.kind.label(),
                &pipe_layout,
                &Shaders::one(module),
                format,
            );
            return (bind_layout, pipeline);
        }

        struct Guard<'a> {
            cache: &'a SharedProgramCache,
            format: wgpu::TextureFormat,
            active: bool,
        }
        impl Drop for Guard<'_> {
            fn drop(&mut self) {
                if self.active {
                    let mut st = self.cache.state.lock().unwrap_or_else(|e| e.into_inner());
                    st.in_flight.retain(|&f| f != self.format);
                    self.cache.ready.notify_all();
                }
            }
        }

        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if let Some(pipeline) = st.pipelines.get(&format).cloned() {
                let layout = st.bind_layout.clone();
                drop(st);
                let layout = layout.unwrap_or_else(|| self.ensure_bind_layout(device));
                return (layout, pipeline);
            }
            if st.in_flight.contains(&format) {
                st = self.ready.wait(st).unwrap_or_else(|e| e.into_inner());
                continue;
            }
            st.in_flight.push(format);
            break;
        }
        drop(st);

        let mut guard = Guard {
            cache: self,
            format,
            active: true,
        };
        let bind_layout = self.ensure_bind_layout(device);
        let pipe_layout = self.ensure_pipe_layout(device, &bind_layout);

        let mut built: Option<wgpu::RenderPipeline> = None;
        #[cfg(target_os = "windows")]
        if let Some(precompiled) = self.ensure_precompiled_shaders(device) {
            if let Some(pipeline) =
                dxbc::checked(device, self.kind.label(), "compiling WGSL", || {
                    make_pipeline(device, self.kind.label(), &pipe_layout, &precompiled, format)
                })
            {
                built = Some(pipeline);
            } else {
                dxbc::note_miss(device);
                let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
                st.precompiled_refused = true;
                st.precompiled_shaders = None;
            }
        }

        let pipeline = built.unwrap_or_else(|| {
            let shaders = self.ensure_wgsl_shaders(device);
            make_pipeline(device, self.kind.label(), &pipe_layout, &shaders, format)
        });

        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.pipelines.entry(format).or_insert_with(|| pipeline.clone());
        st.in_flight.retain(|&f| f != format);
        guard.active = false;
        self.ready.notify_all();
        (bind_layout, pipeline)
    }

    #[cfg(test)]
    pub(crate) fn is_compiled(&self) -> bool {
        let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        #[cfg(target_os = "windows")]
        if st.precompiled_shaders.is_some() {
            return true;
        }
        st.wgsl_shaders.is_some()
    }
}
