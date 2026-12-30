//! Persistent `wgpu` GPU Texture & AMD `FidelityFX` CAS (Contrast Adaptive Sharpening)
//! WGSL Fragment Shader Pipeline for 60–120 FPS embedded Android rendering inside `libcosmic`.
//!
//! Unlike per-frame `image::Handle::from_rgba` uploads (which hash full framebuffers and churn
//! image atlases), [`CasViewportPipeline`] allocates one persistent VRAM `wgpu::Texture` per
//! guest resolution, uploads changed frames directly via `queue.write_texture`, and executes
//! real GPU-accelerated AMD `FidelityFX` CAS sharpening with zero `unsafe` code.

use std::fmt;
use std::sync::Arc;

use cosmic::iced::widget::shader::{self, Pipeline, Primitive, Viewport};
use cosmic::iced::{Rectangle, mouse, wgpu};

use crate::display_bridge::fit_aspect_ratio;

/// WGSL shader implementing full-bleed aspect-fitted blit + 5-tap AMD `FidelityFX` CAS sharpening.
pub const CAS_VIEWPORT_WGSL: &str = r"
struct Uniforms {
    rect_min_x: f32,
    rect_min_y: f32,
    rect_w: f32,
    rect_h: f32,
    inv_tex_w: f32,
    inv_tex_h: f32,
    sharpness: f32,
    _pad: f32,
};

@group(0) @binding(0)
var frame_tex: texture_2d<f32>;

@group(0) @binding(1)
var frame_sampler: sampler;

@group(0) @binding(2)
var<uniform> u: Uniforms;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) idx: u32) -> VsOut {
    var positions = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -3.0),
        vec2<f32>( 3.0,  1.0),
        vec2<f32>(-1.0,  1.0),
    );
    let p = positions[idx];
    var out: VsOut;
    out.pos = vec4<f32>(p, 0.0, 1.0);
    // Map NDC (-1..1, y-up) to normalized top-left UV (0..1, y-down)
    out.uv = vec2<f32>((p.x + 1.0) * 0.5, (1.0 - p.y) * 0.5);
    return out;
}

fn sample_clamped(uv: vec2<f32>) -> vec3<f32> {
    let clamped = clamp(uv, vec2<f32>(0.0, 0.0), vec2<f32>(1.0, 1.0));
    return textureSampleLevel(frame_tex, frame_sampler, clamped, 0.0).rgb;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let local_x = (in.uv.x - u.rect_min_x) / max(u.rect_w, 0.0001);
    let local_y = (in.uv.y - u.rect_min_y) / max(u.rect_h, 0.0001);

    if (local_x < 0.0 || local_x > 1.0 || local_y < 0.0 || local_y > 1.0) {
        return vec4<f32>(0.04, 0.05, 0.07, 1.0);
    }

    let tuv = vec2<f32>(local_x, local_y);
    let center = sample_clamped(tuv);

    if (u.sharpness <= 0.001) {
        return vec4<f32>(center, 1.0);
    }

    // Authentic 5-tap AMD FidelityFX Contrast Adaptive Sharpening (CAS) kernel
    let dx = vec2<f32>(u.inv_tex_w, 0.0);
    let dy = vec2<f32>(0.0, u.inv_tex_h);

    let b = sample_clamped(tuv - dy);
    let d = sample_clamped(tuv - dx);
    let f = sample_clamped(tuv + dx);
    let h = sample_clamped(tuv + dy);

    let mn = min(min(b, d), min(f, min(h, center)));
    let mx = max(max(b, d), max(f, max(h, center)));

    let inv_mx = vec3<f32>(1.0) / max(mx, vec3<f32>(0.0001));
    let amp = sqrt(clamp(min(mn, vec3<f32>(2.0) - mx) * inv_mx, vec3<f32>(0.0), vec3<f32>(1.0)));

    let peak = -1.0 / mix(8.0, 5.0, clamp(u.sharpness, 0.0, 1.0));
    let w = amp * peak;
    let rcp_weight = vec3<f32>(1.0) / (vec3<f32>(1.0) + 4.0 * w);

    let sharpened = clamp(((b + d + f + h) * w + center) * rcp_weight, vec3<f32>(0.0), vec3<f32>(1.0));
    return vec4<f32>(sharpened, 1.0);
}
";

/// Immutable GPU-ready RGBA frame handle identified by monotonic `seq`.
#[derive(Clone)]
pub struct GpuFrameData {
    pub seq: u64,
    pub width: u32,
    pub height: u32,
    pub pixels: Arc<Vec<u8>>,
}

impl fmt::Debug for GpuFrameData {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GpuFrameData")
            .field("seq", &self.seq)
            .field("width", &self.width)
            .field("height", &self.height)
            .field("bytes", &self.pixels.len())
            .finish()
    }
}

/// `iced::widget::Shader` program presenting the live Android frame through [`CasViewportPipeline`].
#[derive(Debug, Clone)]
pub struct CasViewportProgram {
    pub frame: GpuFrameData,
    pub sharpness: f32,
}

impl<Message> shader::Program<Message> for CasViewportProgram {
    type State = ();
    type Primitive = CasViewportPrimitive;

    fn draw(
        &self,
        _state: &Self::State,
        _cursor: mouse::Cursor,
        _bounds: Rectangle,
    ) -> Self::Primitive {
        CasViewportPrimitive {
            frame: self.frame.clone(),
            sharpness: self.sharpness.clamp(0.0, 1.0),
        }
    }
}

/// Per-frame draw description handed to `iced_wgpu`.
#[derive(Debug, Clone)]
pub struct CasViewportPrimitive {
    frame: GpuFrameData,
    sharpness: f32,
}

struct PersistentFrameTexture {
    texture: wgpu::Texture,
    bind_group: wgpu::BindGroup,
    width: u32,
    height: u32,
    last_uploaded_seq: u64,
}

/// Persistent GPU pipeline stored inside `iced_wgpu::primitive::Storage` across frames.
pub struct CasViewportPipeline {
    pipeline: wgpu::RenderPipeline,
    bind_group_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    uniform_buffer: wgpu::Buffer,
    texture_format: wgpu::TextureFormat,
    slot: Option<PersistentFrameTexture>,
}

impl Pipeline for CasViewportPipeline {
    fn new(device: &wgpu::Device, _queue: &wgpu::Queue, format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("cosmodroid.cas_viewport.wgsl"),
            source: wgpu::ShaderSource::Wgsl(CAS_VIEWPORT_WGSL.into()),
        });

        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("cosmodroid.cas_viewport.bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        multisampled: false,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("cosmodroid.cas_viewport.layout"),
            bind_group_layouts: &[&bind_group_layout],
            immediate_size: 0,
        });

        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("cosmodroid.cas_viewport.pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::REPLACE),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("cosmodroid.cas_viewport.sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });

        let uniform_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("cosmodroid.cas_viewport.uniforms"),
            size: 32,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let texture_format = if format.is_srgb() {
            wgpu::TextureFormat::Rgba8UnormSrgb
        } else {
            wgpu::TextureFormat::Rgba8Unorm
        };

        Self {
            pipeline,
            bind_group_layout,
            sampler,
            uniform_buffer,
            texture_format,
            slot: None,
        }
    }
}

impl CasViewportPipeline {
    fn ensure_texture_slot(&mut self, device: &wgpu::Device, width: u32, height: u32) {
        let needs_alloc = self
            .slot
            .as_ref()
            .is_none_or(|s| s.width != width || s.height != height);
        if !needs_alloc {
            return;
        }

        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("cosmodroid.cas_viewport.frame_tex"),
            size: wgpu::Extent3d {
                width: width.max(1),
                height: height.max(1),
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: self.texture_format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("cosmodroid.cas_viewport.bg"),
            layout: &self.bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: self.uniform_buffer.as_entire_binding(),
                },
            ],
        });

        self.slot = Some(PersistentFrameTexture {
            texture,
            bind_group,
            width,
            height,
            last_uploaded_seq: 0,
        });
    }
}

impl Primitive for CasViewportPrimitive {
    type Pipeline = CasViewportPipeline;

    fn prepare(
        &self,
        pipeline: &mut Self::Pipeline,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        bounds: &Rectangle,
        _viewport: &Viewport,
    ) {
        let w = self.frame.width;
        let h = self.frame.height;
        let expected_bytes = (w as usize).saturating_mul(h as usize).saturating_mul(4);
        if w == 0 || h == 0 || self.frame.pixels.len() < expected_bytes {
            return;
        }

        pipeline.ensure_texture_slot(device, w, h);

        if let Some(slot) = pipeline.slot.as_mut()
            && slot.last_uploaded_seq != self.frame.seq
        {
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &slot.texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                &self.frame.pixels[..expected_bytes],
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(w * 4),
                    rows_per_image: Some(h),
                },
                wgpu::Extent3d {
                    width: w,
                    height: h,
                    depth_or_array_layers: 1,
                },
            );
            slot.last_uploaded_seq = self.frame.seq;
        }

        let uniform_bytes = pack_cas_uniforms(w, h, bounds.width, bounds.height, self.sharpness);
        queue.write_buffer(&pipeline.uniform_buffer, 0, &uniform_bytes);
    }

    fn draw(&self, pipeline: &Self::Pipeline, render_pass: &mut wgpu::RenderPass<'_>) -> bool {
        let Some(slot) = pipeline.slot.as_ref() else {
            return false;
        };
        render_pass.set_pipeline(&pipeline.pipeline);
        render_pass.set_bind_group(0, &slot.bind_group, &[]);
        render_pass.draw(0..3, 0..1);
        true
    }
}

/// Packs normalized aspect-fit UV rectangle, inverse texture dimensions, and CAS sharpness
/// into a 32-byte GPU uniform block with zero `unsafe` code.
#[must_use]
pub fn pack_cas_uniforms(
    guest_w: u32,
    guest_h: u32,
    bounds_w: f32,
    bounds_h: f32,
    sharpness: f32,
) -> [u8; 32] {
    let bw = bounds_w.max(1.0);
    let bh = bounds_h.max(1.0);
    let (fit_w, fit_h) = fit_aspect_ratio(guest_w, guest_h, bw, bh);
    let rect_w = (fit_w / bw).clamp(0.001, 1.0);
    let rect_h = (fit_h / bh).clamp(0.001, 1.0);
    let rect_min_x = (1.0 - rect_w) * 0.5;
    let rect_min_y = (1.0 - rect_h) * 0.5;

    #[allow(clippy::cast_precision_loss)]
    let inv_tex_w = 1.0 / (guest_w.max(1) as f32);
    #[allow(clippy::cast_precision_loss)]
    let inv_tex_h = 1.0 / (guest_h.max(1) as f32);

    let values: [f32; 8] = [
        rect_min_x,
        rect_min_y,
        rect_w,
        rect_h,
        inv_tex_w,
        inv_tex_h,
        sharpness.clamp(0.0, 1.0),
        0.0,
    ];
    let mut bytes = [0u8; 32];
    for (i, val) in values.iter().enumerate() {
        bytes[i * 4..(i + 1) * 4].copy_from_slice(&val.to_ne_bytes());
    }
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packs_centered_aspect_fit_uniforms_and_clamps_sharpness() {
        // 16:9 guest inside a square 1000x1000 viewport -> full width, centered vertically
        let bytes = pack_cas_uniforms(1920, 1080, 1000.0, 1000.0, 1.5);
        let read_f32 = |idx: usize| -> f32 {
            f32::from_ne_bytes(bytes[idx * 4..(idx + 1) * 4].try_into().unwrap())
        };
        assert!((read_f32(0) - 0.0).abs() < 0.002); // rect_min_x
        assert!((read_f32(2) - 1.0).abs() < 0.002); // rect_w
        assert!((read_f32(3) - 0.5625).abs() < 0.005); // rect_h (9/16)
        assert!((read_f32(1) - 0.21875).abs() < 0.005); // rect_min_y
        assert!((read_f32(6) - 1.0).abs() < 0.0001); // sharpness clamped to 1.0
        assert!(CAS_VIEWPORT_WGSL.contains("fn vs_main"));
        assert!(CAS_VIEWPORT_WGSL.contains("fn fs_main"));
    }
}
