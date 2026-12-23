//! The Bike & Rider page's turning bike and rider (`0x44fe50`): the menu
//! models (`uihonda.mcf` and the like, `UIRider.mcf`) in the player's
//! paint, outfit and number, drawn into the window at 91,108 to 543,328
//! of the 640×480 screen. The camera stands 15 ft out, 1 ft up, looking at
//! 3 ft above the models with a 50° view.

use crate::objects::{ObjectMesh, ObjectRenderer, PLATE};
use crate::renderer::{from_game, Globals, DEPTH_FORMAT};
use crate::roster::Ride;
use bytemuck::Zeroable;
use glam::{Mat4, Vec3};
use mm2_formats::{rs2, scn};
use wgpu::util::DeviceExt;

/// The window on the 640×480 screen.
pub const VIEWPORT: [f32; 4] = [91.0, 108.0, 452.0, 220.0];
const EYE: Vec3 = Vec3::new(0.0, 1.0, 15.0);
const TARGET: Vec3 = Vec3::new(0.0, 3.0, 0.0);
const FOV: f32 = 50.0;
/// How fast it turns by itself, radians a second: π/8 (0x44fae0).
const TURN: f32 = std::f32::consts::FRAC_PI_8;
/// Dragged with the pointer: radians a pixel across (π/200), and feet the
/// eye rises a pixel down, between 1 and 10 ft (0x44fae0).
const DRAG_TURN: f32 = std::f32::consts::PI / 200.0;
const DRAG_RISE: f32 = 0.1;
/// A monster truck, 20 ft long, beside a bike's 7.
const TRUCK_SIZE: f32 = 0.45;

pub struct Preview {
    ride: Ride,
    /// The window on the 640×480 screen.
    pub window: [f32; 4],
    objects: ObjectRenderer,
    /// A monster truck in the bike's place: how high its body stands.
    truck: Option<f32>,
    globals: wgpu::Buffer,
    depth: Option<(wgpu::TextureView, u32, u32)>,
    /// The depth view's texture, destroyed when it is made anew or the
    /// preview goes (see [`crate::gpu_free`]).
    depth_texture: Option<wgpu::Texture>,
    angle: f32,
    /// Where the eye stands (before the turn), as the pointer drags it.
    eye: Vec3,
    /// Waiting (WaitR), or playing one of the idles since a time.
    idle: Option<f32>,
    seed: u32,
}

/// The rider's idles on the menu pages (0x450910, 0x4dbac0, 0x4fd5f0):
/// waiting, each frame has a 1 in 200 chance of one of these, picked
/// evenly; when it has played, the bike and rider go back to waiting.
const IDLES: [&str; 3] = ["LookLeftR", "LookRightR", "StretchR"];

impl Drop for Preview {
    /// A new preview is made for every bike, colour and outfit picked: in
    /// a browser its GPU memory goes now, not when the page's garbage
    /// collector runs (the models' own go with [`ObjectRenderer`]).
    fn drop(&mut self) {
        self.globals.destroy();
        if let Some(t) = &self.depth_texture {
            t.destroy();
        }
    }
}

impl Preview {
    /// Builds the models for `ride` from `RES/BIKE.RES`.
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        bike_res: &rs2::Archive,
        ride: &Ride,
        format: wgpu::TextureFormat,
    ) -> Option<Preview> {
        let place = |model: &str, motion: &str| scn::Animation {
            model: model.to_string(),
            offset: [0.0; 3],
            look: [0.0, 0.0, 1.0],
            up: [0.0, 1.0, 0.0],
            scale: [1.0; 3],
            motion: Some(motion.to_string()),
            lighting: Default::default(),
        };
        // The free pack's outfits go on its own rider.
        let rider = crate::freepack::outfit_model(&ride.outfit).map_or("UIRider.mcf".to_string(), |m| format!("ui{m}"));
        // A monster truck turns alone, with no rider by it.
        let truck: Vec<scn::Placement> = (ride.bike.truck.iter())
            .map(|t| scn::Placement {
                model: t.clone(),
                position: [0.0; 3],
                look: [0.0, 0.0, 1.0],
                up: [0.0, 1.0, 0.0],
                scale: [1.0; 3],
                lighting: Default::default(),
            })
            .collect();
        let (animations, skins) = if truck.is_empty() {
            (
                vec![place(&ride.bike.ui_model, "WaitB"), place(&rider, "WaitR")],
                vec![Some(format!("{PLATE}{}:{}", ride.plate, ride.bike.texture)), Some(ride.outfit.clone())],
            )
        } else {
            (Vec::new(), Vec::new())
        };
        let archives = std::slice::from_ref(bike_res);
        let textures = [("BIKE.RES", bike_res.clone())];
        let mesh = ObjectMesh::build(
            &[],
            (0..0, &[]),
            &[],
            &truck,
            &animations,
            &skins,
            archives,
            &textures,
            crate::hires::pack(),
        );
        let globals = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("preview globals"),
            contents: bytemuck::bytes_of(&Globals::zeroed()),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let objects = ObjectRenderer::new(device, queue, &mesh, &globals, format, DEPTH_FORMAT, 1, None)?;
        Some(Preview {
            window: VIEWPORT,
            ride: ride.clone(),
            truck: ride.bike.truck.as_deref().map(crate::mtm_trucks::lift),
            objects,
            globals,
            depth: None,
            depth_texture: None,
            angle: 0.0,
            eye: EYE,
            idle: None,
            seed: 0x1234_5678,
        })
    }

    fn rand(&mut self) -> u32 {
        // The C library's rand(), as the game calls it.
        self.seed = self.seed.wrapping_mul(214_013).wrapping_add(2_531_011);
        (self.seed >> 16) & 0x7fff
    }

    fn idle_step(&mut self, time: f32) {
        match self.idle {
            None => {
                if self.rand() % 200 == 1 {
                    let pick = IDLES[(self.rand() % 3) as usize];
                    self.objects.set_motion(1, pick, time);
                    self.idle = Some(time);
                }
            }
            Some(_) if self.objects.motion_done(1, time) => {
                self.objects.set_motion(0, "WaitB", time);
                self.objects.set_motion(1, "WaitR", time);
                self.idle = None;
            }
            Some(_) => {}
        }
    }

    /// Dragged `dx`, `dy` pixels of the 640×480 screen: the turn follows
    /// the pointer across, and the eye rises with it down, staying as far
    /// from what it looks at (0x44fae0).
    pub fn drag(&mut self, dx: f32, dy: f32) {
        self.angle += dx * DRAG_TURN;
        let mut eye = self.eye;
        eye.y = (eye.y + dy * DRAG_RISE).clamp(1.0, 10.0);
        let reach = (EYE - TARGET).length();
        self.eye = TARGET + (eye - TARGET).normalize_or(EYE - TARGET) * reach;
    }

    pub fn ride(&self) -> &Ride {
        &self.ride
    }

    /// Draws over `target` (`size` pixels, the menus letterboxed in it).
    #[allow(clippy::too_many_arguments)]
    pub fn render(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        target: &wgpu::TextureView,
        size: (u32, u32),
        time: f32,
        dt: f32,
        turning: bool,
    ) -> wgpu::CommandBuffer {
        let (width, height) = size;
        if self
            .depth
            .as_ref()
            .is_none_or(|d| (d.1, d.2) != (width, height))
        {
            let depth = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("preview depth"),
                size: wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: DEPTH_FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
            });
            self.depth = Some((depth.create_view(&Default::default()), width, height));
            if let Some(old) = self.depth_texture.replace(depth) {
                old.destroy();
            }
        }
        if turning {
            self.angle += TURN * dt;
        }
        if self.truck.is_none() {
            self.idle_step(time);
        }
        let turn = Mat4::from_rotation_y(self.angle);
        if let Some(lift) = self.truck {
            // Small enough for the window.
            let size = Mat4::from_scale(Vec3::splat(TRUCK_SIZE));
            self.objects.set_place(0, turn * size * Mat4::from_translation(Vec3::Y * lift));
        } else {
            self.objects.set_place(0, turn);
            self.objects.set_place(1, turn);
        }

        // The window in pixels, as the sprites letterbox the screen.
        let scale = (width as f32 / 640.0).min(height as f32 / 480.0);
        let (ox, oy) = (
            (width as f32 - 640.0 * scale) / 2.0,
            (height as f32 - 480.0 * scale) / 2.0,
        );
        let [x, y, w, h] = self.window.map(|v| v * scale);
        let aspect = w / h;
        // The view's 50° spans the window's width.
        let fovy = 2.0 * ((FOV.to_radians() / 2.0).tan() / aspect).atan();
        let proj = Mat4::perspective_rh(fovy, aspect, 0.5, 200.0);
        let (eye, target_at) = (from_game(self.eye), from_game(TARGET));
        let view = Mat4::look_at_rh(eye, target_at, Vec3::Y);
        let globals = Globals {
            view_proj: (proj * view).to_cols_array_2d(),
            camera: eye.extend(1.0).into(),
            grid: [0.0; 4],
            // No fog in the menus' view.
            fog: [0.0; 4],
            fog_range: [1e6, 2e6, crate::objects::TREE_FAR, crate::objects::TREE_BAND],
            ambient: crate::renderer::SceneLights::default().globals().0,
            sun: crate::renderer::SceneLights::default().globals().1,
            to_sun: crate::renderer::SceneLights::default().globals().2,
            shadow_view: Mat4::IDENTITY.to_cols_array_2d(),
            shadow_on: [0.0, 0.0, 1e9, 0.0],
        };
        queue.write_buffer(&self.globals, 0, bytemuck::bytes_of(&globals));
        self.objects.update(queue, time);

        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("preview"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.depth.as_ref().unwrap().0,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Discard,
                    }),
                    stencil_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(0),
                        store: wgpu::StoreOp::Discard,
                    }),
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_viewport(ox + x, oy + y, w, h, 0.0, 1.0);
            pass.set_scissor_rect(
                (ox + x) as u32,
                (oy + y) as u32,
                (w as u32).min(width),
                (h as u32).min(height),
            );
            self.objects.draw(&mut pass);
        }
        encoder.finish()
    }
}
