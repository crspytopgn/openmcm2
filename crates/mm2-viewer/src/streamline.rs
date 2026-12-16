//! NVIDIA Streamline (`sl.interposer.dll`) + DLSS Frame Generation (`DLSS-G`) + Reflex/PCL
//! integration for DirectX 12 (`--dlssg`).
//!
//! Dynamically loads `sl.interposer.dll` at runtime (no import `.lib` needed), upgrades the
//! `wgpu-hal` DX12 factory/device interfaces, sends per-frame camera constants, depth, motion
//! vectors, and HUDless color tags, and drives Reflex + PCL markers around `Queue::submit` and
//! `Queue::present`.

use core::ffi::{c_char, c_void};
use std::path::PathBuf;
use std::ptr::{null, null_mut};

use glam::Mat4;

// ---- Streamline v2.14.16 ABI definitions (verified against third_party/streamline/include/*.h) ----

const SL_VERSION_MAJOR: u64 = 2;
const SL_VERSION_MINOR: u64 = 14;
const SL_VERSION_PATCH: u64 = 16;
const K_SDK_VERSION_MAGIC: u64 = 0xfedc;
const K_SDK_VERSION: u64 = (SL_VERSION_MAJOR << 48)
    | (SL_VERSION_MINOR << 32)
    | (SL_VERSION_PATCH << 16)
    | K_SDK_VERSION_MAGIC;

const K_STRUCT_VERSION_1: usize = 1;
const K_STRUCT_VERSION_2: usize = 2;
const K_STRUCT_VERSION_4: usize = 4;
const K_STRUCT_VERSION_5: usize = 5;

const K_INVALID_FLOAT: f32 = 3.40282346638528859811704183484516925440e38_f32;

const K_FEATURE_REFLEX: u32 = 3;
const K_FEATURE_PCL: u32 = 4;
const K_FEATURE_DLSS_G: u32 = 1000;

const K_BUFFER_TYPE_DEPTH: u32 = 0;
const K_BUFFER_TYPE_MOTION_VECTORS: u32 = 1;
const K_BUFFER_TYPE_HUD_LESS_COLOR: u32 = 2;

const K_LOG_LEVEL_DEFAULT: u32 = 1;
const K_LOG_LEVEL_VERBOSE: u32 = 2;

const K_PREF_DISABLE_CL_STATE_TRACKING: u64 = 1 << 0;
const K_PREF_USE_FRAME_BASED_RESOURCE_TAGGING: u64 = 1 << 7;

const K_ENGINE_CUSTOM: u32 = 0;
const K_RENDER_API_D3D12: u32 = 1;

const K_RESOURCE_TYPE_TEX2D: u8 = 0;
const K_LIFECYCLE_VALID_UNTIL_PRESENT: i32 = 1;

const K_BOOL_FALSE: u8 = 0;
const K_BOOL_TRUE: u8 = 1;
const K_BOOL_INVALID: u8 = 2;

const K_REFLEX_MODE_LOW_LATENCY: u32 = 1;

const K_DLSSG_MODE_OFF: u32 = 0;
const K_DLSSG_MODE_ON: u32 = 1;
const K_DLSSG_MODE_DYNAMIC: u32 = 3;

const K_PCL_SIMULATION_START: u32 = 0;
const K_PCL_SIMULATION_END: u32 = 1;
const K_PCL_RENDER_SUBMIT_START: u32 = 2;
const K_PCL_RENDER_SUBMIT_END: u32 = 3;
const K_PCL_PRESENT_START: u32 = 4;
const K_PCL_PRESENT_END: u32 = 5;

// D3D12_RESOURCE_STATES bitflags (verified against wgpu_hal::dx12::conv::map_texture_usage_to_state)
pub const D3D12_RESOURCE_STATE_RENDER_TARGET: u32 = 0x4;
pub const D3D12_RESOURCE_STATE_SHADER_RESOURCE: u32 = 0x80 | 0x40;
pub const D3D12_RESOURCE_STATE_COPY_DEST: u32 = 0x400;

// DXGI_FORMAT values (verified against wgpu_hal::auxil::dxgi::conv::map_texture_format)
const DXGI_FORMAT_R16G16_FLOAT: u32 = 34;
const DXGI_FORMAT_D32_FLOAT: u32 = 40;
const DXGI_FORMAT_D24_UNORM_S8_UINT: u32 = 45;
const DXGI_FORMAT_R8G8B8A8_UNORM: u32 = 28;
const DXGI_FORMAT_R8G8B8A8_UNORM_SRGB: u32 = 29;
const DXGI_FORMAT_B8G8R8A8_UNORM: u32 = 87;
const DXGI_FORMAT_B8G8R8A8_UNORM_SRGB: u32 = 91;

#[repr(C)]
#[derive(Clone, Copy)]
struct StructType {
    data1: u32,
    data2: u16,
    data3: u16,
    data4: [u8; 8],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct BaseStructure {
    next: *mut BaseStructure,
    struct_type: StructType,
    struct_version: usize,
}

impl BaseStructure {
    const fn new(struct_type: StructType, struct_version: usize) -> Self {
        Self {
            next: null_mut(),
            struct_type,
            struct_version,
        }
    }
}

const GUID_PREFERENCES: StructType = StructType {
    data1: 0x1ca10965,
    data2: 0xbf8e,
    data3: 0x432b,
    data4: [0x8d, 0xa1, 0x67, 0x16, 0xd8, 0x79, 0xfb, 0x14],
};

const GUID_VIEWPORT_HANDLE: StructType = StructType {
    data1: 0x171b6435,
    data2: 0x9b3c,
    data3: 0x4fc8,
    data4: [0x99, 0x94, 0xfb, 0xe5, 0x25, 0x69, 0xaa, 0xa4],
};

const GUID_ADAPTER_INFO: StructType = StructType {
    data1: 0x677315f,
    data2: 0xa746,
    data3: 0x4492,
    data4: [0x9f, 0x42, 0xcb, 0x61, 0x42, 0xc9, 0xc3, 0xd4],
};

const GUID_RESOURCE: StructType = StructType {
    data1: 0x3a9d70cf,
    data2: 0x2418,
    data3: 0x4b72,
    data4: [0x83, 0x91, 0x13, 0xf8, 0x72, 0x1c, 0x72, 0x61],
};

const GUID_RESOURCE_TAG: StructType = StructType {
    data1: 0x4c6a5aad,
    data2: 0xb445,
    data3: 0x496c,
    data4: [0x87, 0xff, 0x1a, 0xf3, 0x84, 0x5b, 0xe6, 0x53],
};

const GUID_CONSTANTS: StructType = StructType {
    data1: 0xdcd35ad7,
    data2: 0x4e4a,
    data3: 0x4bad,
    data4: [0xa9, 0xc, 0xe0, 0xc4, 0x9e, 0xb2, 0x3a, 0xfe],
};

const GUID_REFLEX_OPTIONS: StructType = StructType {
    data1: 0xf03af81a,
    data2: 0x6d0b,
    data3: 0x4902,
    data4: [0xa6, 0x51, 0xc4, 0x96, 0x5e, 0x21, 0x54, 0x34],
};

const GUID_DLSSG_OPTIONS: StructType = StructType {
    data1: 0xfac5f1cb,
    data2: 0x2dfd,
    data3: 0x4f36,
    data4: [0xa1, 0xe6, 0x3a, 0x9e, 0x86, 0x52, 0x56, 0xc5],
};

const GUID_DLSSG_STATE: StructType = StructType {
    data1: 0xcc8ac8e1,
    data2: 0xa179,
    data3: 0x44f5,
    data4: [0x97, 0xfa, 0xe7, 0x41, 0x12, 0xf9, 0xbc, 0x61],
};

#[repr(C)]
struct Preferences {
    base: BaseStructure,
    show_console: bool,
    log_level: u32,
    paths_to_plugins: *const *const u16,
    num_paths_to_plugins: u32,
    path_to_logs_and_data: *const u16,
    allocate_callback: *const c_void,
    release_callback: *const c_void,
    log_message_callback: Option<unsafe extern "C" fn(u32, *const c_char)>,
    flags: u64,
    features_to_load: *const u32,
    num_features_to_load: u32,
    application_id: u32,
    engine: u32,
    engine_version: *const c_char,
    project_id: *const c_char,
    render_api: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct ViewportHandle {
    base: BaseStructure,
    value: u32,
}

#[repr(C)]
struct AdapterInfo {
    base: BaseStructure,
    device_luid: *mut u8,
    device_luid_size_in_bytes: u32,
    vk_physical_device: *mut c_void,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Extent {
    top: u32,
    left: u32,
    width: u32,
    height: u32,
}

#[repr(C)]
struct Resource {
    base: BaseStructure,
    ty: u8,
    native: *mut c_void,
    memory: *mut c_void,
    view: *mut c_void,
    state: u32,
    width: u32,
    height: u32,
    native_format: u32,
    mip_levels: u32,
    array_layers: u32,
    gpu_virtual_address: u64,
    flags: u32,
    usage: u32,
    internal_flags: u16,
    reserved: u16,
}

impl Resource {
    fn tex2d(native: *mut c_void, state: u32, width: u32, height: u32, native_format: u32) -> Self {
        Self {
            base: BaseStructure::new(GUID_RESOURCE, K_STRUCT_VERSION_1),
            ty: K_RESOURCE_TYPE_TEX2D,
            native,
            memory: null_mut(),
            view: null_mut(),
            state,
            width,
            height,
            native_format,
            mip_levels: 1,
            array_layers: 1,
            gpu_virtual_address: 0,
            flags: 0,
            usage: 0,
            internal_flags: 0,
            reserved: 0,
        }
    }
}

#[repr(C)]
struct ResourceTag {
    base: BaseStructure,
    resource: *mut Resource,
    ty: u32,
    lifecycle: i32,
    extent: Extent,
}

#[repr(C)]
struct Constants {
    base: BaseStructure,
    camera_view_to_clip: [[f32; 4]; 4],
    clip_to_camera_view: [[f32; 4]; 4],
    clip_to_lens_clip: [[f32; 4]; 4],
    clip_to_prev_clip: [[f32; 4]; 4],
    prev_clip_to_clip: [[f32; 4]; 4],
    jitter_offset: [f32; 2],
    mvec_scale: [f32; 2],
    camera_pinhole_offset: [f32; 2],
    camera_pos: [f32; 3],
    camera_up: [f32; 3],
    camera_right: [f32; 3],
    camera_fwd: [f32; 3],
    camera_near: f32,
    camera_far: f32,
    camera_fov: f32,
    camera_aspect_ratio: f32,
    motion_vectors_invalid_value: f32,
    depth_inverted: u8,
    camera_motion_included: u8,
    motion_vectors_3d: u8,
    reset: u8,
    orthographic_projection: u8,
    motion_vectors_dilated: u8,
    motion_vectors_jittered: u8,
    min_relative_linear_depth_object_separation: f32,
}

#[repr(C)]
struct ReflexOptions {
    base: BaseStructure,
    mode: u32,
    frame_limit_us: u32,
    use_markers_to_optimize: bool,
    virtual_key: u16,
    id_thread: u32,
}

#[repr(C)]
struct DLSSGOptions {
    base: BaseStructure,
    mode: u32,
    num_frames_to_generate: u32,
    flags: u32,
    dynamic_res_width: u32,
    dynamic_res_height: u32,
    num_back_buffers: u32,
    mvec_depth_width: u32,
    mvec_depth_height: u32,
    color_width: u32,
    color_height: u32,
    color_buffer_format: u32,
    mvec_buffer_format: u32,
    depth_buffer_format: u32,
    hud_less_buffer_format: u32,
    ui_buffer_format: u32,
    on_error_callback: *const c_void,
    b_reserved_15: u8,
    queue_parallelism_mode: u32,
    enable_user_interface_recomposition: u8,
    dynamic_target_frame_rate: f32,
}

#[repr(C)]
struct DLSSGState {
    base: BaseStructure,
    estimated_vram_usage_in_bytes: u64,
    status: u32,
    min_width_or_height: u32,
    num_frames_actually_presented: u32,
    num_frames_to_generate_max: u32,
    b_reserved_4: u8,
    b_is_vsync_support_available: u8,
    inputs_processing_completion_fence: *mut c_void,
    last_present_inputs_processing_completion_fence_value: u64,
    b_is_dynamic_mfg_supported: u8,
}

// Compile-time ABI size checks matching x86_64 C++ Streamline headers.
const _: () = {
    assert!(std::mem::size_of::<BaseStructure>() == 32);
    assert!(std::mem::size_of::<Preferences>() == 144);
    assert!(std::mem::size_of::<ViewportHandle>() == 40);
    assert!(std::mem::size_of::<AdapterInfo>() == 56);
    assert!(std::mem::size_of::<Resource>() == 112);
    assert!(std::mem::size_of::<ResourceTag>() == 64);
    assert!(std::mem::size_of::<Constants>() == 456);
    assert!(std::mem::size_of::<ReflexOptions>() == 48);
    assert!(std::mem::size_of::<DLSSGOptions>() == 120);
    assert!(std::mem::size_of::<DLSSGState>() == 88);
};

// ---- Function pointers from sl.interposer.dll ----

type SlInitFn = unsafe extern "C" fn(*const Preferences, u64) -> i32;
type SlShutdownFn = unsafe extern "C" fn() -> i32;
type SlIsFeatureSupportedFn = unsafe extern "C" fn(u32, *const AdapterInfo) -> i32;
type SlSetTagForFrameFn =
    unsafe extern "C" fn(*const c_void, *const ViewportHandle, *const ResourceTag, u32, *mut c_void) -> i32;
type SlSetConstantsFn = unsafe extern "C" fn(*const Constants, *const c_void, *const ViewportHandle) -> i32;
type SlUpgradeInterfaceFn = unsafe extern "C" fn(*mut *mut c_void) -> i32;
type SlGetFeatureFunctionFn = unsafe extern "C" fn(u32, *const c_char, *mut *mut c_void) -> i32;
type SlGetNewFrameTokenFn = unsafe extern "C" fn(*mut *mut c_void, *const u32) -> i32;
type SlSetD3DDeviceFn = unsafe extern "C" fn(*mut c_void) -> i32;

type SlReflexSetOptionsFn = unsafe extern "C" fn(*const ReflexOptions) -> i32;
type SlReflexSleepFn = unsafe extern "C" fn(*const c_void) -> i32;
type SlPCLSetMarkerFn = unsafe extern "C" fn(u32, *const c_void) -> i32;
type SlDLSSGSetOptionsFn = unsafe extern "C" fn(*const ViewportHandle, *const DLSSGOptions) -> i32;
type SlDLSSGGetStateFn =
    unsafe extern "C" fn(*const ViewportHandle, *mut DLSSGState, *const DLSSGOptions) -> i32;

// ---- Win32 library loader ----

const LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR: u32 = 0x0000_0100;
const LOAD_LIBRARY_SEARCH_DEFAULT_DIRS: u32 = 0x0000_1000;

unsafe extern "system" {
    fn LoadLibraryExW(lpLibFileName: *const u16, hFile: *mut c_void, dwFlags: u32) -> *mut c_void;
    fn LoadLibraryW(lpLibFileName: *const u16) -> *mut c_void;
    fn GetProcAddress(hModule: *mut c_void, lpProcName: *const c_char) -> *mut c_void;
    fn FreeLibrary(hLibModule: *mut c_void) -> i32;
}

unsafe fn proc<T: Copy>(module: *mut c_void, name: &[u8]) -> Option<T> {
    debug_assert!(name.last() == Some(&0));
    let ptr = unsafe { GetProcAddress(module, name.as_ptr().cast()) };
    if ptr.is_null() {
        None
    } else {
        Some(unsafe { std::mem::transmute_copy(&ptr) })
    }
}

fn to_wide(s: &std::ffi::OsStr) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    s.encode_wide().chain(std::iter::once(0)).collect()
}

/// CLI config (`--dlssg` / `--dlssg=2x|3x|4x|5x|6x|dynamic`).
#[derive(Clone, Copy, Debug)]
pub struct Config {
    pub enabled: bool,
    pub num_frames_to_generate: u32,
    pub dynamic: bool,
}

impl Config {
    pub fn from_args() -> Self {
        let mut cfg = Self {
            enabled: false,
            num_frames_to_generate: 3, // default 4x ceiling for Option 2
            dynamic: false,
        };
        for arg in crate::args() {
            if arg == "--dlssg" {
                cfg.enabled = true;
            } else if let Some(val) = arg.strip_prefix("--dlssg=") {
                match val.to_ascii_lowercase().as_str() {
                    "off" | "0" | "false" => cfg.enabled = false,
                    "dynamic" | "dmfg" => {
                        cfg.enabled = true;
                        cfg.dynamic = true;
                        cfg.num_frames_to_generate = 3;
                    }
                    other => {
                        cfg.enabled = true;
                        let n = other.trim_end_matches('x').parse::<u32>().unwrap_or(4).clamp(2, 6);
                        cfg.num_frames_to_generate = n - 1;
                    }
                }
            }
        }
        cfg
    }
}

/// Camera + render data captured on each rendered race frame for `slSetConstants` and `slSetTagForFrame`.
pub struct FrameInputs<'a> {
    pub color_width: u32,
    pub color_height: u32,
    pub mvec_width: u32,
    pub mvec_height: u32,
    pub depth: &'a wgpu::Texture,
    pub depth_state: u32,
    pub mvec: &'a wgpu::Texture,
    pub mvec_state: u32,
    pub hudless: &'a wgpu::Texture,
    pub hudless_state: u32,
    pub proj: Mat4,
    pub prev_view_proj: Mat4,
    pub view: Mat4,
    pub camera_pos: [f32; 3],
    pub camera_near: f32,
    pub camera_far: f32,
    pub camera_fov: f32,
    pub camera_aspect: f32,
    pub jitter: [f32; 2],
    pub reset: bool,
    pub racing: bool,
}

pub struct Streamline {
    module: *mut c_void,
    cfg: Config,
    sl_shutdown: SlShutdownFn,
    sl_is_feature_supported: SlIsFeatureSupportedFn,
    sl_set_tag_for_frame: SlSetTagForFrameFn,
    sl_set_constants: SlSetConstantsFn,
    sl_upgrade_interface: SlUpgradeInterfaceFn,
    sl_get_feature_function: SlGetFeatureFunctionFn,
    sl_get_new_frame_token: SlGetNewFrameTokenFn,
    sl_set_d3d_device: SlSetD3DDeviceFn,
    sl_reflex_set_options: Option<SlReflexSetOptionsFn>,
    sl_reflex_sleep: Option<SlReflexSleepFn>,
    sl_pcl_set_marker: Option<SlPCLSetMarkerFn>,
    sl_dlssg_set_options: Option<SlDLSSGSetOptionsFn>,
    sl_dlssg_get_state: Option<SlDLSSGGetStateFn>,
    frame_index: u32,
    frame_token: *mut c_void,
    dlssg_active: Option<bool>,
    last_dlssg_key: Option<(bool, u32, u32, u32, u32, u32)>,
    logged_first_state: bool,
}

unsafe extern "C" fn sl_log_callback(ty: u32, msg: *const c_char) {
    if msg.is_null() {
        return;
    }
    let text = unsafe { std::ffi::CStr::from_ptr(msg) }.to_string_lossy();
    let trimmed = text.trim_end();
    if ty >= 1 || std::env::var_os("MM2_SL_VERBOSE").is_some() {
        eprintln!("streamline[{ty}]: {trimmed}");
    }
}

fn format_dxgi(f: wgpu::TextureFormat) -> u32 {
    match f {
        wgpu::TextureFormat::Rg16Float => DXGI_FORMAT_R16G16_FLOAT,
        wgpu::TextureFormat::Depth32Float => DXGI_FORMAT_D32_FLOAT,
        wgpu::TextureFormat::Depth24PlusStencil8 | wgpu::TextureFormat::Depth24Plus => {
            DXGI_FORMAT_D24_UNORM_S8_UINT
        }
        wgpu::TextureFormat::Bgra8Unorm => DXGI_FORMAT_B8G8R8A8_UNORM,
        wgpu::TextureFormat::Bgra8UnormSrgb => DXGI_FORMAT_B8G8R8A8_UNORM_SRGB,
        wgpu::TextureFormat::Rgba8Unorm => DXGI_FORMAT_R8G8B8A8_UNORM,
        wgpu::TextureFormat::Rgba8UnormSrgb => DXGI_FORMAT_R8G8B8A8_UNORM_SRGB,
        _ => 0,
    }
}

unsafe fn raw_tex_ptr(tex: &wgpu::Texture) -> Option<*mut c_void> {
    let hal_tex = unsafe { tex.as_hal::<wgpu::hal::api::Dx12>() }?;
    let raw = unsafe { hal_tex.raw_resource() };
    debug_assert_eq!(std::mem::size_of_val(raw), std::mem::size_of::<*mut c_void>());
    Some(unsafe { *(raw as *const _ as *const *mut c_void) })
}

impl Streamline {
    pub fn init() -> Option<Self> {
        let cfg = Config::from_args();
        if !cfg.enabled {
            return None;
        }
        if let Ok(backend) = std::env::var("WGPU_BACKEND") {
            if !backend.eq_ignore_ascii_case("dx12") {
                eprintln!("streamline: --dlssg requires DX12 backend (got WGPU_BACKEND={backend}); skipping Streamline");
                return None;
            }
        }
        let exe_dir = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(PathBuf::from))
            .unwrap_or_else(|| PathBuf::from("."));
        // If OptiScaler (dxgi.dll) sits next to the executable, ensure it initializes before
        // sl.interposer.dll loads so its nvngx / dlssg_sm86 / Streamline hooks attach first.
        let local_dxgi = exe_dir.join("dxgi.dll");
        if local_dxgi.exists() {
            let w_dxgi = to_wide(local_dxgi.as_os_str());
            let _ = unsafe { LoadLibraryW(w_dxgi.as_ptr()) };
        }
        let opti_sl = exe_dir.join("OptiScaler").join("streamline");
        let candidates = [
            opti_sl.join("sl.interposer.dll"),
            exe_dir.join("sl.interposer.dll"),
        ];
        let mut module = null_mut();
        let mut loaded_path = None;
        for path in &candidates {
            if !path.exists() {
                continue;
            }
            let wide = to_wide(path.as_os_str());
            module = unsafe {
                LoadLibraryExW(
                    wide.as_ptr(),
                    null_mut(),
                    LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS,
                )
            };
            if module.is_null() {
                module = unsafe { LoadLibraryW(wide.as_ptr()) };
            }
            if !module.is_null() {
                loaded_path = Some(path.clone());
                break;
            }
        }
        if module.is_null() {
            eprintln!("streamline: sl.interposer.dll not found under {} or {}", opti_sl.display(), exe_dir.display());
            return None;
        }

        let sl_init: SlInitFn = unsafe { proc(module, b"slInit\0") }?;
        let sl_shutdown: SlShutdownFn = unsafe { proc(module, b"slShutdown\0") }?;
        let sl_is_feature_supported: SlIsFeatureSupportedFn =
            unsafe { proc(module, b"slIsFeatureSupported\0") }?;
        let sl_set_tag_for_frame: SlSetTagForFrameFn =
            unsafe { proc(module, b"slSetTagForFrame\0") }?;
        let sl_set_constants: SlSetConstantsFn = unsafe { proc(module, b"slSetConstants\0") }?;
        let sl_upgrade_interface: SlUpgradeInterfaceFn =
            unsafe { proc(module, b"slUpgradeInterface\0") }?;
        let sl_get_feature_function: SlGetFeatureFunctionFn =
            unsafe { proc(module, b"slGetFeatureFunction\0") }?;
        let sl_get_new_frame_token: SlGetNewFrameTokenFn =
            unsafe { proc(module, b"slGetNewFrameToken\0") }?;
        let sl_set_d3d_device: SlSetD3DDeviceFn = unsafe { proc(module, b"slSetD3DDevice\0") }?;

        let w_opti_sl = to_wide(opti_sl.as_os_str());
        let w_exe_dir = to_wide(exe_dir.as_os_str());
        let plugin_paths = [w_opti_sl.as_ptr(), w_exe_dir.as_ptr()];
        let features = [K_FEATURE_REFLEX, K_FEATURE_PCL, K_FEATURE_DLSS_G];
        let log_level = if std::env::var_os("MM2_SL_VERBOSE").is_some() {
            K_LOG_LEVEL_VERBOSE
        } else {
            K_LOG_LEVEL_DEFAULT
        };

        let prefs = Preferences {
            base: BaseStructure::new(GUID_PREFERENCES, K_STRUCT_VERSION_1),
            show_console: false,
            log_level,
            paths_to_plugins: plugin_paths.as_ptr(),
            num_paths_to_plugins: plugin_paths.len() as u32,
            path_to_logs_and_data: w_exe_dir.as_ptr(),
            allocate_callback: null(),
            release_callback: null(),
            log_message_callback: Some(sl_log_callback),
            flags: K_PREF_DISABLE_CL_STATE_TRACKING | K_PREF_USE_FRAME_BASED_RESOURCE_TAGGING,
            features_to_load: features.as_ptr(),
            num_features_to_load: features.len() as u32,
            application_id: 0x4D4D_3200,
            engine: K_ENGINE_CUSTOM,
            engine_version: c"0.6.1".as_ptr(),
            project_id: null(),
            render_api: K_RENDER_API_D3D12,
        };

        let r = unsafe { sl_init(&prefs, K_SDK_VERSION) };
        eprintln!(
            "streamline: loaded {} -> slInit={} (dlssg: {}, frames_gen={}, dynamic={})",
            loaded_path.as_ref().unwrap().display(),
            r,
            cfg.enabled,
            cfg.num_frames_to_generate,
            cfg.dynamic
        );
        if r != 0 {
            unsafe { FreeLibrary(module) };
            return None;
        }

        Some(Self {
            module,
            cfg,
            sl_shutdown,
            sl_is_feature_supported,
            sl_set_tag_for_frame,
            sl_set_constants,
            sl_upgrade_interface,
            sl_get_feature_function,
            sl_get_new_frame_token,
            sl_set_d3d_device,
            sl_reflex_set_options: None,
            sl_reflex_sleep: None,
            sl_pcl_set_marker: None,
            sl_dlssg_set_options: None,
            sl_dlssg_get_state: None,
            frame_index: 0,
            frame_token: null_mut(),
            dlssg_active: None,
            last_dlssg_key: None,
            logged_first_state: false,
        })
    }

    /// Hooks the `wgpu_hal::dx12::Instance`'s `IDXGIFactory4` vtable before surface creation.
    pub fn upgrade_factory(&self, instance: &wgpu::Instance) {
        let Some(hal_inst) = (unsafe { instance.as_hal::<wgpu::hal::api::Dx12>() }) else {
            return;
        };
        let raw_factory = unsafe { hal_inst.raw_factory4() };
        debug_assert_eq!(std::mem::size_of_val(raw_factory), std::mem::size_of::<*mut c_void>());
        let orig = unsafe { *(raw_factory as *const _ as *const *mut c_void) };
        let mut ptr = orig;
        let r = unsafe { (self.sl_upgrade_interface)(&mut ptr) };
        eprintln!(
            "streamline: slUpgradeInterface(IDXGIFactory4)={} (in_place={})",
            r,
            ptr == orig
        );
    }

    /// Registers the D3D12 device and resolves Reflex + PCL + DLSS-G feature functions.
    pub fn attach_device(&mut self, device: &wgpu::Device) {
        let Some(hal_dev) = (unsafe { device.as_hal::<wgpu::hal::api::Dx12>() }) else {
            eprintln!("streamline: active wgpu backend is not DX12; disabling DLSS-G");
            return;
        };
        let raw_dev = hal_dev.raw_device();
        debug_assert_eq!(std::mem::size_of_val(raw_dev), std::mem::size_of::<*mut c_void>());
        let raw_ptr = unsafe { *(raw_dev as *const _ as *const *mut c_void) };
        let r_dev = unsafe { (self.sl_set_d3d_device)(raw_ptr) };

        let adapter_info = AdapterInfo {
            base: BaseStructure::new(GUID_ADAPTER_INFO, K_STRUCT_VERSION_1),
            device_luid: null_mut(),
            device_luid_size_in_bytes: 0,
            vk_physical_device: null_mut(),
        };
        let r_sup = unsafe { (self.sl_is_feature_supported)(K_FEATURE_DLSS_G, &adapter_info) };

        let mut fn_ptr: *mut c_void = null_mut();
        if unsafe {
            (self.sl_get_feature_function)(
                K_FEATURE_REFLEX,
                c"slReflexSetOptions".as_ptr(),
                &mut fn_ptr,
            )
        } == 0
            && !fn_ptr.is_null()
        {
            self.sl_reflex_set_options = Some(unsafe { std::mem::transmute_copy(&fn_ptr) });
        }
        fn_ptr = null_mut();
        if unsafe {
            (self.sl_get_feature_function)(
                K_FEATURE_REFLEX,
                c"slReflexSleep".as_ptr(),
                &mut fn_ptr,
            )
        } == 0
            && !fn_ptr.is_null()
        {
            self.sl_reflex_sleep = Some(unsafe { std::mem::transmute_copy(&fn_ptr) });
        }
        fn_ptr = null_mut();
        if unsafe {
            (self.sl_get_feature_function)(K_FEATURE_PCL, c"slPCLSetMarker".as_ptr(), &mut fn_ptr)
        } == 0
            && !fn_ptr.is_null()
        {
            self.sl_pcl_set_marker = Some(unsafe { std::mem::transmute_copy(&fn_ptr) });
        }
        fn_ptr = null_mut();
        if unsafe {
            (self.sl_get_feature_function)(
                K_FEATURE_DLSS_G,
                c"slDLSSGSetOptions".as_ptr(),
                &mut fn_ptr,
            )
        } == 0
            && !fn_ptr.is_null()
        {
            self.sl_dlssg_set_options = Some(unsafe { std::mem::transmute_copy(&fn_ptr) });
        }
        fn_ptr = null_mut();
        if unsafe {
            (self.sl_get_feature_function)(
                K_FEATURE_DLSS_G,
                c"slDLSSGGetState".as_ptr(),
                &mut fn_ptr,
            )
        } == 0
            && !fn_ptr.is_null()
        {
            self.sl_dlssg_get_state = Some(unsafe { std::mem::transmute_copy(&fn_ptr) });
        }

        let r_reflex = if let Some(set_reflex) = self.sl_reflex_set_options {
            let opt = ReflexOptions {
                base: BaseStructure::new(GUID_REFLEX_OPTIONS, K_STRUCT_VERSION_1),
                mode: K_REFLEX_MODE_LOW_LATENCY,
                frame_limit_us: 0,
                use_markers_to_optimize: false,
                virtual_key: 0,
                id_thread: 0,
            };
            unsafe { set_reflex(&opt) }
        } else {
            -1
        };

        eprintln!(
            "streamline: setD3DDevice={r_dev}, dlssgSupported={r_sup}, reflexSetOptions={r_reflex}, funcs=(dlssg:{}, pcl:{})",
            self.sl_dlssg_set_options.is_some(),
            self.sl_pcl_set_marker.is_some(),
        );
    }

    pub fn on_surface_configured(&self, surface: &wgpu::Surface<'_>) {
        if let Some(hal_surf) = unsafe { surface.as_hal::<wgpu::hal::api::Dx12>() } {
            if let Some(sc) = hal_surf.swap_chain() {
                debug_assert_eq!(std::mem::size_of_val(&sc), std::mem::size_of::<*mut c_void>());
                let orig = unsafe { *(&sc as *const _ as *const *mut c_void) };
                let mut ptr = orig;
                let r = unsafe { (self.sl_upgrade_interface)(&mut ptr) };
                eprintln!(
                    "streamline: swapchain configured ({orig:?}), slUpgradeInterface={r} (in_place={})",
                    ptr == orig
                );
            }
        }
    }

    pub fn begin_frame(&mut self) {
        self.frame_index = self.frame_index.wrapping_add(1);
        let mut token = null_mut();
        if unsafe { (self.sl_get_new_frame_token)(&mut token, &self.frame_index) } == 0 {
            self.frame_token = token;
        } else {
            self.frame_token = null_mut();
        }
        if !self.frame_token.is_null() {
            if let Some(sleep) = self.sl_reflex_sleep {
                unsafe { sleep(self.frame_token) };
            }
            if let Some(pcl) = self.sl_pcl_set_marker {
                unsafe { pcl(K_PCL_SIMULATION_START, self.frame_token) };
            }
        }
    }

    pub fn end_simulation_begin_render(&self) {
        if !self.frame_token.is_null() {
            if let Some(pcl) = self.sl_pcl_set_marker {
                unsafe {
                    pcl(K_PCL_SIMULATION_END, self.frame_token);
                    pcl(K_PCL_RENDER_SUBMIT_START, self.frame_token);
                }
            }
        }
    }

    pub fn prepare_present(&mut self, inputs: Option<FrameInputs<'_>>) {
        let token = self.frame_token;
        if token.is_null() {
            return;
        }
        let vp = ViewportHandle {
            base: BaseStructure::new(GUID_VIEWPORT_HANDLE, K_STRUCT_VERSION_1),
            value: 0,
        };

        let Some(inputs) = inputs else {
            self.set_dlssg_mode(&vp, false, None);
            return;
        };

        let view_inv = inputs.view.inverse();
        let right = view_inv.x_axis.truncate().to_array();
        let up = view_inv.y_axis.truncate().to_array();
        let fwd = (-view_inv.z_axis.truncate()).to_array();

        let view_proj = inputs.proj * inputs.view;
        let clip_to_prev = inputs.prev_view_proj * view_proj.inverse();
        let prev_to_clip = clip_to_prev.inverse();

        let consts = Constants {
            base: BaseStructure::new(GUID_CONSTANTS, K_STRUCT_VERSION_2),
            camera_view_to_clip: inputs.proj.to_cols_array_2d(),
            clip_to_camera_view: inputs.proj.inverse().to_cols_array_2d(),
            clip_to_lens_clip: Mat4::IDENTITY.to_cols_array_2d(),
            clip_to_prev_clip: clip_to_prev.to_cols_array_2d(),
            prev_clip_to_clip: prev_to_clip.to_cols_array_2d(),
            jitter_offset: inputs.jitter,
            mvec_scale: [1.0, 1.0],
            camera_pinhole_offset: [0.0, 0.0],
            camera_pos: inputs.camera_pos,
            camera_up: up,
            camera_right: right,
            camera_fwd: fwd,
            camera_near: inputs.camera_near,
            camera_far: inputs.camera_far,
            camera_fov: inputs.camera_fov,
            camera_aspect_ratio: inputs.camera_aspect,
            motion_vectors_invalid_value: K_INVALID_FLOAT,
            depth_inverted: K_BOOL_FALSE,
            camera_motion_included: K_BOOL_TRUE,
            motion_vectors_3d: K_BOOL_FALSE,
            reset: if inputs.reset { K_BOOL_TRUE } else { K_BOOL_FALSE },
            orthographic_projection: K_BOOL_FALSE,
            motion_vectors_dilated: K_BOOL_FALSE,
            motion_vectors_jittered: K_BOOL_FALSE,
            min_relative_linear_depth_object_separation: 40.0,
        };
        unsafe { (self.sl_set_constants)(&consts, token, &vp) };

        if let (Some(d_ptr), Some(m_ptr), Some(h_ptr)) = unsafe {
            (
                raw_tex_ptr(inputs.depth),
                raw_tex_ptr(inputs.mvec),
                raw_tex_ptr(inputs.hudless),
            )
        } {
            let mut r_depth = Resource::tex2d(
                d_ptr,
                inputs.depth_state,
                inputs.mvec_width,
                inputs.mvec_height,
                format_dxgi(inputs.depth.format()),
            );
            let mut r_mvec = Resource::tex2d(
                m_ptr,
                inputs.mvec_state,
                inputs.mvec_width,
                inputs.mvec_height,
                format_dxgi(inputs.mvec.format()),
            );
            let mut r_hudless = Resource::tex2d(
                h_ptr,
                inputs.hudless_state,
                inputs.color_width,
                inputs.color_height,
                format_dxgi(inputs.hudless.format()),
            );
            let mv_ext = Extent {
                top: 0,
                left: 0,
                width: inputs.mvec_width,
                height: inputs.mvec_height,
            };
            let color_ext = Extent {
                top: 0,
                left: 0,
                width: inputs.color_width,
                height: inputs.color_height,
            };
            let tags = [
                ResourceTag {
                    base: BaseStructure::new(GUID_RESOURCE_TAG, K_STRUCT_VERSION_1),
                    resource: &mut r_depth,
                    ty: K_BUFFER_TYPE_DEPTH,
                    lifecycle: K_LIFECYCLE_VALID_UNTIL_PRESENT,
                    extent: mv_ext,
                },
                ResourceTag {
                    base: BaseStructure::new(GUID_RESOURCE_TAG, K_STRUCT_VERSION_1),
                    resource: &mut r_mvec,
                    ty: K_BUFFER_TYPE_MOTION_VECTORS,
                    lifecycle: K_LIFECYCLE_VALID_UNTIL_PRESENT,
                    extent: mv_ext,
                },
                ResourceTag {
                    base: BaseStructure::new(GUID_RESOURCE_TAG, K_STRUCT_VERSION_1),
                    resource: &mut r_hudless,
                    ty: K_BUFFER_TYPE_HUD_LESS_COLOR,
                    lifecycle: K_LIFECYCLE_VALID_UNTIL_PRESENT,
                    extent: color_ext,
                },
            ];
            unsafe {
                (self.sl_set_tag_for_frame)(
                    token,
                    &vp,
                    tags.as_ptr(),
                    tags.len() as u32,
                    null_mut(),
                );
            }
            self.set_dlssg_mode(&vp, inputs.racing, Some(&inputs));
        }
    }

    fn set_dlssg_mode(&mut self, vp: &ViewportHandle, on: bool, inputs: Option<&FrameInputs<'_>>) {
        let Some(set_opt) = self.sl_dlssg_set_options else {
            return;
        };
        let mode = if !on {
            K_DLSSG_MODE_OFF
        } else if self.cfg.dynamic {
            K_DLSSG_MODE_DYNAMIC
        } else {
            K_DLSSG_MODE_ON
        };
        let cw = inputs.map_or(0, |i| i.color_width);
        let ch = inputs.map_or(0, |i| i.color_height);
        let mw = inputs.map_or(0, |i| i.mvec_width);
        let mh = inputs.map_or(0, |i| i.mvec_height);
        let key = (on, mode, cw, ch, mw, mh);
        if self.last_dlssg_key == Some(key) {
            return;
        }
        let opt = DLSSGOptions {
            base: BaseStructure::new(GUID_DLSSG_OPTIONS, K_STRUCT_VERSION_5),
            mode,
            num_frames_to_generate: self.cfg.num_frames_to_generate,
            flags: 0,
            dynamic_res_width: 0,
            dynamic_res_height: 0,
            num_back_buffers: 3,
            mvec_depth_width: mw,
            mvec_depth_height: mh,
            color_width: cw,
            color_height: ch,
            color_buffer_format: inputs.map_or(0, |i| format_dxgi(i.hudless.format())),
            mvec_buffer_format: inputs.map_or(0, |i| format_dxgi(i.mvec.format())),
            depth_buffer_format: inputs.map_or(0, |i| format_dxgi(i.depth.format())),
            hud_less_buffer_format: inputs.map_or(0, |i| format_dxgi(i.hudless.format())),
            ui_buffer_format: 0,
            on_error_callback: null(),
            b_reserved_15: K_BOOL_INVALID,
            queue_parallelism_mode: 0,
            enable_user_interface_recomposition: K_BOOL_FALSE,
            dynamic_target_frame_rate: 0.0,
        };
        let r = unsafe { set_opt(vp, &opt) };
        self.last_dlssg_key = Some(key);
        if self.dlssg_active != Some(on) {
            self.dlssg_active = Some(on);
            eprintln!("streamline: slDLSSGSetOptions(on={on}, mode={mode})={r}");
        }
    }

    pub fn end_submit_begin_present(&self) {
        if !self.frame_token.is_null() {
            if let Some(pcl) = self.sl_pcl_set_marker {
                unsafe {
                    pcl(K_PCL_RENDER_SUBMIT_END, self.frame_token);
                    pcl(K_PCL_PRESENT_START, self.frame_token);
                }
            }
        }
    }

    pub fn end_present(&mut self) {
        if !self.frame_token.is_null() {
            if let Some(pcl) = self.sl_pcl_set_marker {
                unsafe { pcl(K_PCL_PRESENT_END, self.frame_token) };
            }
        }
        if self.dlssg_active == Some(true)
            && (!self.logged_first_state || self.frame_index % 600 == 30)
        {
            if let Some(get_state) = self.sl_dlssg_get_state {
                let vp = ViewportHandle {
                    base: BaseStructure::new(GUID_VIEWPORT_HANDLE, K_STRUCT_VERSION_1),
                    value: 0,
                };
                let mut state = DLSSGState {
                    base: BaseStructure::new(GUID_DLSSG_STATE, K_STRUCT_VERSION_4),
                    estimated_vram_usage_in_bytes: 0,
                    status: 0,
                    min_width_or_height: 0,
                    num_frames_actually_presented: 0,
                    num_frames_to_generate_max: 0,
                    b_reserved_4: K_BOOL_INVALID,
                    b_is_vsync_support_available: K_BOOL_INVALID,
                    inputs_processing_completion_fence: null_mut(),
                    last_present_inputs_processing_completion_fence_value: 0,
                    b_is_dynamic_mfg_supported: K_BOOL_INVALID,
                };
                let r = unsafe { get_state(&vp, &mut state, null()) };
                eprintln!(
                    "streamline: DLSSGState(frame={})={r} status={} max_gen={} presented={} dynamic_mfg={} vram_mb={}",
                    self.frame_index,
                    state.status,
                    state.num_frames_to_generate_max,
                    state.num_frames_actually_presented,
                    state.b_is_dynamic_mfg_supported,
                    state.estimated_vram_usage_in_bytes / (1024 * 1024),
                );
                self.logged_first_state = true;
            }
        }
    }
}

impl Drop for Streamline {
    fn drop(&mut self) {
        if let Some(set_opt) = self.sl_dlssg_set_options {
            let vp = ViewportHandle {
                base: BaseStructure::new(GUID_VIEWPORT_HANDLE, K_STRUCT_VERSION_1),
                value: 0,
            };
            let opt = DLSSGOptions {
                base: BaseStructure::new(GUID_DLSSG_OPTIONS, K_STRUCT_VERSION_5),
                mode: K_DLSSG_MODE_OFF,
                num_frames_to_generate: 1,
                flags: 0,
                dynamic_res_width: 0,
                dynamic_res_height: 0,
                num_back_buffers: 0,
                mvec_depth_width: 0,
                mvec_depth_height: 0,
                color_width: 0,
                color_height: 0,
                color_buffer_format: 0,
                mvec_buffer_format: 0,
                depth_buffer_format: 0,
                hud_less_buffer_format: 0,
                ui_buffer_format: 0,
                on_error_callback: null(),
                b_reserved_15: K_BOOL_INVALID,
                queue_parallelism_mode: 0,
                enable_user_interface_recomposition: K_BOOL_FALSE,
                dynamic_target_frame_rate: 0.0,
            };
            unsafe { set_opt(&vp, &opt) };
        }
        unsafe {
            (self.sl_shutdown)();
            FreeLibrary(self.module);
        }
    }
}
