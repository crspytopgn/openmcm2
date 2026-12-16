//! The enhanced drawing's targets and last steps ([`crate::graphics`]):
//! the scene is drawn in HDR with anti-aliasing, then ambient occlusion and
//! bloom are worked out and the result tone mapped onto the screen.

use crate::graphics::HDR_FORMAT;
use crate::renderer::DEPTH_FORMAT;
use bytemuck::{Pod, Zeroable};
use glam::Mat4;

/// The occlusion (r) and the contact shadows (g).
const AO_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rg8Unorm;
/// The occlusion blurred (r, g as AO_FORMAT), and when settled over the
/// frames (fs_settle) how far off each pixel's surface is (a), to know it
/// again the next frame.
const AO_BLURRED_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
/// The moving models' motion on screen (objects.rs fs_motion): pixels
/// back to where each was a frame ago, how far it is, and 1 where drawn.
pub const MOTION_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
pub const MOTION_DEPTH: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;

/// What temporal anti-aliasing needs of a frame: the camera's view
/// unshifted, from the screen back into the world, the last frame's into
/// its screen, and where the camera is; `fresh` to start over (a cut).
#[derive(Clone, Copy)]
pub struct Taa {
    pub inverse: Mat4,
    pub before: Mat4,
    pub camera: glam::Vec3,
    /// How far this frame is drawn aside, pixels right and down.
    pub shift: [f32; 2],
    pub fresh: bool,
}
/// How much the scene is sharpened after temporal anti-aliasing.
const TAA_SHARPEN: f32 = 0.8;
/// The picture FSR (fsr.wgsl) works on, in gamma 2: the finished scene
/// at its own size, and stretched to the screen's.
const FSR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
/// RCAS's sharpening after FSR's stretch, in stops down from its
/// sharpest (AMD's own default 0.2): gentle, so no edge looks drawn on.
const FSR_SHARPNESS_STOPS: f32 = 0.5;
/// After temporal anti-aliasing (which rebuilds at the screen's size
/// itself, so only RCAS follows), a little firmer.
const FSR_TAA_SHARPNESS_STOPS: f32 = 0.35;
/// How far the bounced light reaches (ft), and how strongly it shows.
const BOUNCE_REACH: f32 = 8.0;
const BOUNCE_STRENGTH: f32 = 1.2;
/// The Enhanced+ preset's bounce light, and its sun shafts, this many times
/// as strong: plainly there rather than a hint.
const NEXTGEN_BOUNCE: f32 = 1.6;
const NEXTGEN_SHAFTS: f32 = 1.5;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct FsrGlobals {
    input: [f32; 4],
    output: [f32; 4],
    sharp: [f32; 4],
}

/// FSR's own targets, made only while it is on: the finished scene at its
/// size (or, after temporal anti-aliasing, the screen's), and stretched.
struct FsrTargets {
    _held: crate::gpu_free::Held,
    /// The finished scene, in gamma 2, at the scene's size; and at the
    /// screen's, after temporal anti-aliasing.
    small: wgpu::TextureView,
    full: wgpu::TextureView,
    /// The last step's groups writing them, and EASU's and RCAS's.
    composite: wgpu::BindGroup,
    taa_composite: [wgpu::BindGroup; 2],
    easu: wgpu::BindGroup,
    /// RCAS reads `full`: EASU's stretch, or temporal anti-aliasing's
    /// picture finished at the screen's size.
    rcas_full: wgpu::BindGroup,
    /// SGSR's (fsr.wgsl `fs_sgsr`), reading `small`: in place of EASU and
    /// RCAS where the lighter stretch is wanted.
    sgsr: wgpu::BindGroup,
}
/// Halvings in the bloom's chain.
const BLOOM_STEPS: usize = 6;

/// The plain depth the anti-aliased scene's depth is copied to.
const SINGLE_DEPTH: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;

/// Copies each pixel's first depth sample, exactly (24 bits fit in a
/// float's 32).
pub(crate) const DEPTH_COPY: &str = r#"
@group(0) @binding(0) var src: texture_depth_multisampled_2d;

@vertex
fn vs_full(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let p = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4<f32>(p * 2.0 - 1.0, 0.0, 1.0);
}

@fragment
fn fs_copy(@builtin(position) at: vec4<f32>) -> @builtin(frag_depth) f32 {
    return textureLoad(src, vec2<i32>(at.xy), 0);
}
"#;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct PostGlobals {
    inv_proj: [[f32; 4]; 4],
    size: [f32; 4],
    flags: [f32; 4],
    params: [f32; 4],
    /// The sun's place on the screen (0 to 1) and how strong its shafts
    /// are (0 for none), and its colour.
    sun: [f32; 4],
    sun_colour: [f32; 4],
    /// From this frame's screen to the last frame's, for motion blur.
    reproject: [[f32; 4]; 4],
    /// Replays' camera look: x the distance in focus (ft), y the blur's
    /// size out of focus (px), z the motion blur's strength, w 1 on.
    cinematic: [f32; 4],
    /// x 1 when the scene is drawn smaller than the screen and stretched
    /// over it; y how strong the ray-traced light shafts are (0 for the
    /// screen's own).
    scaled: [f32; 4],
    /// Temporal anti-aliasing (Taa): from the screen into the world, and
    /// the world into the last frame's screen, unshifted; the camera; x 1
    /// with a history to blend with, y how much the result is sharpened.
    taa_inverse: [[f32; 4]; 4],
    taa_before: [[f32; 4]; 4],
    taa_camera: [f32; 4],
    taa: [f32; 4],
    /// The size temporal anti-aliasing draws at (the screen's, so it
    /// rebuilds a scene drawn smaller at the screen's own sharpness), and
    /// one over each.
    taa_out: [f32; 4],
    /// The rain when drawn in the last step (with temporal anti-aliasing):
    /// the time, how hard it rains, the screen's shape, the camera's x;
    /// and its colour.
    rain: [f32; 4],
    rain_colour: [f32; 4],
    /// From the camera's space to the screen.
    proj: [[f32; 4]; 4],
    /// The way to the sun in the camera's space, and how dark the contact
    /// shadows are (0 for none).
    view_sun: [f32; 4],
    /// The way up in the camera's space, and how wet the ground is for its
    /// reflections (0 for none).
    view_up: [f32; 4],
    /// x 1 for the horizon-based occlusion (GTAO).
    extra: [f32; 4],
    /// x 1 to dither the last step, so smooth skies show no bands; y 1
    /// with the moving models' motion drawn; z the frame (0 to 63); w
    /// settling over the frames: 1 starting, 2 with a history.
    modern: [f32; 4],
    /// From this frame's camera space to the last frame's screen.
    settle_before: [[f32; 4]; 4],
    /// The exhausts' heat shimmer (Screen::heat).
    heat: [[f32; 4]; HEAT_MOST],
    heat_info: [f32; 4],
    heat_way: [[f32; 4]; HEAT_MOST],
}

/// What the screen-space effects need of the scene beyond the projection.
#[derive(Clone, Copy)]
pub struct Screen {
    /// From the drawing to the camera's space.
    pub view: Mat4,
    /// The way to the sun (drawing coordinates).
    pub to_sun: glam::Vec3,
    /// How dark the contact shadows are, 0 for none.
    pub contact: f32,
    /// How wet the ground is for its reflections, 0 for none.
    pub wet: f32,
    /// The exhausts' heat shimmer: each one's place on the screen (0 to
    /// 1), its size there (of the screen's height) and strength; and how
    /// many, and the clock (s).
    pub heat: [[f32; 4]; HEAT_MOST],
    pub heat_info: [f32; 4],
    /// Where each plume ends on the screen (0 to 1), and how far the pipe
    /// and the plume's end are from the eye (ft, along the view).
    pub heat_way: [[f32; 4]; HEAT_MOST],
}

/// The most exhausts that shimmer.
pub const HEAT_MOST: usize = 8;

/// What the scene is drawn into, at one size.
struct Targets {
    /// Its textures, destroyed when it goes.
    _held: crate::gpu_free::Held,
    size: (u32, u32),
    /// The screen's size: temporal anti-aliasing's outputs are made at it.
    output: (u32, u32),
    /// The multisampled colour, when anti-aliasing, resolved into `hdr`.
    msaa: Option<wgpu::TextureView>,
    hdr: wgpu::TextureView,
    depth: wgpu::TextureView,
    depth_tex: wgpu::Texture,
    /// Anti-aliased, the depth's first sample copied to a plain depth
    /// texture for the occlusion and the reflections, which read it many
    /// times a pixel: a plain texture is a quarter or less of the memory
    /// to fetch from. The same values, so the same picture.
    depth_single: Option<(wgpu::TextureView, wgpu::BindGroup)>,
    depth_single_tex: Option<wgpu::Texture>,
    dlssg_motion: Option<(wgpu::Texture, wgpu::TextureView, wgpu::BindGroup)>,
    ao_group: wgpu::BindGroup,
    ao: wgpu::TextureView,
    blur_group: wgpu::BindGroup,
    blurred: wgpu::TextureView,
    /// The reflections in wet ground, at half size, and the group making
    /// them from the scene.
    ssr: wgpu::TextureView,
    ssr_group: wgpu::BindGroup,
    bloom: Vec<wgpu::TextureView>,
    /// Bloom's first step, then each step down (from the one above), then
    /// each step up (from the one below).
    bloom_first: wgpu::BindGroup,
    bloom_down: Vec<wgpu::BindGroup>,
    bloom_up: Vec<wgpu::BindGroup>,
    composite: wgpu::BindGroup,
    /// The moving models' motion and its depth (objects.rs draw_motion).
    motion: wgpu::TextureView,
    motion_depth: wgpu::TextureView,
    /// Temporal anti-aliasing's two outputs, written in turn, each the
    /// history of the next: each one's blend (from the other), and bloom
    /// and the last step reading it.
    taa: [wgpu::BindGroup; 2],
    taa_bloom: [wgpu::BindGroup; 2],
    taa_composite: [wgpu::BindGroup; 2],
    history: [wgpu::TextureView; 2],
    /// The light bounced off what is round about (fs_bounce) at half size,
    /// blurred, and the groups making them.
    bounce_raw: wgpu::TextureView,
    bounce: wgpu::TextureView,
    bounce_group: wgpu::BindGroup,
    bounce_blur_group: wgpu::BindGroup,
    /// Settling over the frames (fs_settle): this frame's blurred
    /// occlusion and bounce before they are settled into `blurred` and
    /// `bounce`, copies of those kept for the next frame, the groups
    /// settling them, and the textures to copy between.
    ao_fresh: wgpu::TextureView,
    bounce_fresh: wgpu::TextureView,
    ao_settle_group: wgpu::BindGroup,
    bounce_settle_group: wgpu::BindGroup,
    settle_copies: [(wgpu::Texture, wgpu::Texture); 2],
    fsr: Option<FsrTargets>,
}

pub struct Post {
    samples: u32,
    /// The ray-traced light shafts (crate::rt) and how strong they show,
    /// when drawn; a blank stand-in for the group.
    traced_shafts: Option<wgpu::TextureView>,
    pub shaft_strength: f32,
    /// The sun's colour for them: theirs whether or not the sun is on
    /// screen (the screen's own shafts know it only while it is).
    pub shaft_colour: [f32; 3],
    blank: wgpu::TextureView,
    globals: wgpu::Buffer,
    sampler: wgpu::Sampler,
    ao: wgpu::RenderPipeline,
    ao_blur: wgpu::RenderPipeline,
    ssr: wgpu::RenderPipeline,
    bloom_first: wgpu::RenderPipeline,
    bloom_down: wgpu::RenderPipeline,
    bloom_up: wgpu::RenderPipeline,
    composite: wgpu::RenderPipeline,
    taa: wgpu::RenderPipeline,
    bounce: wgpu::RenderPipeline,
    bounce_blur: wgpu::RenderPipeline,
    /// FSR (fsr.wgsl): the last step into its picture, its stretch, its
    /// sharpening onto the screen, and their numbers.
    composite_fsr: wgpu::RenderPipeline,
    easu: wgpu::RenderPipeline,
    rcas: wgpu::RenderPipeline,
    sgsr: wgpu::RenderPipeline,
    fsr_globals: wgpu::Buffer,
    /// Whether FSR's targets are wanted at the next frame (the upgrade
    /// `fsr` on, and the scene drawn smaller or temporally anti-aliased).
    pub fsr_wanted: bool,
    /// Whether Streamline DLSS-G full-screen motion vectors are generated (`--dlssg`).
    pub dlssg_wanted: bool,
    dlssg_motion: wgpu::RenderPipeline,
    /// SMAA (crate::smaa) after the last step, made when first wanted.
    smaa: Option<crate::smaa::Smaa>,
    /// The screen's format, for SMAA's picture.
    format: wgpu::TextureFormat,
    /// Settling the occlusion and bounce over the frames (fs_settle).
    ao_settle: wgpu::RenderPipeline,
    bounce_settle: wgpu::RenderPipeline,
    /// The last frame's from the drawing to its screen, whether it was
    /// settled (so this one has a history), and the frames counted.
    settle_last: std::cell::Cell<Option<Mat4>>,
    frame: std::cell::Cell<u32>,
    /// Copies the anti-aliased depth's first sample (`depth_single`).
    depth_copy: Option<wgpu::RenderPipeline>,
    /// Which of the outputs is written next, and whether the other holds
    /// the last frame.
    taa_next: std::cell::Cell<usize>,
    taa_valid: std::cell::Cell<bool>,
    targets: Option<Targets>,
}

fn pipeline(
    device: &wgpu::Device,
    shader: &wgpu::ShaderModule,
    entry: &str,
    format: wgpu::TextureFormat,
    blend: Option<wgpu::BlendState>,
) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(entry),
        layout: None,
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_full"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some(entry),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend,
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        primitive: Default::default(),
        depth_stencil: None,
        multisample: Default::default(),
        multiview_mask: None,
        cache: None,
    })
}

impl Post {
    /// For a scene drawn with `samples` per pixel, shown on a `format`
    /// target.
    pub fn new(device: &wgpu::Device, samples: u32, format: wgpu::TextureFormat) -> Post {
        let depth_type = if samples > 1 {
            "texture_depth_multisampled_2d"
        } else {
            "texture_depth_2d"
        };
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("post"),
            source: wgpu::ShaderSource::Wgsl(include_str!("post.wgsl").replace("DEPTH_TEXTURE", depth_type).into()),
        });
        // The occlusion and the reflections read the plain copy.
        let single = match samples > 1 {
            true => device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("post (plain depth)"),
                source: wgpu::ShaderSource::Wgsl(include_str!("post.wgsl").replace("DEPTH_TEXTURE", "texture_depth_2d").into()),
            }),
            false => shader.clone(),
        };
        let depth_copy = (samples > 1).then(|| {
            let copy = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("depth copy"),
                source: wgpu::ShaderSource::Wgsl(DEPTH_COPY.into()),
            });
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("depth copy"),
                layout: None,
                vertex: wgpu::VertexState {
                    module: &copy,
                    entry_point: Some("vs_full"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &copy,
                    entry_point: Some("fs_copy"),
                    compilation_options: Default::default(),
                    targets: &[],
                }),
                primitive: Default::default(),
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: SINGLE_DEPTH,
                    depth_write_enabled: Some(true),
                    depth_compare: Some(wgpu::CompareFunction::Always),
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                multisample: Default::default(),
                multiview_mask: None,
                cache: None,
            })
        });
        let add = wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent::REPLACE,
        };
        let fsr_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("fsr"),
            source: wgpu::ShaderSource::Wgsl(include_str!("fsr.wgsl").into()),
        });
        let blank = Self::texture(device, "no shafts", (1, 1), HDR_FORMAT, 1, wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT)
            .create_view(&Default::default());
        Post {
            traced_shafts: None,
            shaft_strength: 0.0,
            shaft_colour: [0.0; 3],
            blank,
            samples,
            globals: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("post"),
                size: std::mem::size_of::<PostGlobals>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            sampler: device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("post"),
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                ..Default::default()
            }),
            ao: pipeline(device, &single, "fs_ao", AO_FORMAT, None),
            ao_blur: pipeline(device, &shader, "fs_ao_blur", AO_BLURRED_FORMAT, None),
            ssr: pipeline(device, &single, "fs_ssr", HDR_FORMAT, None),
            depth_copy,
            bloom_first: pipeline(device, &shader, "fs_bloom_first", HDR_FORMAT, None),
            bloom_down: pipeline(device, &shader, "fs_bloom_down", HDR_FORMAT, None),
            bloom_up: pipeline(device, &shader, "fs_bloom_up", HDR_FORMAT, Some(add)),
            composite: pipeline(device, &shader, "fs_composite", format, None),
            taa: pipeline(device, &shader, "fs_taa", HDR_FORMAT, None),
            bounce: pipeline(device, &single, "fs_bounce", HDR_FORMAT, None),
            bounce_blur: pipeline(device, &single, "fs_bounce_blur", HDR_FORMAT, None),
            composite_fsr: pipeline(device, &shader, "fs_composite", FSR_FORMAT, None),
            easu: pipeline(device, &fsr_shader, "fs_easu", FSR_FORMAT, None),
            rcas: pipeline(device, &fsr_shader, "fs_rcas", format, None),
            sgsr: pipeline(device, &fsr_shader, "fs_sgsr", format, None),
            fsr_globals: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("fsr"),
                size: std::mem::size_of::<FsrGlobals>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            fsr_wanted: false,
            dlssg_wanted: false,
            dlssg_motion: pipeline(device, &single, "fs_dlssg_motion", wgpu::TextureFormat::Rg16Float, None),
            smaa: None,
            format,
            ao_settle: pipeline(device, &single, "fs_settle", AO_BLURRED_FORMAT, None),
            bounce_settle: pipeline(device, &single, "fs_settle", HDR_FORMAT, None),
            settle_last: std::cell::Cell::new(None),
            frame: std::cell::Cell::new(0),
            taa_next: std::cell::Cell::new(0),
            taa_valid: std::cell::Cell::new(false),
            targets: None,
        }
    }

    fn texture(
        device: &wgpu::Device,
        label: &str,
        (width, height): (u32, u32),
        format: wgpu::TextureFormat,
        samples: u32,
        usage: wgpu::TextureUsages,
    ) -> wgpu::Texture {
        device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d {
                width: width.max(1),
                height: height.max(1),
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: samples,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage,
            view_formats: &[],
        })
    }

    fn group(&self, device: &wgpu::Device, pipeline: &wgpu::RenderPipeline, views: &[(u32, &wgpu::TextureView)], with_globals: bool, with_sampler: bool) -> wgpu::BindGroup {
        let mut entries: Vec<wgpu::BindGroupEntry> = views
            .iter()
            .map(|(binding, view)| wgpu::BindGroupEntry {
                binding: *binding,
                resource: wgpu::BindingResource::TextureView(view),
            })
            .collect();
        if with_globals {
            entries.push(wgpu::BindGroupEntry {
                binding: 0,
                resource: self.globals.as_entire_binding(),
            });
        }
        if with_sampler {
            entries.push(wgpu::BindGroupEntry {
                binding: 5,
                resource: wgpu::BindingResource::Sampler(&self.sampler),
            });
        }
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("post"),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &entries,
        })
    }

    /// Makes the targets for `size`, unless they are made.
    fn ready(&mut self, device: &wgpu::Device, size: (u32, u32), output: (u32, u32)) {
        if self.targets.as_ref().is_some_and(|t| {
            t.size == size
                && t.output == output
                && t.fsr.is_some() == self.fsr_wanted
                && t.dlssg_motion.is_some() == self.dlssg_wanted
        }) {
            return;
        }
        let draw = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
        // Every texture kept, so the last size's are destroyed when these
        // take their place: in a browser a drop alone keeps their memory
        // (crate::gpu_free), and dynamic resolution makes them anew often.
        let held = std::cell::RefCell::new(crate::gpu_free::Held::default());
        let keep = |t: wgpu::Texture| held.borrow_mut().texture(t);
        let view = |t: wgpu::Texture| keep(t).create_view(&Default::default());
        let msaa = (self.samples > 1).then(|| {
            view(Self::texture(device, "scene msaa", size, HDR_FORMAT, self.samples, wgpu::TextureUsages::RENDER_ATTACHMENT))
        });
        let hdr = view(Self::texture(device, "scene", size, HDR_FORMAT, 1, draw));
        let depth_texture = keep(Self::texture(device, "scene depth", size, DEPTH_FORMAT, self.samples, draw));
        let depth_tex = depth_texture.clone();
        let depth = depth_texture.create_view(&Default::default());
        let depth_only = depth_texture.create_view(&wgpu::TextureViewDescriptor {
            aspect: wgpu::TextureAspect::DepthOnly,
            ..Default::default()
        });
        // The occlusion at half size.
        let half = (size.0.div_ceil(2), size.1.div_ceil(2));
        let ao = view(Self::texture(device, "ao", half, AO_FORMAT, 1, draw));
        let copied = draw | wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::COPY_DST;
        let blurred_texture = keep(Self::texture(device, "ao blurred", half, AO_BLURRED_FORMAT, 1, copied));
        let blurred = blurred_texture.create_view(&Default::default());
        let ao_fresh = view(Self::texture(device, "ao this frame", half, AO_BLURRED_FORMAT, 1, draw));
        let ao_kept_texture = keep(Self::texture(device, "ao settled before", half, AO_BLURRED_FORMAT, 1, copied));
        let ao_kept = ao_kept_texture.create_view(&Default::default());
        let ssr = view(Self::texture(device, "reflections", half, HDR_FORMAT, 1, draw));
        let mut bloom = Vec::new();
        let mut s = size;
        for _ in 0..BLOOM_STEPS {
            s = ((s.0 / 2).max(1), (s.1 / 2).max(1));
            bloom.push(view(Self::texture(device, "bloom", s, HDR_FORMAT, 1, draw)));
        }
        let (depth_single, depth_single_tex) = match self.depth_copy.as_ref() {
            Some(copy) => {
                let raw = keep(Self::texture(device, "scene depth (first sample)", size, SINGLE_DEPTH, 1, draw));
                let tex = raw.clone();
                let single = raw.create_view(&Default::default());
                let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("depth copy"),
                    layout: &copy.get_bind_group_layout(0),
                    entries: &[wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&depth_only),
                    }],
                });
                (Some((single, group)), Some(tex))
            }
            None => (None, None),
        };
        let read = depth_single.as_ref().map_or(&depth_only, |(v, _)| v);
        let ao_group = self.group(device, &self.ao, &[(1, read)], true, false);
        let blur_group = self.group(device, &self.ao_blur, &[(3, &ao)], true, true);
        let ssr_group = self.group(device, &self.ssr, &[(1, read), (2, &hdr)], true, false);
        let bloom_first = self.group(device, &self.bloom_first, &[(2, &hdr)], false, true);
        let bloom_down = (1..BLOOM_STEPS)
            .map(|i| self.group(device, &self.bloom_down, &[(4, &bloom[i - 1])], false, true))
            .collect();
        let bloom_up = (1..BLOOM_STEPS)
            .map(|i| self.group(device, &self.bloom_up, &[(4, &bloom[i])], false, true))
            .collect();
        let shafts = self.traced_shafts.clone().unwrap_or_else(|| self.blank.clone());
        let bounce_raw = view(Self::texture(device, "bounce", half, HDR_FORMAT, 1, draw));
        let bounce_texture = keep(Self::texture(device, "bounce blurred", half, HDR_FORMAT, 1, copied));
        let bounce = bounce_texture.create_view(&Default::default());
        let bounce_fresh = view(Self::texture(device, "bounce this frame", half, HDR_FORMAT, 1, draw));
        let bounce_kept_texture = keep(Self::texture(device, "bounce settled before", half, HDR_FORMAT, 1, copied));
        let bounce_kept = bounce_kept_texture.create_view(&Default::default());
        let bounce_group = self.group(device, &self.bounce, &[(1, read), (2, &hdr)], true, false);
        let bounce_blur_group = self.group(device, &self.bounce_blur, &[(1, read), (4, &bounce_raw)], true, false);
        let composite = self.group(device, &self.composite, &[(1, &depth_only), (2, &hdr), (3, &blurred), (6, &bloom[0]), (7, &shafts), (9, &ssr), (10, &bounce)], true, true);
        let motion = view(Self::texture(device, "motion", size, MOTION_FORMAT, 1, draw));
        let motion_depth = view(Self::texture(device, "motion depth", size, MOTION_DEPTH, 1, wgpu::TextureUsages::RENDER_ATTACHMENT));
        let ao_settle_group = self.group(device, &self.ao_settle, &[(1, read), (3, &ao_kept), (4, &ao_fresh), (8, &motion)], true, true);
        let bounce_settle_group = self.group(device, &self.bounce_settle, &[(1, read), (3, &bounce_kept), (4, &bounce_fresh), (8, &motion)], true, true);
        // At the screen's size: drawn smaller, the scene is rebuilt from the
        // frames' shifted samples at the screen's own sharpness, not
        // stretched.
        let history = [0, 1].map(|_| view(Self::texture(device, "taa", output, HDR_FORMAT, 1, draw)));
        let taa = [0, 1].map(|i| self.group(device, &self.taa, &[(1, &depth_only), (2, &hdr), (4, &history[1 - i]), (7, &shafts), (8, &motion)], true, true));
        let taa_bloom = [0, 1].map(|i| self.group(device, &self.bloom_first, &[(2, &history[i])], false, true));
        let taa_composite = [0, 1]
            .map(|i| self.group(device, &self.composite, &[(1, &depth_only), (2, &history[i]), (3, &blurred), (6, &bloom[0]), (7, &shafts), (9, &ssr), (10, &bounce)], true, true));
        let fsr = self.fsr_wanted.then(|| {
            let held = std::cell::RefCell::new(crate::gpu_free::Held::default());
            let view = |t: wgpu::Texture| held.borrow_mut().texture(t).create_view(&Default::default());
            let small = view(Self::texture(device, "fsr scene", size, FSR_FORMAT, 1, draw));
            let full = view(Self::texture(device, "fsr stretched", output, FSR_FORMAT, 1, draw));
            let composite = self.group(device, &self.composite_fsr, &[(1, &depth_only), (2, &hdr), (3, &blurred), (6, &bloom[0]), (7, &shafts), (9, &ssr), (10, &bounce)], true, true);
            let taa_composite = [0, 1].map(|i| {
                self.group(device, &self.composite_fsr, &[(1, &depth_only), (2, &history[i]), (3, &blurred), (6, &bloom[0]), (7, &shafts), (9, &ssr), (10, &bounce)], true, true)
            });
            let fsr_group = |pipeline: &wgpu::RenderPipeline, src: &wgpu::TextureView| {
                device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("fsr"),
                    layout: &pipeline.get_bind_group_layout(0),
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: self.fsr_globals.as_entire_binding(),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::TextureView(src),
                        },
                    ],
                })
            };
            let easu = fsr_group(&self.easu, &small);
            let rcas_full = fsr_group(&self.rcas, &full);
            let sgsr = fsr_group(&self.sgsr, &small);
            FsrTargets {
                _held: held.into_inner(),
                small,
                full,
                composite,
                taa_composite,
                easu,
                rcas_full,
                sgsr,
            }
        });
        let dlssg_motion = self.dlssg_wanted.then(|| {
            let raw = keep(Self::texture(device, "dlssg motion", size, wgpu::TextureFormat::Rg16Float, 1, draw));
            let tex = raw.clone();
            let v = raw.create_view(&Default::default());
            let group = self.group(device, &self.dlssg_motion, &[(1, read), (8, &motion)], true, false);
            (tex, v, group)
        });
        self.taa_valid.set(false);
        self.settle_last.set(None);
        self.targets = Some(Targets {
            _held: held.into_inner(),
            output,
            motion,
            motion_depth,
            taa,
            taa_bloom,
            taa_composite,
            history,
            bounce_raw,
            bounce,
            bounce_group,
            bounce_blur_group,
            ao_fresh,
            bounce_fresh,
            ao_settle_group,
            bounce_settle_group,
            settle_copies: [(blurred_texture, ao_kept_texture), (bounce_texture, bounce_kept_texture)],
            fsr,
            size,
            msaa,
            hdr,
            depth,
            depth_tex,
            depth_single,
            depth_single_tex,
            dlssg_motion,
            ao_group,
            ao,
            blur_group,
            blurred,
            ssr,
            ssr_group,
            bloom,
            bloom_first,
            bloom_down,
            bloom_up,
            composite,
        });
    }

    /// Shows the light shafts from `traced` (the ray-traced ones), or works
    /// them out on screen with none.
    pub fn set_traced_shafts(&mut self, traced: Option<&wgpu::TextureView>) {
        self.traced_shafts = traced.cloned();
        // Made again with them at the next frame.
        self.targets = None;
    }

    /// Where to draw the scene at `size`, on a screen `output` big: the
    /// colour, what it resolves into, and the depth.
    pub fn scene(&mut self, device: &wgpu::Device, size: (u32, u32), output: (u32, u32)) -> (&wgpu::TextureView, Option<&wgpu::TextureView>, &wgpu::TextureView) {
        self.ready(device, size, output);
        let t = self.targets.as_ref().unwrap();
        match &t.msaa {
            Some(msaa) => (msaa, Some(&t.hdr), &t.depth),
            None => (&t.hdr, None, &t.depth),
        }
    }

    /// Where the moving models' motion is drawn, and its depth, for
    /// temporal anti-aliasing (made with the scene's targets).
    pub fn motion(&self) -> Option<(&wgpu::TextureView, &wgpu::TextureView)> {
        self.targets.as_ref().map(|t| (&t.motion, &t.motion_depth))
    }

    /// Single-sample scene depth and combined UV-space motion vector textures for DLSS-G.
    pub fn dlssg_targets(&self) -> Option<(&wgpu::Texture, &wgpu::Texture, (u32, u32))> {
        let t = self.targets.as_ref()?;
        let (mvec, _, _) = t.dlssg_motion.as_ref()?;
        let depth = t.depth_single_tex.as_ref().unwrap_or(&t.depth_tex);
        Some((depth, mvec, t.size))
    }

    /// Makes SMAA's pictures for a screen of `size` when `on`, else lets
    /// them go.
    pub fn smaa(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, on: bool, size: (u32, u32)) {
        if !on {
            self.smaa = None;
            return;
        }
        let format = self.format;
        self.smaa.get_or_insert_with(|| crate::smaa::Smaa::new(device, queue, format)).ready(device, queue, size);
    }

    /// Finishes the frame onto `target`: occlusion and bloom when on, and
    /// tone mapped unless the original look is showing.
    pub fn finish(
        &self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        proj: Mat4,
        showing: Option<crate::graphics::Enhanced>,
        sun: Option<([f32; 3], [f32; 3])>,
        cinematic: Option<(f32, Mat4)>,
        screen: (u32, u32),
        taa: Option<Taa>,
        rain: Option<([f32; 4], [f32; 3])>,
        screen_fx: Screen,
        mut timer: Option<&mut crate::gpu_time::GpuTimer>,
        dlssg_motion: Option<Taa>,
    ) {
        let Some(t) = &self.targets else { return };
        let motion_info = taa.or(dlssg_motion);
        // With SMAA the finished picture goes to its own, then onto the
        // screen through its passes.
        let smaa = self.smaa.as_ref().filter(|_| showing.is_some_and(|e| e.smaa)).and_then(|s| Some((s, s.input()?)));
        let screen_target = target;
        let target = smaa.map_or(target, |s| s.1);
        if taa.is_none_or(|a| a.fresh) {
            self.taa_valid.set(false);
        }
        let (w, h) = (t.size.0 as f32, t.size.1 as f32);
        let ao = showing.is_some_and(|e| e.ao);
        let bloom = showing.is_some_and(|e| e.bloom);
        let contact = showing.map_or(0.0, |e| if e.contact { screen_fx.contact } else { 0.0 });
        let wet = showing.map_or(0.0, |e| if e.ssr && !e.raytracing { screen_fx.wet } else { 0.0 });
        let bounce = showing.is_some_and(|e| e.bounce);
        // The occlusion and the bounce settled over the frames, a part
        // worked out each (fs_settle); the last frame's view to find
        // where each surface was, when it was settled too.
        // Only with the temporal anti-aliasing: its motion finds where a
        // moving rider was (by the camera's move alone it would not be
        // found, and its shading would flicker from part to part), and it
        // evens out what little of the parts still shows.
        let settle = showing.is_some_and(|e| e.settle) && taa.is_some() && (ao || contact > 0.0 || bounce);
        let frame = self.frame.get().wrapping_add(1);
        self.frame.set(frame);
        let before = if settle { self.settle_last.get() } else { None };
        self.settle_last.set(settle.then_some(proj * screen_fx.view));
        let bold = showing.is_some_and(|e| e.look == crate::graphics::Look::Bold);
        // FSR in place of the plain stretch (and of temporal anti-aliasing's
        // own sharpening): only drawn smaller than the screen, or temporally
        // anti-aliased; supersampled, the plain shrink.
        // SGSR in place of FSR 1's two passes: drawn smaller, without
        // temporal anti-aliasing (which rebuilds at the screen's size).
        let sgsr = showing.is_some_and(|e| e.sgsr) && taa.is_none() && t.size != screen && t.size.0 <= t.output.0;
        let fsr = t.fsr.as_ref().filter(|_| (sgsr || showing.is_some_and(|e| e.fsr)) && t.size.0 <= t.output.0 && (taa.is_some() || t.size != screen));
        let sgsr = sgsr && fsr.is_some();
        let to_view = |v: glam::Vec3| (screen_fx.view * v.extend(0.0)).truncate().normalize_or_zero();
        let globals = PostGlobals {
            inv_proj: proj.inverse().to_cols_array_2d(),
            size: [w, h, 1.0 / w, 1.0 / h],
            // z: 1 the neutral tone curve, 2 the film-like one (only on the
            // free graphics' own tracks: the original's art keeps its own
            // colours, even with the Free Pack filling in beside it).
            flags: [
                ao as u32 as f32,
                bloom as u32 as f32,
                match showing {
                    Some(e) if e.filmic && crate::freepack::free_art() => 2.0,
                    Some(_) => 1.0,
                    None => 0.0,
                },
                showing.map_or(0.0, |e| e.look.index()),
            ],
            // A 3 ft reach, its strength, the bloom's, and how many pixels a foot
            // spans 1 ft away.
            // Enhanced+'s bloom is softer than the bold look's: a glow
            // round the sun and bright sky, not a haze over everything.
            params: [
                3.0,
                if bold { 2.2 } else { 1.5 },
                if bold { 0.9 } else if showing.is_some_and(|e| e.nextgen) { 0.35 } else { 0.6 },
                proj.y_axis.y * 0.5 * h,
            ],
            sun: sun.filter(|_| showing.is_some_and(|e| e.shafts)).map_or([0.0; 4], |(s, _)| {
                let k = if showing.is_some_and(|e| e.nextgen) { NEXTGEN_SHAFTS } else { 1.0 };
                [s[0], s[1], s[2] * k, 0.0]
            }),
            sun_colour: match sun {
                _ if self.traced_shafts.is_some() => [self.shaft_colour[0], self.shaft_colour[1], self.shaft_colour[2], 0.0],
                Some((_, c)) => [c[0], c[1], c[2], 0.0],
                None => [0.0; 4],
            },
            reproject: cinematic.map_or(Mat4::IDENTITY, |c| c.1).to_cols_array_2d(),
            cinematic: cinematic.map_or([0.0; 4], |(focus, _)| [focus, 0.006 * h, 0.5, 1.0]),
            scaled: [
                // FSR without temporal anti-aliasing finishes the scene at its own
                // size (EASU stretches it after).
                (t.size != screen && !(fsr.is_some() && taa.is_none())) as u32 as f32,
                if self.traced_shafts.is_some() && showing.is_some_and(|e| e.shafts) { self.shaft_strength } else { 0.0 },
                // How many of the scene's pixels across one of the screen's
                // (above 1 when supersampled).
                t.size.0 as f32 / t.output.0.max(1) as f32,
                fsr.is_some() as u32 as f32,
            ],
            taa_inverse: motion_info.map_or(Mat4::IDENTITY, |a| a.inverse).to_cols_array_2d(),
            taa_before: motion_info.map_or(Mat4::IDENTITY, |a| a.before).to_cols_array_2d(),
            taa_camera: motion_info.map_or([0.0; 4], |a| a.camera.extend(1.0).into()),
            rain: rain.map_or([0.0; 4], |r| r.0),
            rain_colour: rain.map_or([0.0; 4], |r| [r.1[0], r.1[1], r.1[2], 0.0]),
            taa_out: {
                let (w, h) = (t.output.0.max(1) as f32, t.output.1.max(1) as f32);
                [w, h, 1.0 / w, 1.0 / h]
            },
            taa: [self.taa_valid.get() as u32 as f32, if taa.is_some() && fsr.is_none() { TAA_SHARPEN } else { 0.0 }, taa.map_or(0.0, |a| a.shift[0]), taa.map_or(0.0, |a| a.shift[1])],
            proj: proj.to_cols_array_2d(),
            view_sun: to_view(screen_fx.to_sun).extend(contact).into(),
            view_up: to_view(glam::Vec3::Y).extend(wet).into(),
            // w: FSR 2's temporal rebuild in place of the plain one (fs_taa).
            extra: [showing.is_some_and(|e| e.gtao) as u32 as f32, match showing {
                Some(e) if bounce && e.nextgen => BOUNCE_STRENGTH * NEXTGEN_BOUNCE,
                _ if bounce => BOUNCE_STRENGTH,
                _ => 0.0,
            }, BOUNCE_REACH, (fsr.is_some() && taa.is_some()) as u32 as f32],
            modern: [
                showing.is_some_and(|e| e.deband) as u32 as f32,
                taa.is_some() as u32 as f32,
                (frame % 60) as f32,
                match (settle, before) {
                    (false, _) => 0.0,
                    (true, None) => 1.0,
                    (true, Some(_)) => 2.0,
                },
            ],
            settle_before: (before.unwrap_or(Mat4::IDENTITY) * screen_fx.view.inverse()).to_cols_array_2d(),
            heat: screen_fx.heat,
            // z, the goggles' edge, goes with the Helmet Cam either way.
            heat_info: if showing.is_some_and(|e| e.heat) { screen_fx.heat_info } else { [0.0, 0.0, screen_fx.heat_info[2], 0.0] },
            heat_way: screen_fx.heat_way,
        };
        queue.write_buffer(&self.globals, 0, bytemuck::bytes_of(&globals));
        if fsr.is_some() {
            let (w, h) = (t.size.0.max(1) as f32, t.size.1.max(1) as f32);
            let (ow, oh) = (t.output.0.max(1) as f32, t.output.1.max(1) as f32);
            let stops = if taa.is_some() { FSR_TAA_SHARPNESS_STOPS } else { FSR_SHARPNESS_STOPS };
            let numbers = FsrGlobals {
                input: [w, h, 1.0 / w, 1.0 / h],
                output: [ow, oh, 1.0 / ow, 1.0 / oh],
                sharp: [(-stops).exp2(), 0.0, 0.0, 0.0],
            };
            queue.write_buffer(&self.fsr_globals, 0, bytemuck::bytes_of(&numbers));
        }
        let mut mark = |encoder: &mut wgpu::CommandEncoder, label: &'static str| {
            if let Some(t) = timer.as_mut() {
                t.mark(encoder, label);
            }
        };
        let pass = |encoder: &mut wgpu::CommandEncoder, target: &wgpu::TextureView, load: bool, pipeline: &wgpu::RenderPipeline, group: &wgpu::BindGroup| {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("post"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: if load { wgpu::LoadOp::Load } else { wgpu::LoadOp::Clear(wgpu::Color::BLACK) },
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
        // Blended with the frames before, before the rest reads it.
        let (bloom_first, composite, fsr_composite) = match taa {
            Some(_) => {
                let i = self.taa_next.get();
                pass(encoder, &t.history[i], false, &self.taa, &t.taa[i]);
                mark(encoder, "post: taa");
                self.taa_next.set(1 - i);
                self.taa_valid.set(true);
                (&t.taa_bloom[i], &t.taa_composite[i], fsr.map(|f| &f.taa_composite[i]))
            }
            None => (&t.bloom_first, &t.composite, fsr.map(|f| &f.composite)),
        };
        if let (Some((single, group)), Some(copy), true) = (&t.depth_single, &self.depth_copy, wet > 0.0 || ao || contact > 0.0 || bounce || (self.dlssg_wanted && dlssg_motion.is_some())) {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("depth copy"),
                color_attachments: &[],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: single,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(copy);
            pass.set_bind_group(0, group, &[]);
            pass.draw(0..3, 0..1);
        }
        if wet > 0.0 {
            pass(encoder, &t.ssr, false, &self.ssr, &t.ssr_group);
            mark(encoder, "post: reflections");
        }
        // Settled: blurred into this frame's, settled with the last
        // frame's into the one the last step reads, and that kept for the
        // next frame.
        let keep = |encoder: &mut wgpu::CommandEncoder, (from, to): &(wgpu::Texture, wgpu::Texture)| {
            encoder.copy_texture_to_texture(from.as_image_copy(), to.as_image_copy(), from.size());
        };
        if ao || contact > 0.0 {
            pass(encoder, &t.ao, false, &self.ao, &t.ao_group);
            if settle {
                pass(encoder, &t.ao_fresh, false, &self.ao_blur, &t.blur_group);
                pass(encoder, &t.blurred, false, &self.ao_settle, &t.ao_settle_group);
                keep(encoder, &t.settle_copies[0]);
            } else {
                pass(encoder, &t.blurred, false, &self.ao_blur, &t.blur_group);
            }
            mark(encoder, "post: ao");
        }
        if bounce {
            pass(encoder, &t.bounce_raw, false, &self.bounce, &t.bounce_group);
            if settle {
                pass(encoder, &t.bounce_fresh, false, &self.bounce_blur, &t.bounce_blur_group);
                pass(encoder, &t.bounce, false, &self.bounce_settle, &t.bounce_settle_group);
                keep(encoder, &t.settle_copies[1]);
            } else {
                pass(encoder, &t.bounce, false, &self.bounce_blur, &t.bounce_blur_group);
            }
            mark(encoder, "post: bounce");
        }
        if bloom {
            pass(encoder, &t.bloom[0], false, &self.bloom_first, bloom_first);
            for i in 1..BLOOM_STEPS {
                pass(encoder, &t.bloom[i], false, &self.bloom_down, &t.bloom_down[i - 1]);
            }
            for i in (1..BLOOM_STEPS).rev() {
                pass(encoder, &t.bloom[i - 1], true, &self.bloom_up, &t.bloom_up[i - 1]);
            }
        }
        mark(encoder, "post: bloom");
        match (fsr, fsr_composite) {
            (Some(f), Some(group)) => {
                if taa.is_some() {
                    // Rebuilt at the screen's size already: finished there,
                    // then only sharpened.
                    pass(encoder, &f.full, false, &self.composite_fsr, group);
                } else if sgsr {
                    pass(encoder, &f.small, false, &self.composite_fsr, group);
                } else {
                    pass(encoder, &f.small, false, &self.composite_fsr, group);
                    pass(encoder, &f.full, false, &self.easu, &f.easu);
                }
                mark(encoder, "post: composite");
                if sgsr {
                    pass(encoder, target, false, &self.sgsr, &f.sgsr);
                    mark(encoder, "post: sgsr");
                } else {
                    pass(encoder, target, false, &self.rcas, &f.rcas_full);
                    mark(encoder, "post: fsr");
                }
            }
            _ => {
                pass(encoder, target, false, &self.composite, composite);
                mark(encoder, "post: composite");
            }
        }
        if let Some((s, _)) = smaa {
            s.apply(encoder, screen_target);
            mark(encoder, "post: smaa");
        }
        if let (Some((_, view, group)), Some(_)) = (&t.dlssg_motion, dlssg_motion) {
            pass(encoder, view, false, &self.dlssg_motion, group);
            mark(encoder, "post: dlssg motion");
        }
    }
}
