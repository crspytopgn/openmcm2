//! The sky box (`RES/SKIES.RES`): a cube of tiles around the camera, turned
//! with it but never moved, drawn behind everything else. Each face is four
//! tiles by four, laid out as the game lays them (0x43ec00); only the tiles
//! a sky has are drawn, so below the horizon the clear colour shows.

use crate::hires::SkyImages;
use crate::renderer::{from_game, DEPTH_FORMAT};
use bytemuck::{Pod, Zeroable};
use glam::{Mat3, Mat4, Vec3};
use mm2_formats::cub::{Cube, TILES};
use wgpu::util::DeviceExt;

/// How far the cube's faces stand from the eye, inside the near and far
/// planes; the shader puts it at the far plane.
const RADIUS: f32 = 100.0;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Vertex {
    position: [f32; 3],
    uv: [f32; 2],
    face: u32,
}

pub struct SkyRenderer {
    pipeline: wgpu::RenderPipeline,
    /// The enhanced drawing's sky ([`crate::graphics`]), when on: the
    /// painted one with its glow, and the real one (`sky_real.wgsl`).
    enhanced: Option<(wgpu::RenderPipeline, wgpu::RenderPipeline, wgpu::BindGroup)>,
    vertices: wgpu::Buffer,
    count: u32,
    globals: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
}

/// A point of face `face` at grid corner (`c`, `r`), 0 to 4 each, column
/// from the left and row from the top, in game coordinates.
fn corner(face: usize, c: f32, r: f32) -> Vec3 {
    let (u, v) = (c / 2.0 - 1.0, 1.0 - r / 2.0);
    match face {
        0 => Vec3::new(u, v, 1.0),
        1 => Vec3::new(-1.0, v, u),
        2 => Vec3::new(-u, v, -1.0),
        3 => Vec3::new(1.0, v, -u),
        4 => Vec3::new(u, 1.0, -v),
        _ => Vec3::new(u, -1.0, v),
    }
}

/// The face and pixel (x right, y down, 0 to `side`) a direction in game
/// coordinates falls on: [`corner`] the other way round.
fn face_at(d: Vec3, side: f32) -> (usize, f32, f32) {
    let a = d.abs();
    let (face, u, v) = if a.z >= a.x && a.z >= a.y {
        if d.z > 0.0 { (0, d.x / a.z, d.y / a.z) } else { (2, -d.x / a.z, d.y / a.z) }
    } else if a.x >= a.y {
        if d.x < 0.0 { (1, d.z / a.x, d.y / a.x) } else { (3, -d.z / a.x, d.y / a.x) }
    } else if d.y > 0.0 {
        (4, d.x / a.y, -d.z / a.y)
    } else {
        (5, d.x / a.y, d.z / a.y)
    };
    (face, (u + 1.0) * 0.5 * side, (1.0 - v) * 0.5 * side)
}

/// Blends each face's border into the faces beside it, so the sky has no
/// hard line where two faces meet: within a band of the edge a pixel takes
/// in the neighbour's pixel as far over the other side, half and half right
/// at the edge. The same across the seams between a face's tiles. Faces
/// with no picture there (below the horizon) are left.
fn soften_seams(faces: &mut [u8], side: u32) {
    let n = side as usize;
    let per = n * n * 4;
    if faces.len() < per * 6 || n < 16 {
        return;
    }
    let src = faces[..per * 6].to_vec();
    let band = (side as f32 / 12.0).max(4.0);
    let inner = (side as f32 / 40.0).max(3.0);
    let fetch = |face: usize, x: f32, y: f32| -> Option<[f32; 4]> {
        // bilinear, clamped inside the face
        let x = (x - 0.5).clamp(0.0, (n - 1) as f32);
        let y = (y - 0.5).clamp(0.0, (n - 1) as f32);
        let (x0, y0) = (x.floor() as usize, y.floor() as usize);
        let (x1, y1) = ((x0 + 1).min(n - 1), (y0 + 1).min(n - 1));
        let (fx, fy) = (x - x0 as f32, y - y0 as f32);
        let px = |xx: usize, yy: usize| {
            let i = face * per + (yy * n + xx) * 4;
            [src[i] as f32, src[i + 1] as f32, src[i + 2] as f32, src[i + 3] as f32]
        };
        let (a, b, c, d) = (px(x0, y0), px(x1, y0), px(x0, y1), px(x1, y1));
        let mut out = [0.0; 4];
        for k in 0..4 {
            out[k] = (a[k] * (1.0 - fx) + b[k] * fx) * (1.0 - fy) + (c[k] * (1.0 - fx) + d[k] * fx) * fy;
        }
        // no picture there
        (out[3] > 250.0 && out[0] + out[1] + out[2] > 0.0).then_some(out)
    };
    for face in 0..6 {
        for y in 0..n {
            for x in 0..n {
                let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
                let s = side as f32;
                // nearest edge and how far in
                let near = [(fx, 0), (s - fx, 1), (fy, 2), (s - fy, 3)];
                let mut mix = [0.0f32; 4];
                let mut weight = 0.0;
                for &(k, edge) in &near {
                    if k >= band {
                        continue;
                    }
                    // the point as far past the edge, on this face's plane
                    let (mx, my) = match edge {
                        0 => (-fx, fy),
                        1 => (2.0 * s - fx, fy),
                        2 => (fx, -fy),
                        _ => (fx, 2.0 * s - fy),
                    };
                    let c = mx / s * 4.0;
                    let r = my / s * 4.0;
                    let d = corner(face, c, r);
                    let (other, ox, oy) = face_at(d, s);
                    if other == face {
                        continue;
                    }
                    let Some(p) = fetch(other, ox, oy) else { continue };
                    let w = 0.5 * (1.0 - k / band).powf(1.5);
                    for i in 0..3 {
                        mix[i] += p[i] * w;
                    }
                    weight += w;
                }
                // the seams between the four by four tiles inside a face
                let tile = s / TILES as f32;
                for t in 1..TILES {
                    let b = t as f32 * tile;
                    for (k, mx, my) in [((fx - b).abs(), 2.0 * b - fx, fy), ((fy - b).abs(), fx, 2.0 * b - fy)] {
                        if k >= inner {
                            continue;
                        }
                        let Some(p) = fetch(face, mx, my) else { continue };
                        let w = 0.5 * (1.0 - k / inner).powf(1.5);
                        for i in 0..3 {
                            mix[i] += p[i] * w;
                        }
                        weight += w;
                    }
                }
                if weight <= 0.0 {
                    continue;
                }
                let i = face * per + (y * n + x) * 4;
                if src[i + 3] < 250 {
                    continue;
                }
                let keep = 1.0 - weight.min(0.75);
                let scale = weight.min(0.75) / weight;
                for k in 0..3 {
                    let v = src[i + k] as f32 * keep + mix[k] * scale;
                    faces[i + k] = v.round().clamp(0.0, 255.0) as u8;
                }
            }
        }
    }
}

impl SkyRenderer {
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        cube: &Cube,
        images: &SkyImages,
        format: wgpu::TextureFormat,
        samples: u32,
        enhanced: Option<&wgpu::BindGroupLayout>,
    ) -> SkyRenderer {
        let side = images.side;
        // Seven layers, not six, so OpenGL keeps it an array, not a cube
        // map (see `renderer::array_layers`); the seventh is never drawn.
        let layers = crate::renderer::array_layers(6, side, side);
        let mut faces = images.faces.clone();
        // The painted faces don't quite meet at the cube's edges (hard
        // lines across clouds); the enhanced look blends them together.
        if enhanced.is_some() {
            soften_seams(&mut faces, side);
        }
        faces.resize(images.faces.len() / 6 * layers as usize, 0);
        let texture = device.create_texture_with_data(
            queue,
            &wgpu::TextureDescriptor {
                label: Some("sky"),
                size: wgpu::Extent3d {
                    width: side,
                    height: side,
                    depth_or_array_layers: layers,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8UnormSrgb,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            },
            wgpu::util::TextureDataOrder::LayerMajor,
            &faces,
        );
        let mut vertices = Vec::new();
        for (face, tiles) in cube.faces.iter().enumerate() {
            for (t, _) in tiles.iter().enumerate().filter(|(_, t)| t.is_some()) {
                let (c, r) = ((t % TILES) as f32, (t / TILES) as f32);
                let at = |dc: f32, dr: f32| Vertex {
                    position: (from_game(corner(face, c + dc, r + dr)) * RADIUS).into(),
                    uv: [(c + dc) / TILES as f32, (r + dr) / TILES as f32],
                    face: face as u32,
                };
                let quad = [at(0.0, 0.0), at(1.0, 0.0), at(1.0, 1.0), at(0.0, 1.0)];
                vertices.extend([0, 1, 2, 0, 2, 3].map(|i| quad[i]));
            }
        }
        let vertex_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("sky"),
            contents: bytemuck::cast_slice(&vertices),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let globals = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("sky globals"),
            // The turn, and for the real sky its inverse.
            size: 128,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("sky"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let shader = crate::enhance::shader(device, "sky", include_str!("sky.wgsl"));
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("sky"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<Vertex>() as u64,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x2, 2 => Uint32],
                })],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(format.into())],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(false),
                // Drawn after the solid scene (Renderer::render), at depth 1,
                // only where nothing was: the same picture, shaded less.
                depth_compare: Some(wgpu::CompareFunction::LessEqual),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: wgpu::MultisampleState {
                count: samples,
                ..Default::default()
            },
            multiview_mask: None,
            cache: None,
        });
        let enhanced = enhanced.map(|enh| {
            use crate::enhance::{sampler, texture, uniform};
            let group_layout = crate::enhance::layout(
                device,
                "sky enhanced",
                &[
                    (0, wgpu::ShaderStages::VERTEX_FRAGMENT, uniform()),
                    (1, wgpu::ShaderStages::FRAGMENT, texture(wgpu::TextureViewDimension::D2Array, wgpu::TextureSampleType::Float { filterable: true })),
                    (2, wgpu::ShaderStages::FRAGMENT, sampler()),
                ],
            );
            let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("sky enhanced"),
                bind_group_layouts: &[Some(&group_layout), Some(enh)],
                immediate_size: 0,
            });
            let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("sky enhanced"),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_enhanced"),
                    compilation_options: Default::default(),
                    buffers: &[Some(wgpu::VertexBufferLayout {
                        array_stride: std::mem::size_of::<Vertex>() as u64,
                        step_mode: wgpu::VertexStepMode::Vertex,
                        attributes: &wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x2, 2 => Uint32],
                    })],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fs_enhanced"),
                    compilation_options: Default::default(),
                    targets: &[Some(format.into())],
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: DEPTH_FORMAT,
                    depth_write_enabled: Some(false),
                    // Drawn after the solid scene (Renderer::render), at depth 1,
                // only where nothing was: the same picture, shaded less.
                depth_compare: Some(wgpu::CompareFunction::LessEqual),
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                multisample: wgpu::MultisampleState {
                    count: samples,
                    ..Default::default()
                },
                multiview_mask: None,
                cache: None,
            });
            let real = crate::enhance::shader(device, "real sky", include_str!("sky_real.wgsl"));
            let real = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("real sky"),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &real,
                    entry_point: Some("vs_full"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &real,
                    entry_point: Some("fs_real"),
                    compilation_options: Default::default(),
                    targets: &[Some(format.into())],
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: DEPTH_FORMAT,
                    depth_write_enabled: Some(false),
                    // Drawn after the solid scene (Renderer::render), at depth 1,
                // only where nothing was: the same picture, shaded less.
                depth_compare: Some(wgpu::CompareFunction::LessEqual),
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                multisample: wgpu::MultisampleState {
                    count: samples,
                    ..Default::default()
                },
                multiview_mask: None,
                cache: None,
            });
            (pipeline, real, group_layout)
        });
        let faces = texture.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            ..Default::default()
        });
        let group = |layout: &wgpu::BindGroupLayout| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("sky"),
                layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: globals.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(&faces),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::Sampler(&sampler),
                    },
                ],
            })
        };
        let enhanced = enhanced.map(|(pipeline, real, layout)| (pipeline, real, group(&layout)));
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("sky"),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: globals.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&texture.create_view(
                        &wgpu::TextureViewDescriptor {
                            dimension: Some(wgpu::TextureViewDimension::D2Array),
                            ..Default::default()
                        },
                    )),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&sampler),
                },
            ],
        });
        SkyRenderer {
            pipeline,
            enhanced,
            vertices: vertex_buffer,
            count: vertices.len() as u32,
            globals,
            bind_group,
        }
    }

    /// Points the sky with the camera: its turn alone, not its place.
    pub fn update(&self, queue: &wgpu::Queue, proj: Mat4, view: Mat4) {
        let turn = proj * Mat4::from_mat3(Mat3::from_mat4(view));
        queue.write_buffer(&self.globals, 0, bytemuck::bytes_of(&turn.to_cols_array()));
        if self.enhanced.is_some() {
            queue.write_buffer(&self.globals, 64, bytemuck::bytes_of(&turn.inverse().to_cols_array()));
        }
    }

    /// Draws the sky as the enhanced drawing does, with its shared group:
    /// the real sky for `real`, else the painted one with its glow.
    pub fn draw_enhanced(&self, pass: &mut wgpu::RenderPass<'_>, shared: &wgpu::BindGroup, real: bool) {
        let Some((pipeline, real_sky, group)) = &self.enhanced else {
            return self.draw(pass);
        };
        pass.set_bind_group(1, shared, &[]);
        pass.set_bind_group(0, group, &[]);
        if real {
            pass.set_pipeline(real_sky);
            pass.draw(0..3, 0..1);
            return;
        }
        pass.set_pipeline(pipeline);
        pass.set_vertex_buffer(0, self.vertices.slice(..));
        pass.draw(0..self.count, 0..1);
    }

    pub fn draw(&self, pass: &mut wgpu::RenderPass<'_>) {
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.bind_group, &[]);
        pass.set_vertex_buffer(0, self.vertices.slice(..));
        pass.draw(0..self.count, 0..1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn faces_meet() {
        // The top-left of the front face is the front-left of the top.
        assert_eq!(corner(0, 0.0, 0.0), Vec3::new(-1.0, 1.0, 1.0));
        assert_eq!(corner(4, 0.0, 4.0), Vec3::new(-1.0, 1.0, 1.0));
        // Going right along the front reaches the right face's left edge.
        assert_eq!(corner(0, 4.0, 2.0), corner(3, 0.0, 2.0));
        assert_eq!(corner(3, 4.0, 2.0), corner(2, 0.0, 2.0));
        assert_eq!(corner(2, 4.0, 2.0), corner(1, 0.0, 2.0));
        assert_eq!(corner(1, 4.0, 2.0), corner(0, 0.0, 2.0));
    }
}
