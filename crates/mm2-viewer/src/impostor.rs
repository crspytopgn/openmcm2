//! The far trees' pictures from round about (impostors), for the enhanced
//! drawing's `impostors`: as a track loads, each kind of eco-system tree
//! is drawn from [`VIEWS`] ways round it into one picture (its colour and,
//! beside it, which way its leaves face), and a far tree's card shows the
//! two pictures taken nearest the way the eye sees it from, blended, lit
//! by the sun as the tree's own leaves would be. So a far tree keeps its
//! shape and its sunny and shady sides from any way round, where the
//! game's one flat picture of it turns with the eye.
//!
//! Only drawn: what the trees are and where is the game's.

use glam::{Mat4, Vec3};
use std::sync::atomic::{AtomicBool, Ordering};

/// The ways round each tree it is pictured from.
pub const VIEWS: u32 = 8;
/// The most kinds of tree pictured; a track with more keeps the game's
/// flat pictures.
pub const MOST_KINDS: usize = 24;
/// A picture's size, pixels, and the margin left round the tree in it
/// (so its smaller copies, far off, don't take in the next one's).
const CELL_W: u32 = 128;
const CELL_H: u32 = 256;
const MARGIN: u32 = 8;
const LEVELS: u32 = 5;
const COLOUR: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;
const NORMAL: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const DEPTH: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;

/// Whether the trees' pictures are wanted (the `impostors` switch), set
/// before the objects are made.
pub static WANTED: AtomicBool = AtomicBool::new(false);

pub fn wanted() -> bool {
    WANTED.load(Ordering::Relaxed)
}

/// A kind of tree: its model's name, the first one's vertices (as placed,
/// in drawing coordinates), its foot, and its size, ft.
#[derive(Clone, Debug)]
pub struct Species {
    pub model: String,
    pub vertices: std::ops::Range<u32>,
    pub foot: Vec3,
    pub radius: f32,
    pub height: f32,
}

/// A tree's radius and height (ft) in one number, eighths of a ft each:
/// the height's above 4096.
pub fn pack_size(radius: f32, height: f32) -> f32 {
    let r = (radius * 8.0).round().clamp(1.0, 4095.0);
    let h = (height * 8.0).round().clamp(1.0, 2047.0);
    h * 4096.0 + r
}

/// The pictures: colour and the leaves' way, a row for each kind and a
/// column for each way round.
pub struct Impostors {
    pub colour: wgpu::TextureView,
    pub normal: wgpu::TextureView,
    pub rows: u32,
    _held: crate::gpu_free::Held,
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Cell {
    view_proj: [[f32; 4]; 4],
    foot: [f32; 4],
    eye: [f32; 4],
}

/// Pictures each kind in `species` from round about, drawing its first
/// tree's triangles (`indices`, of `vertices`) with each draw's texture
/// group (`draws`, laid out as `texture_layout`).
#[allow(clippy::too_many_arguments)]
pub fn bake(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    species: &[Species],
    indices: &[u32],
    vertices: &wgpu::Buffer,
    vertex_layout: &wgpu::VertexBufferLayout<'_>,
    draws: &[(std::ops::Range<u32>, wgpu::BindGroup)],
    texture_layout: &wgpu::BindGroupLayout,
) -> Option<Impostors> {
    if species.is_empty() || species.len() > MOST_KINDS {
        return None;
    }
    let rows = species.len() as u32;
    let (width, height) = (CELL_W * VIEWS, CELL_H * rows);
    let mut held = crate::gpu_free::Held::default();
    let picture = |held: &mut crate::gpu_free::Held, label, format, levels| {
        held.texture(device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
            mip_level_count: levels,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        }))
    };
    let colour = picture(&mut held, "impostor colour", COLOUR, LEVELS);
    let normal = picture(&mut held, "impostor normal", NORMAL, LEVELS);
    let depth = picture(&mut held, "impostor depth", DEPTH, 1);
    let level = |t: &wgpu::Texture, k: u32| {
        t.create_view(&wgpu::TextureViewDescriptor { base_mip_level: k, mip_level_count: Some(1), ..Default::default() })
    };

    // Each kind's triangles, per draw: those of its first tree.
    let mut own: Vec<u32> = Vec::new();
    let mut runs: Vec<Vec<(std::ops::Range<u32>, usize)>> = Vec::new();
    for s in species {
        let mut mine = Vec::new();
        for (d, (range, _)) in draws.iter().enumerate() {
            let start = own.len() as u32;
            for tri in indices[range.start as usize..range.end as usize].chunks_exact(3) {
                if tri.iter().all(|i| s.vertices.contains(i)) {
                    own.extend_from_slice(tri);
                }
            }
            if own.len() as u32 > start {
                mine.push((start..own.len() as u32, d));
            }
        }
        runs.push(mine);
    }
    if own.is_empty() {
        return None;
    }
    use wgpu::util::DeviceExt;
    let own = held.buffer(device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("impostor indices"),
        contents: bytemuck::cast_slice(&own),
        usage: wgpu::BufferUsages::INDEX,
    }));

    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("impostor"),
        source: wgpu::ShaderSource::Wgsl(include_str!("impostor.wgsl").into()),
    });
    let cell_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("impostor cell"),
        entries: &[crate::enhance::entry(0, wgpu::ShaderStages::VERTEX_FRAGMENT, crate::enhance::uniform())],
    });
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("impostor"),
        bind_group_layouts: &[Some(&cell_layout), Some(texture_layout)],
        immediate_size: 0,
    });
    let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("impostor"),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vs_tree"),
            compilation_options: Default::default(),
            buffers: &[Some(vertex_layout.clone())],
        },
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs_tree"),
            compilation_options: Default::default(),
            targets: &[Some(COLOUR.into()), Some(NORMAL.into())],
        }),
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: Some(wgpu::DepthStencilState {
            format: DEPTH,
            depth_write_enabled: Some(true),
            depth_compare: Some(wgpu::CompareFunction::Less),
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: Default::default(),
        multiview_mask: None,
        cache: None,
    });

    // A camera for each kind and way: level with the tree's middle, far
    // off, square on (orthographic), the tree filling its picture but
    // for the margin.
    let mut cells = Vec::new();
    for (row, s) in species.iter().enumerate() {
        for k in 0..VIEWS {
            let a = k as f32 / VIEWS as f32 * std::f32::consts::TAU;
            let way = Vec3::new(a.sin(), 0.0, a.cos());
            let middle = Vec3::Y * (s.height * 0.5);
            let far = s.radius * 4.0 + s.height * 2.0;
            let view = Mat4::look_at_rh(middle + way * far, middle, Vec3::Y);
            let half_w = s.radius * CELL_W as f32 / (CELL_W - 2 * MARGIN) as f32;
            let half_h = s.height * 0.5 * CELL_H as f32 / (CELL_H - 2 * MARGIN) as f32;
            let proj = Mat4::orthographic_rh(-half_w, half_w, -half_h, half_h, 0.0, far * 2.0);
            let cell = Cell {
                view_proj: (proj * view).to_cols_array_2d(),
                foot: s.foot.extend(0.0).into(),
                eye: way.extend(0.0).into(),
            };
            let buffer = held.buffer(device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("impostor cell"),
                contents: bytemuck::bytes_of(&cell),
                usage: wgpu::BufferUsages::UNIFORM,
            }));
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("impostor cell"),
                layout: &cell_layout,
                entries: &[wgpu::BindGroupEntry { binding: 0, resource: buffer.as_entire_binding() }],
            });
            cells.push((row as u32, k, group));
        }
    }

    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("impostors") });
    {
        let colour0 = level(&colour, 0);
        let normal0 = level(&normal, 0);
        let depth0 = depth.create_view(&Default::default());
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("impostors"),
            color_attachments: &[
                Some(wgpu::RenderPassColorAttachment {
                    view: &colour0,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store },
                }),
                Some(wgpu::RenderPassColorAttachment {
                    view: &normal0,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color { r: 0.5, g: 1.0, b: 0.5, a: 0.0 }),
                        store: wgpu::StoreOp::Store,
                    },
                }),
            ],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &depth0,
                depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(1.0), store: wgpu::StoreOp::Discard }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&pipeline);
        pass.set_vertex_buffer(0, vertices.slice(..));
        pass.set_index_buffer(own.slice(..), wgpu::IndexFormat::Uint32);
        for (row, k, group) in &cells {
            let (x, y) = ((k * CELL_W) as f32, (row * CELL_H) as f32);
            pass.set_viewport(x, y, CELL_W as f32, CELL_H as f32, 0.0, 1.0);
            pass.set_scissor_rect(k * CELL_W, row * CELL_H, CELL_W, CELL_H);
            pass.set_bind_group(0, group, &[]);
            for (range, d) in &runs[*row as usize] {
                pass.set_bind_group(1, &draws[*d].1, &[]);
                pass.draw_indexed(range.clone(), 0, 0..1);
            }
        }
    }

    // The smaller copies, each from the one before: colours weighted by
    // how solid each pixel is, and a little more solid than the plain
    // mean, so the far trees don't thin out to nothing.
    let down_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("impostor down"),
        entries: &[crate::enhance::entry(
            1,
            wgpu::ShaderStages::FRAGMENT,
            crate::enhance::texture(wgpu::TextureViewDimension::D2, wgpu::TextureSampleType::Float { filterable: true }),
        )],
    });
    let down = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("impostor down"),
        bind_group_layouts: &[Some(&down_layout)],
        immediate_size: 0,
    });
    let down_pipeline = |format: wgpu::TextureFormat| {
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("impostor down"),
            layout: Some(&down),
            vertex: wgpu::VertexState { module: &shader, entry_point: Some("vs_full"), compilation_options: Default::default(), buffers: &[] },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_down"),
                compilation_options: Default::default(),
                targets: &[Some(format.into())],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
        })
    };
    for (texture, format) in [(&colour, COLOUR), (&normal, NORMAL)] {
        let p = down_pipeline(format);
        for k in 1..LEVELS {
            let src = level(texture, k - 1);
            let dst = level(texture, k);
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("impostor down"),
                layout: &down_layout,
                entries: &[wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&src) }],
            });
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("impostor down"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &dst,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&p);
            pass.set_bind_group(0, &group, &[]);
            pass.draw(0..3, 0..1);
        }
    }
    queue.submit([encoder.finish()]);
    eprintln!("impostors: {} kinds of tree pictured from {VIEWS} ways", species.len());
    Some(Impostors {
        colour: colour.create_view(&Default::default()),
        normal: normal.create_view(&Default::default()),
        rows,
        _held: held,
    })
}
