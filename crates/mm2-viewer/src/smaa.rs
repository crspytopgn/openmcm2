//! SMAA 1x anti-aliasing (smaa.wgsl, MIT, Jimenez et al. 2013), one of
//! the anti-aliasing choices: the finished picture's edges found from
//! its brightness, how far each runs worked out, and each pixel blended
//! with its neighbour across the edge by as much as the edge covers it.
//! Crisp, with none of temporal anti-aliasing's softness or trails, and
//! much cheaper than MSAA on a laptop's graphics. Its two look-up
//! pictures (the areas and the search lengths) are SMAA's own, unchanged.

use bytemuck::{Pod, Zeroable};

/// SMAA's area texture, 160 x 560, two bytes a texel (SMAA's AreaTex.h).
const AREA: &[u8] = include_bytes!("smaa_area.bin");
/// SMAA's search texture, 64 x 16, a byte a texel (SMAA's SearchTex.h).
const SEARCH: &[u8] = include_bytes!("smaa_search.bin");

const EDGES_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rg8Unorm;
const WEIGHTS_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Globals {
    metrics: [f32; 4],
}

pub struct Smaa {
    edges: wgpu::RenderPipeline,
    weights: wgpu::RenderPipeline,
    blend: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    globals: wgpu::Buffer,
    sampler: wgpu::Sampler,
    area: wgpu::TextureView,
    search: wgpu::TextureView,
    format: wgpu::TextureFormat,
    targets: Option<Targets>,
}

struct Targets {
    size: (u32, u32),
    /// The finished picture, drawn here in place of the screen.
    pub input: wgpu::TextureView,
    edges: wgpu::TextureView,
    weights: wgpu::TextureView,
    /// One group for all three passes (each reads what the one before
    /// drew; what it draws into it doesn't read).
    edges_group: wgpu::BindGroup,
    weights_group: wgpu::BindGroup,
    blend_group: wgpu::BindGroup,
    _held: crate::gpu_free::Held,
}

fn lookup(device: &wgpu::Device, queue: &wgpu::Queue, label: &str, size: (u32, u32), format: wgpu::TextureFormat, bytes: &[u8], texel: u32) -> wgpu::TextureView {
    let extent = wgpu::Extent3d {
        width: size.0,
        height: size.1,
        depth_or_array_layers: 1,
    };
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: extent,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        bytes,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(size.0 * texel),
            rows_per_image: Some(size.1),
        },
        extent,
    );
    texture.create_view(&Default::default())
}

impl Smaa {
    /// For a picture of `format` (the screen's, an sRGB one).
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, format: wgpu::TextureFormat) -> Smaa {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("smaa"),
            source: wgpu::ShaderSource::Wgsl(include_str!("smaa.wgsl").into()),
        });
        let texture = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("smaa"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                texture(1),
                texture(2),
                texture(3),
                texture(4),
                texture(5),
                wgpu::BindGroupLayoutEntry {
                    binding: 6,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("smaa"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = |entry: &str, format: wgpu::TextureFormat| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(entry),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_full"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: Default::default(),
                depth_stencil: None,
                multisample: Default::default(),
                multiview_mask: None,
                cache: None,
            })
        };
        Smaa {
            edges: pipeline("fs_edges", EDGES_FORMAT),
            weights: pipeline("fs_weights", WEIGHTS_FORMAT),
            blend: pipeline("fs_blend", format),
            layout,
            globals: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("smaa"),
                size: std::mem::size_of::<Globals>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            sampler: device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("smaa"),
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                address_mode_u: wgpu::AddressMode::ClampToEdge,
                address_mode_v: wgpu::AddressMode::ClampToEdge,
                ..Default::default()
            }),
            area: lookup(device, queue, "smaa area", (160, 560), wgpu::TextureFormat::Rg8Unorm, AREA, 2),
            search: lookup(device, queue, "smaa search", (64, 16), wgpu::TextureFormat::R8Unorm, SEARCH, 1),
            format,
            targets: None,
        }
    }

    /// Makes (or keeps) its pictures for a screen of `size`, and writes
    /// its numbers for it.
    pub fn ready(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, size: (u32, u32)) {
        let size = (size.0.max(1), size.1.max(1));
        if self.targets.as_ref().is_none_or(|t| t.size != size) {
            let mut held = crate::gpu_free::Held::default();
            let mut make = |label: &str, format: wgpu::TextureFormat| {
                let texture = device.create_texture(&wgpu::TextureDescriptor {
                    label: Some(label),
                    size: wgpu::Extent3d {
                        width: size.0,
                        height: size.1,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                });
                held.texture(texture).create_view(&Default::default())
            };
            let input = make("smaa picture", self.format);
            let edges = make("smaa edges", EDGES_FORMAT);
            let weights = make("smaa weights", WEIGHTS_FORMAT);
            // A stand-in where a pass reads nothing (it can't read what it
            // draws into).
            let blank = make("smaa blank", WEIGHTS_FORMAT);
            let group = |edges: &wgpu::TextureView, blend: &wgpu::TextureView| {
                device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("smaa"),
                    layout: &self.layout,
                    entries: &[
                        wgpu::BindGroupEntry { binding: 0, resource: self.globals.as_entire_binding() },
                        wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&input) },
                        wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(edges) },
                        wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(&self.area) },
                        wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::TextureView(&self.search) },
                        wgpu::BindGroupEntry { binding: 5, resource: wgpu::BindingResource::TextureView(blend) },
                        wgpu::BindGroupEntry { binding: 6, resource: wgpu::BindingResource::Sampler(&self.sampler) },
                    ],
                })
            };
            let edges_group = group(&blank, &blank);
            let weights_group = group(&edges, &blank);
            let blend_group = group(&blank, &weights);
            self.targets = Some(Targets {
                size,
                input,
                edges,
                weights,
                edges_group,
                weights_group,
                blend_group,
                _held: held,
            });
        }
        let (w, h) = (size.0 as f32, size.1 as f32);
        queue.write_buffer(&self.globals, 0, bytemuck::bytes_of(&Globals { metrics: [1.0 / w, 1.0 / h, w, h] }));
    }

    /// Where the finished picture is drawn in its place, once ready.
    pub fn input(&self) -> Option<&wgpu::TextureView> {
        self.targets.as_ref().map(|t| &t.input)
    }

    /// Its three passes, from the picture drawn into [`Smaa::input`] onto
    /// `out`.
    pub fn apply(&self, encoder: &mut wgpu::CommandEncoder, out: &wgpu::TextureView) {
        let Some(t) = &self.targets else { return };
        let pass = |encoder: &mut wgpu::CommandEncoder, target: &wgpu::TextureView, pipeline: &wgpu::RenderPipeline, group: &wgpu::BindGroup| {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("smaa"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, group, &[]);
            pass.draw(0..3, 0..1);
        };
        pass(encoder, &t.edges, &self.edges, &t.edges_group);
        pass(encoder, &t.weights, &self.weights, &t.weights_group);
        pass(encoder, out, &self.blend, &t.blend_group);
    }
}
