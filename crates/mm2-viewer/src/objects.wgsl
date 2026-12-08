struct Globals {
    view_proj: mat4x4<f32>,
    camera: vec4<f32>,
    grid: vec4<f32>,
    // The fog's colour, and its start and end in x and y.
    fog: vec4<f32>,
    fog_range: vec4<f32>,
    // The scene's ambient and sun colours (0..1 of the game's 0..255) and
    // the way to the sun.
    ambient: vec4<f32>,
    sun: vec4<f32>,
    to_sun: vec4<f32>,
    shadow_view: mat4x4<f32>,
    // How far the eco-system's billboards reach, ft (z).
    shadow_on: vec4<f32>,
};

// The game's vertex light (0x4a0e40): ambient plus the sun's colour times
// how squarely the vertex faces it, clamped; as linear light, since it
// scales the texture's sRGB values.
fn scene_light(facing: f32) -> vec3<f32> {
    let c = min(globals.ambient.rgb + globals.sun.rgb * max(facing, 0.0), vec3<f32>(1.0));
    return pow(c, vec3<f32>(2.2));
}

@group(0) @binding(0) var<uniform> globals: Globals;
// Transforms for the parts of animated models; 0 is the identity. A
// texture of four texels (columns) per node, not a storage buffer, since
// older graphics cards' OpenGL has no storage buffers in vertex shaders.
@group(0) @binding(1) var nodes: texture_2d<f32>;

// Node `n`'s transform, from row-wrapped texels (NODE_ROW texels a row).
const NODE_ROW: u32 = 1024u;
fn node_matrix(n: u32) -> mat4x4<f32> {
    let i = n * 4u;
    let at = vec2<i32>(i32(i % NODE_ROW), i32(i / NODE_ROW));
    return mat4x4<f32>(
        textureLoad(nodes, at, 0),
        textureLoad(nodes, at + vec2<i32>(1, 0), 0),
        textureLoad(nodes, at + vec2<i32>(2, 0), 0),
        textureLoad(nodes, at + vec2<i32>(3, 0), 0),
    );
}
@group(1) @binding(0) var tex: texture_2d<f32>;
@group(1) @binding(1) var tex_sampler: sampler;

struct VertexOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) normal: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) color: vec4<f32>,
    @location(3) world: vec3<f32>,
    // 1 for a see-through model (a ghost race's ghost).
    @location(4) @interpolate(flat) ghost: f32,
    // The vertex's light.
    @location(5) light: vec3<f32>,
    // How it is lit: UNLIT, PLANT or neither.
    @location(6) @interpolate(flat) mode: u32,
    // 1 for a part of a moving model (a bike or a rider, a gate, ...).
    @location(7) @interpolate(flat) moving: f32,
    // Where on the model at rest, and how dirty the model is, 0 to 1.
    @location(8) rest: vec3<f32>,
    @location(9) @interpolate(flat) mud: f32,
    // Which way it faces on the model at rest.
    @location(10) rest_normal: vec3<f32>,
    // The enhanced drawing's: a plant's height above its foot, ft.
    @location(11) plant_up: f32,
    // The enhanced drawing's dirt built up on a bike or rider (grime.rs):
    // the film of dust, the spatter from others' roost, the scuffs from
    // going down (0 to 1), and its colour packed, 5 bits each of r, g, b.
    @location(12) @interpolate(flat) coat: vec4<f32>,
};

// How a vertex is lit, from the top bits of its node (objects.rs).
const UNLIT: u32 = 2u;
const PLANT: u32 = 1u;

fn vertex_light(mode: u32, normal: vec3<f32>) -> vec3<f32> {
    if (mode >= UNLIT) {
        return vec3<f32>(1.0);
    }
    let n = normalize(normal);
    if (mode == PLANT) {
        // A plant: lit with the sun level, and only ambient underneath
        // (0x4577d0, -0.95 at 0x55763c).
        if (n.y <= -0.95) {
            return scene_light(0.0);
        }
        let level = normalize(vec3<f32>(globals.to_sun.x, 0.0, globals.to_sun.z) + vec3<f32>(1e-6, 0.0, 0.0));
        return scene_light(dot(n, level));
    }
    return scene_light(dot(n, globals.to_sun.xyz));
}

// The eco-system's trees give way to their billboards at fog_range.z, ft,
// over a dithered band fog_range.w deep (objects.rs TreeBand), and the
// billboards reach shadow_on.z.

// Where a far tree's billboard corner is: its quad turned round the
// upright to face the camera, from the corner as stored facing along z
// (`position`) and its offset from the foot (`off`).
fn billboard(position: vec3<f32>, off: vec2<f32>) -> vec3<f32> {
    let foot = position - vec3<f32>(off.x, off.y, 0.0);
    let f = billboard_facing(foot);
    return foot + vec3<f32>(f.z, 0.0, -f.x) * off.x + vec3<f32>(0.0, off.y, 0.0);
}

// The level way from a billboard's foot to the camera.
fn billboard_facing(foot: vec3<f32>) -> vec3<f32> {
    let to = globals.camera.xyz - foot;
    return normalize(vec3<f32>(to.x, 0.0, to.z) + vec3<f32>(1e-4, 0.0, 0.0));
}

// The sun on a far tree's billboard: it stands in the middle of the tree
// the rays see, so they find its own leaves round it; the leaves the
// billboard stands for are the outer ones, mostly lit.
fn billboard_sun(sun: f32) -> f32 {
    return select(sun, mix(sun, 1.0, 0.6), surface.z > 1.5);
}

// Whether a fragment of a tree, at `world` on screen pixel `pixel`, is
// left to its other look: the full tree past the band, the billboard
// short of it, each by a dither through it.
fn tree_hidden(world: vec3<f32>, pixel: vec2<f32>) -> bool {
    let kind = surface.z;
    if (kind < 0.5) {
        return false;
    }
    let dither = fract(52.9829189 * fract(dot(floor(pixel), vec2<f32>(0.06711056, 0.00583715)))) - 0.5;
    let edge = globals.fog_range.z + dither * globals.fog_range.w;
    let d = length(world - globals.camera.xyz);
    if (kind < 1.5) {
        return d > edge;
    }
    return d < edge || d > globals.shadow_on.z;
}

@vertex
fn vs_main(
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) color: vec4<f32>,
    @location(4) node: u32,
) -> VertexOut {
    return game_vertex(position, normal, uv, color, node);
}

// A part's mark of 2 leaves it out of the camera's picture; 0.5 keeps it
// alone in it (the Real helmet cam's own gloves), without its corners in
// the triangles joining it to the rest (objects.rs JOIN), the rest then
// 3. The Real helmet cam's own arms (objects.rs OWN) show only then.
fn left_out(node: u32, mark: f32) -> bool {
    let kept = abs(mark - 0.5) < 0.1;
    if ((node & 0x10000000u) != 0u) {
        return !(kept || abs(mark - 3.0) < 0.1);
    }
    return mark > 1.5 || ((node & 0x20000000u) != 0u && kept);
}

fn game_vertex(position: vec3<f32>, normal: vec3<f32>, uv: vec2<f32>, color: vec4<f32>, node: u32) -> VertexOut {
    let m = node_matrix(node & 0x0fffffffu);
    var world = (m * vec4<f32>(position, 1.0)).xyz;
    var n = (m * vec4<f32>(normal, 0.0)).xyz;
    if (surface.z > 1.5) {
        // A far tree's billboard, lit as its leaves would be: much as
        // facing the sun, a little toward the eye.
        world = billboard(position, normal.xy);
        let level = normalize(vec3<f32>(globals.to_sun.x, 0.0, globals.to_sun.z) + vec3<f32>(1e-6, 0.0, 0.0));
        n = normalize(level + billboard_facing(world) * 0.5 + vec3<f32>(0.0, 0.3, 0.0));
    }
    var out: VertexOut;
    out.clip = globals.view_proj * vec4<f32>(world, 1.0);
    out.normal = n;
    out.uv = uv;
    out.color = color;
    out.world = world;
    out.ghost = select(m[0][3], 0.0, m[0][3] > 1.5);
    // 2: left out of the camera's picture (behind the near plane).
    if (left_out(node, m[0][3])) {
        out.clip = vec4<f32>(0.0, 0.0, -1.0, 1.0);
    }
    out.light = vertex_light(node >> 30u, out.normal);
    out.mode = node >> 30u;
    // The enhanced drawing's dressing hangs on a node too, but is still.
    out.moving = select(0.0, 1.0, (node & 0x0fffffffu) != 0u && m[2][3] < 0.5);
    out.rest = position;
    out.rest_normal = normal;
    out.mud = m[1][3];
    out.coat = vec4<f32>(0.0);
    out.plant_up = 0.0;
    return out;
}

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let texel = textureSample(tex, tex_sampler, in.uv) * in.color;
    if (texel.a < 0.5 || tree_hidden(in.world, in.clip.xy)) {
        discard;
    }
    // A ghost shows the scene through every other pixel.
    if (in.ghost > 0.5 && ((u32(in.clip.x) + u32(in.clip.y)) & 1u) == 0u) {
        discard;
    }
    let light = in.light;
    let sky = globals.fog.rgb;
    let dist = length(in.world - globals.camera.xyz);
    let range = max(globals.fog_range.y - globals.fog_range.x, 1.0);
    let fog = clamp((dist - globals.fog_range.x) / range, 0.0, 1.0);
    return vec4<f32>(mix(texel.rgb * light, sky, fog), 1.0);
}

// The player's shadow (ProjectedShadow, 0x4defa0): the casters drawn
// from the sun into its mask, as seen along the light.
struct Shadow {
    view_proj: mat4x4<f32>,
};
@group(2) @binding(0) var<uniform> shadow: Shadow;

struct CasterOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) world: vec3<f32>,
};

@vertex
fn vs_caster(
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) color: vec4<f32>,
    @location(4) node: u32,
) -> CasterOut {
    let m = node_matrix(node & 0x0fffffffu);
    var world = (m * vec4<f32>(position, 1.0)).xyz;
    if (surface.z > 1.5) {
        world = billboard(position, normal.xy);
    }
    var out: CasterOut;
    out.clip = shadow.view_proj * vec4<f32>(world, 1.0);
    out.uv = uv;
    out.color = color;
    out.world = world;
    return out;
}

@fragment
fn fs_caster(in: CasterOut) -> @location(0) vec4<f32> {
    let texel = textureSample(tex, tex_sampler, in.uv) * in.color;
    if (texel.a < 0.5) {
        discard;
    }
    return vec4<f32>(1.0);
}

// The sun's depth in each shadow cascade, for the enhanced drawing:
// cut-out texels (leaves, fences) cast no shadow.
@fragment
fn fs_depth(in: CasterOut) {
    let texel = textureSample(tex, tex_sampler, in.uv) * in.color;
    if (texel.a < 0.5 || tree_hidden(in.world, in.clip.xy)) {
        discard;
    }
}

// The moving models' motion on screen, for temporal anti-aliasing
// (post.rs): where each of their pixels was a frame ago, in pixels from
// where it is, and how far it is from the camera.
struct MotionViews {
    now: mat4x4<f32>,
    before: mat4x4<f32>,
    camera: vec4<f32>,
    size: vec4<f32>,
};
@group(2) @binding(1) var<uniform> motion_views: MotionViews;
@group(2) @binding(2) var<storage, read> nodes_before: array<mat4x4<f32>>;

struct MotionOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) now: vec4<f32>,
    @location(3) before: vec4<f32>,
    @location(4) world: vec3<f32>,
};

@vertex
fn vs_motion(
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) color: vec4<f32>,
    @location(4) node: u32,
) -> MotionOut {
    let n = node & 0x0fffffffu;
    let world = (node_matrix(n) * vec4<f32>(position, 1.0)).xyz;
    let was = (nodes_before[n] * vec4<f32>(position, 1.0)).xyz;
    var out: MotionOut;
    // Drawn where the scene is (shifted as it is), measured unshifted.
    out.clip = globals.view_proj * vec4<f32>(world, 1.0);
    if (left_out(node, node_matrix(n)[0][3])) {
        out.clip = vec4<f32>(0.0, 0.0, -1.0, 1.0);
    }
    out.now = motion_views.now * vec4<f32>(world, 1.0);
    out.before = motion_views.before * vec4<f32>(was, 1.0);
    out.uv = uv;
    out.color = color;
    out.world = world;
    return out;
}

@fragment
fn fs_motion(in: MotionOut) -> @location(0) vec4<f32> {
    let texel = textureSample(tex, tex_sampler, in.uv) * in.color;
    if (texel.a < 0.5) {
        discard;
    }
    if (in.before.w <= 0.0 || in.now.w <= 0.0) {
        return vec4<f32>(0.0);
    }
    let moved = (in.before.xy / in.before.w - in.now.xy / in.now.w) * vec2<f32>(0.5, -0.5) * motion_views.size.xy;
    return vec4<f32>(moved, length(in.world - motion_views.camera.xyz), 1.0);
}

// ---- The enhanced drawing (graphics.rs), none of it the game's. ----

#include "enhanced.wgsl"

@group(3) @binding(0) var<uniform> enh: Enh;
@group(3) @binding(1) var sun_map: texture_depth_2d;
@group(3) @binding(2) var sun_sampler: sampler_comparison;
// The photo materials (materials.rs), and the one this draw's texture is
// mostly made of (its layer, or -1 for none).
@group(3) @binding(3) var material_colour: texture_2d_array<f32>;
@group(3) @binding(4) var material_normal: texture_2d_array<f32>;
@group(3) @binding(5) var material_sampler: sampler;
// x the photo material's layer (-1 none), y 1 for a banner lit from
// behind at night (materials::backlit), z which drawing of a tree it is
// (0 none).
@group(1) @binding(2) var<uniform> surface: vec4<f32>;

// How brightly a back-lit banner glows at night, by its own colours.
const BACKLIT: f32 = 0.9;

// A physically based material's other pictures (objects.rs; flat or white
// where it has none), and its factors as glTF gives them: x metal, y
// roughness, z the normal map's strength, w the occlusion's; emit rgb
// its glow, w its specular; maps x 1 for such a material, y it has a
// normal map, z a metal and roughness map, w an occlusion map.
struct Look {
    pbr: vec4<f32>,
    emit: vec4<f32>,
    maps: vec4<f32>,
};
@group(1) @binding(3) var pbr_normal: texture_2d<f32>;
@group(1) @binding(4) var pbr_metal_rough: texture_2d<f32>;
@group(1) @binding(5) var pbr_occlusion: texture_2d<f32>;
@group(1) @binding(6) var pbr_emissive: texture_2d<f32>;
@group(1) @binding(7) var<uniform> look: Look;

fn to_linear(c: vec3<f32>) -> vec3<f32> {
    return select(pow((c + 0.055) / 1.055, vec3<f32>(2.4)), c / 12.92, c <= vec3<f32>(0.04045));
}

#include "enhanced_fns.wgsl"

// The wind's way and its gusts, as the grass sways (grass.wgsl).
const WIND: vec3<f32> = vec3<f32>(0.7, 0.0, 0.4);
fn gust(time: f32, xz: vec2<f32>) -> f32 {
    return sin(time * 1.6 + xz.x * 0.21 + xz.y * 0.17) * 0.5 + sin(time * 2.7 + xz.x * 0.5) * 0.25;
}

// The game's vertex shader, with the enhanced drawing's extras: plants
// sway in the wind, a little more the taller they stand, their leaves
// fluttering; moving models shade as round, from their smoothed normals.
// A far tree's card showing its kind's pictures from round about
// (impostor.rs): sized as the tree is, standing at its foot and turned to
// the eye, the two pictures taken nearest the way the eye sees it from
// in `uv` and `rest.xy`, how much of the second in `rest.z`.
const IMPOSTOR_VIEWS: f32 = 8.0;
const IMPOSTOR_CELL: vec2<f32> = vec2<f32>(128.0, 256.0);
const IMPOSTOR_MARGIN: f32 = 8.0;

fn impostor_card(out: ptr<function, VertexOut>, position: vec3<f32>, off: vec2<f32>, sway: vec2<f32>) {
    let kind = -sway.x - 1.0;
    let packed = sway.y;
    let height = floor(packed / 4096.0) / 8.0;
    let radius = (packed - floor(packed / 4096.0) * 4096.0) / 8.0;
    let foot = position - vec3<f32>(off.x, off.y, 0.0);
    let f = billboard_facing(foot);
    let side = select(-1.0, 1.0, off.x > 0.0);
    let top = select(0.0, 1.0, off.y > 0.01);
    let world = foot + vec3<f32>(f.z, 0.0, -f.x) * side * radius + vec3<f32>(0.0, top * height, 0.0);
    (*out).world = world;
    (*out).clip = globals.view_proj * vec4<f32>(world, 1.0);
    // The way round the tree the eye is: the pictures were taken from
    // (sin a, 0, cos a) for a in eighths of a turn.
    let a = atan2(f.x, f.z) / 6.2831853 * IMPOSTOR_VIEWS;
    let k = floor(a);
    let blend = a - k;
    let k0 = (k % IMPOSTOR_VIEWS + IMPOSTOR_VIEWS) % IMPOSTOR_VIEWS;
    let k1 = (k0 + 1.0) % IMPOSTOR_VIEWS;
    let rows = surface.w;
    let inner = (IMPOSTOR_CELL - 2.0 * IMPOSTOR_MARGIN) / IMPOSTOR_CELL;
    let corner = vec2<f32>(side * 0.5 + 0.5, 1.0 - top);
    let within = (vec2<f32>(IMPOSTOR_MARGIN) / IMPOSTOR_CELL + corner * inner) * vec2<f32>(1.0 / IMPOSTOR_VIEWS, 1.0 / rows);
    (*out).uv = vec2<f32>(k0 / IMPOSTOR_VIEWS, kind / rows) + within;
    (*out).rest = vec3<f32>(vec2<f32>(k1 / IMPOSTOR_VIEWS, kind / rows) + within, blend);
    (*out).normal = vec3<f32>(f.x, 0.3, f.z);
}

@vertex
fn vs_enhanced(
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) color: vec4<f32>,
    @location(4) node: u32,
    @location(5) smooth_normal: vec3<f32>,
    @location(6) sway: vec2<f32>,
) -> VertexOut {
    var out = game_vertex(position, normal, uv, color, node);
    if (surface.w > 0.5 && sway.x < 0.0) {
        impostor_card(&out, position, normal.xy, sway);
    }
    if (enh.surfaces.y > 0.5 && out.mode == PLANT && sway.x > 0.0) {
        let time = enh.world.x;
        let up = sway.x;
        // A trunk bends from its foot: the tops of a 30 ft tree move about
        // half a foot; stronger in the rain's wind.
        // Enhanced+: a breezier day, the trees plainly moving.
        let windy = (1.0 + enh.world.y * 0.8) * select(1.0, select(1.6, 2.2, next_gen()), windy_day());
        let bend = min(up * up * 0.0016, 1.6) * windy;
        let g = gust(time * 0.6, out.world.xz * 0.2) + sin(time * 0.9 + sway.y) * 0.35;
        // The leaves flutter on their own, faster and smaller.
        let leaf = sin(time * 6.0 + dot(out.world, vec3<f32>(1.7, 2.3, 1.1)) + sway.y) * 0.1 * smoothstep(0.5, 4.0, up);
        let moved = out.world + WIND * g * bend + vec3<f32>(leaf, leaf * 0.5, leaf * 0.7) * windy;
        out.world = moved;
        out.clip = globals.view_proj * vec4<f32>(moved, 1.0);
        out.plant_up = up;
    }
    // The dirt built up on it, unpacked (grime.rs, Coat::packed).
    if (enh.traced.y > 0.5 && out.moving > 0.5) {
        let m = node_matrix(node & 0x0fffffffu);
        if (m[2][3] < -0.5) {
            let a = u32(m[1][3] + 0.5);
            let b = u32(-m[2][3] - 0.5);
            out.mud = f32(a & 255u) / 255.0;
            out.coat = vec4<f32>(f32(b >> 15u) / 255.0, f32((a >> 8u) & 255u) / 255.0, f32(a >> 16u) / 63.0, f32(b & 32767u));
        } else {
            out.mud = 0.0;
        }
    }
    if (enh.surfaces.z > 0.5 && dot(smooth_normal, smooth_normal) > 0.5) {
        let m = node_matrix(node & 0x0fffffffu);
        out.normal = (m * vec4<f32>(smooth_normal, 0.0)).xyz;
        out.rest_normal = smooth_normal;
    }
    // A rider's clothes, fluttering as it rides (flap.rs).
    // (Not an arm kept alone in the picture: its mark isn't the air's.)
    if (enh.modern.z > 0.0 && out.moving > 0.5 && sway.x == 0.0 && sway.y > 0.0 && fract(node_matrix(node & 0x0fffffffu)[0][3]) < AIR_SHARE) {
        cloth_flutter(&out, position, node_matrix(node & 0x0fffffffu), sway.y);
    }
    // Left out of the camera's picture (the player's own rider from the
    // Rider Cam or Helmet Cam) stays out, whatever moved it above: the
    // flutter's new place would otherwise draw the jersey right at the eye.
    if (left_out(node, node_matrix(node & 0x0fffffffu)[0][3])) {
        out.clip = vec4<f32>(0.0, 0.0, -1.0, 1.0);
    }
    return out;
}

// How far a rider's jersey and pants ripple out and in at most, how far
// the loose cloth on the lee side billows out, how far the side facing
// the wind is pressed in, and how far it is all pulled back by the air,
// ft (an inch or so).
const FLUTTER: f32 = 0.08;
const BILLOW: f32 = 0.05;
const PRESS: f32 = 0.025;
const DRAG: f32 = 0.08;
// The share of a node's see-through mark that carries the rush of air
// (flap.rs AIR_SHARE).
const AIR_SHARE: f32 = 0.24;

// The rush of air packed in a node's see-through mark (flap.rs pack): how
// hard, 0 to 1, and the way the rider is going (drawing coordinates).
struct Air {
    strength: f32,
    way: vec3<f32>,
};
fn cloth_air(mark: f32) -> Air {
    let q = u32(round(fract(mark) / AIR_SHARE * 65536.0));
    let heading = f32((q >> 6u) & 63u) / 64.0 * 6.2831853;
    let climb = (f32((q >> 12u) & 15u) / 15.0 - 0.5) * 3.1415927;
    return Air(f32(q & 63u) / 63.0, vec3<f32>(cos(climb) * sin(heading), sin(climb), cos(climb) * cos(heading)));
}

// The flag-and-cape trick of games: no cloth is simulated. The vertex is
// rippled along its normal by waves running back over the rider, faster
// and further the harder the air rushes past (a flag flaps quicker in a
// stronger wind), and pulled back the way the air goes. As on a real
// rider, the side facing the way it goes is pressed flat and barely
// moves, while the lee side (the back, under the arms, behind the
// sleeves) billows out and flaps most; sliding sideways or flying through
// the air, that is whichever side the air comes from. The normal is
// tilted with the ripple, and with a finer one for the small folds the
// model has no points for, so the light moves over the folds. `free` is
// how freely this bit of the clothes moves (flap.rs weight).
fn cloth_flutter(out: ptr<function, VertexOut>, position: vec3<f32>, m: mat4x4<f32>, free: f32) {
    let air = cloth_air(m[0][3]);
    let a = air.strength * free * enh.modern.z;
    if (a <= 0.001) {
        return;
    }
    let time = enh.world.x;
    let n = normalize((*out).rest_normal + vec3<f32>(0.0, 1e-5, 0.0));
    let nw = normalize((m * vec4<f32>(n, 0.0)).xyz);
    // Into the wind (1) or out of it (lee, 1).
    let facing = dot(nw, air.way);
    let windward = smoothstep(0.15, 0.75, facing);
    let lee = smoothstep(0.1, -0.6, facing);
    let loose = mix(1.0, 0.12, windward) * (1.0 + 0.5 * lee);
    // About 2 flaps a second at a jog to 7 flat out. The model faces +z,
    // so waves with a rising phase along z run back towards -z.
    let rate = 13.0 + 31.0 * air.strength;
    let k1 = vec3<f32>(1.9, 2.6, 6.0);
    let k2 = vec3<f32>(-3.1, 4.3, 8.5);
    let k3 = vec3<f32>(7.3, -9.1, 17.0);
    let p1 = rate * time + dot(position, k1);
    let p2 = rate * 1.63 * time + dot(position, k2) + 1.3;
    let p3 = rate * 2.4 * time + dot(position, k3) + 0.7;
    let ripple = (sin(p1) * 0.65 + sin(p2) * 0.35) * loose;
    let out_by = ripple * FLUTTER * a + (BILLOW * lee - PRESS * windward) * a;
    let moved = nw * out_by - air.way * (DRAG * a * mix(1.0, 0.3, windward));
    // The ripples' slope tilts the normal, along the surface only; the
    // finest only shades.
    let slope = ((k1 * cos(p1) * 0.65 + k2 * cos(p2) * 0.35) * FLUTTER + k3 * cos(p3) * 0.006) * (a * loose * 0.7);
    let tilted = normalize(n - (slope - n * dot(slope, n)));
    let world = (*out).world + moved;
    (*out).world = world;
    (*out).clip = globals.view_proj * vec4<f32>(world, 1.0);
    (*out).normal = (m * vec4<f32>(tilted, 0.0)).xyz;
}

// How many ft each object material's texture spans: wood, metal,
// concrete, straw.
fn surface_scale(m: i32) -> f32 {
    switch m {
        case 5: { return 3.0; }
        case 6: { return 4.0; }
        case 7: { return 6.0; }
        default: { return 2.5; }
    }
}

struct Surface {
    // The material's colour over its average, and its normal on the model
    // at rest.
    detail: vec3<f32>,
    normal: vec3<f32>,
};

// Material `m` laid over the model at rest from three sides, blended by
// which way it faces, so it needs no texture coordinates of its own and
// holds still on a moving model. Each side's normal is turned onto the
// side it is laid on (Golus 2017, whiteout blend).
fn surface_at(m: i32, p: vec3<f32>, rest_normal: vec3<f32>) -> Surface {
    let s = surface_scale(m);
    let n = normalize(rest_normal);
    var w = pow(abs(n), vec3<f32>(4.0));
    w /= w.x + w.y + w.z;
    let uv_x = p.zy / s;
    let uv_y = p.xz / s;
    let uv_z = p.xy / s;
    let cx = textureSample(material_colour, material_sampler, uv_x, m).rgb;
    let cy = textureSample(material_colour, material_sampler, uv_y, m).rgb;
    let cz = textureSample(material_colour, material_sampler, uv_z, m).rgb;
    let tx = textureSample(material_normal, material_sampler, uv_x, m).xyz * 2.0 - 1.0;
    let ty = textureSample(material_normal, material_sampler, uv_y, m).xyz * 2.0 - 1.0;
    let tz = textureSample(material_normal, material_sampler, uv_z, m).xyz * 2.0 - 1.0;
    let nx = vec3<f32>(tx.xy + n.zy, abs(tx.z) * n.x);
    let ny = vec3<f32>(ty.xy + n.xz, abs(ty.z) * n.y);
    let nz = vec3<f32>(tz.xy + n.xy, abs(tz.z) * n.z);
    var out: Surface;
    out.detail = (cx * w.x + cy * w.y + cz * w.z) / max(enh.material_average[m].rgb, vec3<f32>(0.02));
    out.normal = normalize(nx.zyx * w.x + ny.xzy * w.y + nz.xyz * w.z);
    return out;
}

fn hash3(p: vec3<f32>) -> f32 {
    let q = fract(p * vec3<f32>(0.1031, 0.1030, 0.0973));
    let r = q + dot(q, q.yzx + 33.33);
    return fract((r.x + r.y) * r.z);
}

fn noise3(p: vec3<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * (3.0 - 2.0 * f);
    let a = mix(mix(hash3(i), hash3(i + vec3<f32>(1.0, 0.0, 0.0)), u.x), mix(hash3(i + vec3<f32>(0.0, 1.0, 0.0)), hash3(i + vec3<f32>(1.0, 1.0, 0.0)), u.x), u.y);
    let b = mix(mix(hash3(i + vec3<f32>(0.0, 0.0, 1.0)), hash3(i + vec3<f32>(1.0, 0.0, 1.0)), u.x), mix(hash3(i + vec3<f32>(0.0, 1.0, 1.0)), hash3(i + vec3<f32>(1.0, 1.0, 1.0)), u.x), u.y);
    return mix(a, b, u.z);
}

// What the stands and the roof keep of their painted light at night,
// under a stadium's own lamps, before the lamps' own on them.
const NIGHT_PAINTED: vec3<f32> = vec3<f32>(0.2, 0.2, 0.22);
// How far round a listed lamp's place its head glows, ft.
const LAMP_HEAD: f32 = 7.0;

@fragment
fn fs_enhanced(in: VertexOut) -> @location(0) vec4<f32> {
    var texel = textureSample(tex, tex_sampler, in.uv) * in.color;
    // A far tree's card with its pictures from round about: the two
    // nearest the eye's way blended, and the way its leaves face.
    let card = surface.w > 0.5;
    var card_n = vec3<f32>(0.0, 1.0, 0.0);
    if (card) {
        let second = textureSample(tex, tex_sampler, in.rest.xy) * in.color;
        let na = textureSample(pbr_normal, tex_sampler, in.uv);
        let nb = textureSample(pbr_normal, tex_sampler, in.rest.xy);
        // Where only one picture has leaves, they show as they are.
        let wa = texel.a * (1.0 - in.rest.z);
        let wb = second.a * in.rest.z;
        let rgb = (texel.rgb * wa + second.rgb * wb) / max(wa + wb, 1e-4);
        texel = vec4<f32>(rgb, mix(texel.a, second.a, in.rest.z));
        card_n = normalize((na.xyz * 2.0 - 1.0) * wa + (nb.xyz * 2.0 - 1.0) * wb + vec3<f32>(0.0, 1e-4, 0.0));
    }
    // Alpha to coverage: a sharp edge, but smoothed over a pixel.
    // A far tree's picture is denser than the tree's own leaves seen as
    // far: its leaves a little thinner.
    let cut = select(0.5, 0.62, surface.z > 1.5);
    let edge = (texel.a - cut) / max(fwidth(texel.a), 1e-4) + 0.5;
    // Cut out first, before the lighting's many reads: a see-through
    // leaf or fence pixel costs next to nothing then, which tells most
    // where leaves overlap (above all on tile-based GPUs, phones' and
    // Apple's). A discarded pixel still helps its neighbours with the
    // slopes below, as WGSL's discard only stops it being written.
    if (edge <= 0.0 || (texel.a < 0.5 && enh.flags.x < 0.5) || tree_hidden(in.world, in.clip.xy)) {
        discard;
    }
    if (in.ghost > 0.5 && ((u32(in.clip.x) + u32(in.clip.y)) & 1u) == 0u) {
        discard;
    }
    // A face seen from behind (leaves, flags) is lit on the side the eye
    // sees. Told by the eye's side of it, not by the triangle's turn: the
    // flip of z from the game's coordinates turns every triangle round.
    var n = normalize(in.normal);
    if (dot(n, globals.camera.xyz - in.world) < 0.0) {
        n = -n;
    }
    if (card) {
        n = card_n;
    }
    // (It looks at the pixels around: the cut-out ones still help.)
    // The bikes and riders, remastered, smooth: their textures' marks are
    // paint and print, not bumps.
    let polished = enh.more.w > 0.5 && in.moving > 0.5;
    // Only a touch of bump from the texture's brightness: more reads as an
    // over-sharpened picture. None on the bikes and riders unless
    // polished: their print and seams came out embossed, speckled, with
    // white lines along the edges of the jersey's panels.
    var strength = select(select(0.2, 0.45, in.mode == PLANT), select(0.0, 0.08, polished), in.moving > 0.5);
    // The trial track's objects: the grain of the photo material each is
    // made of, its colour taken out so the game's paint stays, and its
    // bumps in place of the texture's brightness (which sparkle on fine
    // paint).
    var grain = vec3<f32>(1.0);
    var bend = vec3<f32>(0.0);
    let m = i32(surface.x);
    if (enh.surfaces.x > 0.5 && m >= 0) {
        let s = surface_at(m, in.rest, in.rest_normal);
        let dist = length(in.world - globals.camera.xyz);
        // Gently, and fading out where the texture's own paint suffices.
        let near = 1.0 - smoothstep(60.0, 220.0, dist);
        // Only its light and dark, softened.
        let lum = clamp(luminance(s.detail), 0.45, 1.8);
        grain = vec3<f32>(mix(1.0, lum, near));
        // How the bumps turn the normal, on the model at rest; laid on
        // the drawn normal as is (the still models' rest is where they
        // stand), on the side the eye sees.
        bend = (s.normal - normalize(in.rest_normal)) * near * 1.6;
        strength *= 1.0 - 0.8 * near;
    }
    var bumped = normalize(bump(n, in.world, luminance(texel.rgb), strength) + bend * sign(dot(n, normalize(in.normal))));
    // The free pack's physically based materials (their normal's frame
    // looks at the pixels around).
    let physical = look.maps.x > 0.5 && enh.ibl.x > 0.5;
    var mat: Pbr;
    mat.n = n;
    mat.ao = 1.0;
    var emitted = vec3<f32>(0.0);
    if (physical) {
        let mr = textureSample(pbr_metal_rough, tex_sampler, in.uv);
        // The vertices' colour is the material's base colour, stored as
        // sRGB like its picture.
        mat.base = textureSample(tex, tex_sampler, in.uv).rgb * to_linear(in.color.rgb);
        mat.metal = clamp(look.pbr.x * mr.b, 0.0, 1.0);
        mat.roughness = clamp(look.pbr.y * mr.g, 0.0, 1.0);
        mat.specular = look.emit.w;
        let occlusion = textureSample(pbr_occlusion, tex_sampler, in.uv).r;
        mat.ao = mix(1.0, occlusion, look.pbr.w * look.maps.w);
        emitted = textureSample(pbr_emissive, tex_sampler, in.uv).rgb * look.emit.rgb;
        // How much the normal map's bumps spread within the texel read:
        // its mips average them into a shorter normal (Toksvig 2005).
        var spread = 0.0;
        if (look.maps.y > 0.5) {
            let t = textureSample(pbr_normal, tex_sampler, in.uv).xyz * 2.0 - 1.0;
            let r = clamp(length(t), 0.05, 1.0);
            spread = (1.0 - r) / r;
            mat.n = mapped_normal(n, in.world, in.uv, normalize(t * vec3<f32>(look.pbr.z, look.pbr.z, 1.0)));
        }
        // Where the normal turns fast across a pixel (a far bumpy model,
        // a sharp edge) or its bumps are finer than a pixel, its highlight
        // would sparkle and shimmer: rougher there.
        let dn = max(dot(dpdx(mat.n), dpdx(mat.n)), dot(dpdy(mat.n), dpdy(mat.n)));
        let a2 = mat.roughness * mat.roughness * mat.roughness * mat.roughness + min(dn * 0.5 + spread * 2.0, 0.3);
        mat.roughness = sqrt(sqrt(a2));
        bumped = mat.n;
    }
    let dist = length(in.world - globals.camera.xyz);
    var light = in.light;
    // What stands still by the track: not a tree, not a rider or bike.
    let roadside = in.moving < 0.5 && surface.z < 0.5;
    // What a physically based material reflects, apart from its colour.
    var shine = vec3<f32>(0.0);
    if (enh.flags.x > 0.5 && in.mode < UNLIT) {
        var l = globals.to_sun.xyz;
        if (in.mode == PLANT) {
            l = normalize(vec3<f32>(l.x, 0.0, l.z) + vec3<f32>(1e-6, 0.0, 0.0));
        }
        var lit = billboard_sun(sun_visible(in.world, n, dist, 0.0));
        var facing = max(dot(bumped, l), 0.0);
        // The free pack's leaves let light through and round them: a crossed plant's
        // planes edge-on to the sun aren't dark, so a tree doesn't split
        // into a lit half and a dark one.
        if (in.mode == PLANT && physical) {
            facing = clamp(dot(bumped, l) * 0.5 + 0.5, 0.0, 1.0);
        }
        // What stands still by the track (fences, signs, poles, tents; not
        // the trees, nor the riders) softly: its shadows half as deep, the
        // light wrapping round it, so a rail or post a pixel across
        // doesn't flicker between lit and not as it slides past.
        // At night only: by day the sun's shadows ground them.
        let soft = select(0.0, enh.night.x, roadside);
        lit = mix(lit, mix(lit, 1.0, 0.5), soft);
        facing = mix(facing, dot(bumped, l) * 0.5 + 0.5, soft);
        // Ambient a little brighter from the sky above than the ground below.
        let sky = mix(0.95, 1.15, bumped.y * 0.5 + 0.5);
        let game = globals.ambient.rgb * sky_tint(bumped, sky) * sky_seen(in.world) + globals.sun.rgb * facing * lit;
        // A soft highlight where the sun glints off it.
        let v = normalize(globals.camera.xyz - in.world);
        let h = normalize(l + v);
        let glint = pow(max(dot(bumped, h), 0.0), 16.0) * 0.08 * lit * select(1.0, 0.0, in.mode == PLANT);
        light = pow(soft_clamp(game), vec3<f32>(2.2)) + globals.sun.rgb * glint;
        if (enh.surfaces.y > 0.5 && in.mode == PLANT) {
            // Leaves glow a little where the sun shines through them,
            // seen from the shade side of the tree, toward the sun.
            let through = pow(max(dot(-v, globals.to_sun.xyz), 0.0), 3.0);
            light += globals.sun.rgb * vec3<f32>(0.9, 1.0, 0.6) * through * 0.5 * lit;
        }
        if (physical && in.mode != PLANT) {
            // The game's light taken to linear: a white matte surface
            // square on to the sun comes out as the game's would.
            let ambient = pow(max(globals.ambient.rgb, vec3<f32>(0.0)), vec3<f32>(2.2));
            let sun_lin = max(pow(max(globals.ambient.rgb + globals.sun.rgb, vec3<f32>(0.0)), vec3<f32>(2.2)) - ambient, vec3<f32>(0.0));
            let shaded = shade_pbr(mat, v, globals.to_sun.xyz, sun_lin, lit, sky_seen(in.world));
            light = shaded.diffuse;
            shine = shaded.reflected;
        }
    } else if (in.mode < UNLIT) {
        // The game's own light, only shadowed.
        let lit = billboard_sun(sun_visible(in.world, n, dist, 0.0));
        let game = min(globals.ambient.rgb + globals.sun.rgb * max(dot(n, globals.to_sun.xyz), 0.0) * lit, vec3<f32>(1.0));
        light = pow(game, vec3<f32>(2.2));
    }
    // At night under a stadium's own lamps, what the game draws with its
    // light painted in (the stands, the roof) is dim but for where the
    // lamps reach it.
    if (enh.stadium.y > 0.0 && in.mode >= UNLIT && in.moving < 0.5) {
        let lamps = stadium_light(in.world, n) * 0.25;
        light *= mix(vec3<f32>(1.0), NIGHT_PAINTED + lamps / (vec3<f32>(1.0) + lamps), enh.stadium.y);
    }
    // Mud caked on as it rides: thickest low down, on the wheels, the
    // boots and the underside, in splats that spread as it gets dirtier;
    // dark and glossy when wet, pale and dusty when dry.
    var albedo = texel.rgb * grain;
    if (physical) {
        albedo = mat.base * (1.0 - mat.metal);
    }
    var caked = 0.0;
    if (enh.traced.y > 0.5 && in.moving > 0.5) {
        // Dirt built up through the race (grime.rs), all of it soft: a
        // thin film of dust whose line climbs from the wheels up the legs
        // as it builds, spatter on what faces forward from riding in
        // others' roost, scuffs up the sides from going down, and on top
        // the clumps of caked mud, the paint showing through all but them.
        let film = in.coat.x;
        let spatter = in.coat.y;
        let scuffs = in.coat.z;
        let packed = u32(in.coat.w + 0.5);
        let wet = enh.world.y;
        // The ground's own colour: paler dry dust, dark when wet.
        var dirt = vec3<f32>(f32((packed >> 10u) & 31u), f32((packed >> 5u) & 31u), f32(packed & 31u)) / 31.0;
        dirt *= mix(1.08, 0.5, wet);
        // A touch richer than the ground's averaged paint, which greys it.
        dirt = max(mix(vec3<f32>(luminance(dirt)), dirt, 1.3), vec3<f32>(0.0));
        // Laid on as the eye sees colour: a physically based material's
        // linear colour taken near to its picture's for the mix, so a
        // coat looks the same on the free art as on the original's.
        var paint = albedo;
        if (physical) {
            paint = sqrt(max(albedo, vec3<f32>(0.0)));
        }
        let rest_n = normalize(in.rest_normal);
        // Where real bikes get it: most round the wheels (the tyres, the
        // fenders over them, the lower forks, the swingarm), then low down
        // (under the engine, the boots and shins), the line creeping up
        // only slowly; less up top, where nothing throws dirt.
        let wobble = (noise3(in.rest * 1.3) - 0.5) * 0.5;
        let axle = vec2<f32>(in.rest.y - 1.05, abs(in.rest.z) - 2.45);
        let wheel = 1.0 - smoothstep(1.25, 1.9 + film * 0.8, length(axle) + wobble);
        let line = mix(0.6, 2.4, film) + wobble * 1.6;
        let low = 1.0 - smoothstep(line * 0.4, line, in.rest.y);
        let under = smoothstep(0.1, -0.7, n.y) * 0.5;
        let grain = noise3(in.rest * 6.0 + 2.0);
        var cover = film * min(max(wheel, low * 0.75) + under, 1.0) * (0.65 + 0.5 * grain);
        let front = smoothstep(0.15, 0.75, rest_n.z);
        cover = max(cover, spatter * front * 0.35 * grain);
        let blot = smoothstep(0.42, 0.68, noise3(in.rest * 2.2 + 7.0));
        cover = max(cover, scuffs * abs(rest_n.x) * blot * (1.0 - smoothstep(3.0, 5.5, in.rest.y)) * 0.85);
        // A little more on the free art's darker, physically lit paint.
        let dusted = min(clamp(cover, 0.0, 1.0) * select(0.55, 2.2, physical), 0.85);
        paint = mix(paint, dirt * (0.8 + 0.4 * luminance(paint)), dusted);
        // The clumps: low down where the film is thickest, and up the side
        // after a crash.
        // (After a crash in the dry it is dust; only wet ground cakes on.)
        let reach = in.mud * (0.1 + 0.9 * max(wheel, low) + under) + scuffs * abs(rest_n.x) * blot * 0.35 * wet;
        var clumps = 0.0;
        var rim = 1.0;
        var splat = 0.5;
        if (reach > 0.01) {
            splat = noise3(in.rest * 1.6) * 0.55 + noise3(in.rest * 5.0 + 4.0) * 0.3 + noise3(in.rest * 14.0 + 9.0) * 0.15;
            let over = reach * 1.2 - (1.0 - splat);
            clumps = smoothstep(0.0, 0.05, over) * 0.85;
            rim = 1.0 - 0.3 * (1.0 - smoothstep(0.05, 0.2, over)) * step(0.0, over);
        }
        // Specks flung on the front from the roost ahead.
        let specks = smoothstep(1.0 - spatter * 0.3, 1.04 - spatter * 0.3, noise3(in.rest * 22.0)) * front * 0.8;
        let lumps = max(clumps, specks);
        paint = mix(paint, dirt * 0.8 * rim * (0.85 + 0.3 * splat), lumps);
        albedo = select(paint, paint * paint, physical);
        caked = max(lumps, dusted * 0.8);
    } else if (enh.sky.y > 0.5 && in.mud > 0.0 && in.moving > 0.5) {
        let low = 1.0 - smoothstep(0.3, 3.2, in.rest.y);
        let under = smoothstep(0.2, -0.8, n.y) * 0.3;
        let reach = in.mud * (0.1 + 0.9 * low + under);
        let splat = noise3(in.rest * 1.6) * 0.55 + noise3(in.rest * 5.0 + 4.0) * 0.3 + noise3(in.rest * 14.0 + 9.0) * 0.15;
        let over = reach * 1.2 - (1.0 - splat);
        let specks = smoothstep(0.8, 0.84, noise3(in.rest * 24.0)) * smoothstep(0.05, 0.4, reach);
        caked = max(smoothstep(0.0, 0.05, over), specks) * 0.9;
        // Darker at the clumps' edges, where they stand off the paint.
        let rim = 1.0 - 0.35 * (1.0 - smoothstep(0.05, 0.2, over)) * step(0.0, over);
        let wet = enh.world.y;
        let dirt = mix(vec3<f32>(0.3, 0.19, 0.1), vec3<f32>(0.07, 0.045, 0.025), wet) * rim;
        // The paint's detail still shows faintly through a thin coat.
        albedo = mix(albedo, dirt * (0.7 + 0.6 * luminance(texel.rgb)) * (0.85 + 0.3 * splat), caked);
    }
    // A banner lit from behind shows only its own glow at night, nothing
    // else's light on it: steady.
    let glowing = surface.y > 0.5 && enh.night.x > 0.0;
    if (glowing) {
        light *= 1.0 - enh.night.x;
    }
    var colour = albedo * light + shine * (1.0 - caked) + emitted;
    if (in.mode < UNLIT && in.mode != PLANT) {
        // A stadium's floodlights: soft light from the four corners, and
        // their glints off paint and plastic.
        let v = normalize(globals.camera.xyz - in.world);
        let shine = select(0.2, 0.75, polished) * (1.0 - caked);
        let lamp = lamps(bumped, v, shine);
        colour += (albedo * lamp.x + vec3<f32>(lamp.y * select(0.3, 1.0, polished))) * vec3<f32>(1.0, 0.97, 0.92);
    }
    if (in.mode < UNLIT && !glowing) {
        // What stands by the track the lamps' light round about it, softly.
        if (roadside) {
            colour += albedo * headlight_soft(in.world, n, dist);
        } else {
            colour += albedo * headlight_at(in.world, n, dist);
        }
    }
    // The headlights (on the moving models) and the light poles' heads
    // glow at night.
    for (var i = 0u; i < u32(enh.headlights.y); i++) {
        let lamp = enh.lamps[i];
        let pole = lamp.w >= 10.0;
        if (pole == (in.moving > 0.5)) {
            continue;
        }
        let r = select(0.3, 2.2, pole);
        var near = 1.0 - smoothstep(r * 0.25, r, length(in.world - lamp.xyz));
        // A pole's lamps face down: the glow on the underside of its head.
        if (pole) {
            near *= smoothstep(lamp.y + 0.6, lamp.y - 0.8, in.world.y) * smoothstep(0.3, -0.5, n.y);
        }
        colour += vec3<f32>(1.0, 0.95, 0.85) * near * select(4.0, 6.0, pole) * (lamp.w - select(0.0, 10.0, pole));
    }
    // A stadium's lamps, painted near-white high under its roof, glow at
    // night while they light the floor (night.rs).
    // Added past the haze, which hides a lamp far less than what it lights.
    var glow = vec3<f32>(0.0);
    // What hangs on a node of its own may be a track's dressing (a pack's
    // arena) rather than a bike: high above where any bike flies, it is.
    let still = in.moving < 0.5 || in.world.y > enh.stadium.z + 60.0;
    if (enh.stadium.y > 0.0 && in.world.y > enh.stadium.z - 30.0) {
        // The painted lamp's own colour, not the model's tint over it.
        let paint = textureSampleLevel(tex, tex_sampler, in.uv, 0.0).rgb;
        let hi = max(paint.r, max(paint.g, paint.b));
        let lo = min(paint.r, min(paint.g, paint.b));
        let lamp = smoothstep(0.72, 0.85, hi) * smoothstep(0.35, 0.5, lo) * select(0.0, 1.0, still);
        glow += max(texel.rgb, paint * 0.8) * lamp * 2.5 * enh.stadium.y;
        // A lamp the track lists (its `.lights` file) glows where its head
        // is, on the faces turned the way it shines, whatever its paint.
        if (enh.stadium_texels.w > 0.5) {
            for (var i = 0u; i < u32(enh.stadium.x); i++) {
                let at = enh.stadium_lamps[i].xyz;
                let way = enh.stadium_ways[i].xyz;
                let near = 1.0 - smoothstep(LAMP_HEAD * 0.5, LAMP_HEAD, length(in.world - at));
                let facing = smoothstep(0.0, 0.4, dot(n, way));
                glow += vec3<f32>(1.0, 0.97, 0.9) * near * facing * 3.0 * enh.stadium.y;
            }
        }
    }
    if (caked > 0.0 && enh.world.y > 0.3 && in.mode < UNLIT) {
        // Wet mud shines.
        let v = normalize(globals.camera.xyz - in.world);
        let h = normalize(globals.to_sun.xyz + v);
        colour += globals.sun.rgb * pow(max(dot(bumped, h), 0.0), 40.0) * 0.25 * caked * enh.world.y * sun_visible(in.world, n, dist, 0.0);
    }
    if (polished && in.mode < UNLIT && !physical) {
        // Shiny plastic and paint: the brighter, purer colours gloss over,
        // with the sky caught in them at a glancing angle and a hard
        // highlight from the sun.
        let v = normalize(globals.camera.xyz - in.world);
        let sat = max(texel.r, max(texel.g, texel.b)) - min(texel.r, min(texel.g, texel.b));
        let gloss = (smoothstep(0.2, 0.5, sat) * 0.8 + 0.1) * (1.0 - caked);
        let nv = abs(dot(bumped, v));
        let fresnel = 0.04 + 0.96 * pow(1.0 - nv, 5.0);
        let r = reflect(-v, bumped);
        let sky = mix(enh.horizon.rgb, enh.zenith.rgb, clamp(r.y, 0.0, 1.0));
        let ground = enh.horizon.rgb * 0.25;
        var env = select(ground, sky, r.y > -0.05);
        // Ray traced, what is round about shows in the paint.
        if (fresnel * gloss > 0.02) {
            env = reflection(in.world + bumped * 0.05, r, env);
        }
        let lit = sun_visible(in.world, n, dist, 0.0);
        let h = normalize(globals.to_sun.xyz + v);
        let coat = pow(max(dot(bumped, h), 0.0), 80.0) * 0.5 * lit;
        colour = mix(colour, env * 0.6, fresnel * gloss * 0.25) + globals.sun.rgb * coat * gloss;
    }
    // A sponsor's banner lit from behind at night: its own colours glow
    // through it, a little through the dirt on it.
    if (surface.y > 0.5 && enh.night.x > 0.0) {
        colour += texel.rgb * mix(1.0, 0.4, caked) * BACKLIT * enh.night.x;
    }
    let hazed = apply_haze(colour, in.world, dist) + glow * (1.0 - 0.6 * haze_at(dist));
    return vec4<f32>(hazed, select(1.0, clamp(edge, 0.0, 1.0), enh.flags.x > 0.5));
}
