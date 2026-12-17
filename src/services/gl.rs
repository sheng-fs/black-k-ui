//! Runtime-loaded EGL + GLES3 bindings used by the GPU renderer.
//!
//! `libEGL`, `libGLESv2` and `libgbm` are resolved with `dlopen`, so the binary
//! builds and runs without any graphics development packages. When one of the
//! libraries (or a context) is missing the caller falls back to the software
//! rasterizer.

use std::ffi::{CStr, CString, c_char, c_float, c_int, c_uint, c_void};
use std::fs::File;
use std::os::fd::AsRawFd;
use std::ptr::null_mut;

use anyhow::{Result, anyhow, bail};

const EGL_PLATFORM_GBM_KHR: c_uint = 0x31D7;
const EGL_OPENGL_ES_API: c_uint = 0x30A0;
const EGL_NONE: c_int = 0x3038;
const EGL_SURFACE_TYPE: c_int = 0x3033;
const EGL_WINDOW_BIT: c_int = 0x0004;
const EGL_RENDERABLE_TYPE: c_int = 0x3040;
const EGL_OPENGL_ES3_BIT: c_int = 0x0040;
const EGL_RED_SIZE: c_int = 0x3024;
const EGL_GREEN_SIZE: c_int = 0x3023;
const EGL_BLUE_SIZE: c_int = 0x3022;
const EGL_ALPHA_SIZE: c_int = 0x3021;
const EGL_CONTEXT_CLIENT_VERSION: c_int = 0x3098;
const EGL_WIDTH: c_int = 0x3057;
const EGL_HEIGHT: c_int = 0x3056;

const GL_VENDOR: c_uint = 0x1F00;
const GL_RENDERER: c_uint = 0x1F01;
const GL_VERSION: c_uint = 0x1F02;

type EglGetProcAddress = unsafe extern "C" fn(*const c_char) -> *const c_void;
type EglGetPlatformDisplay =
    unsafe extern "C" fn(c_uint, *mut c_void, *const c_void) -> *mut c_void;
type EglInitialize = unsafe extern "C" fn(*mut c_void, *mut c_int, *mut c_int) -> c_uint;
type EglBindApi = unsafe extern "C" fn(c_uint) -> c_uint;
type EglChooseConfig =
    unsafe extern "C" fn(*mut c_void, *const c_int, *mut *mut c_void, c_int, *mut c_int) -> c_uint;
type EglCreateContext =
    unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void, *const c_int) -> *mut c_void;
type EglMakeCurrent =
    unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void, *mut c_void) -> c_uint;
type EglCreatePbufferSurface =
    unsafe extern "C" fn(*mut c_void, *mut c_void, *const c_int) -> *mut c_void;
type EglDestroySurface = unsafe extern "C" fn(*mut c_void, *mut c_void) -> c_uint;
type EglDestroyContext = unsafe extern "C" fn(*mut c_void, *mut c_void) -> c_uint;
type EglTerminate = unsafe extern "C" fn(*mut c_void) -> c_uint;
type GbmCreateDevice = unsafe extern "C" fn(c_int) -> *mut c_void;
type GbmDeviceDestroy = unsafe extern "C" fn(*mut c_void);

macro_rules! declare_gl {
    ($( $field:ident : $ty:ty ),* $(,)?) => {
        #[allow(non_snake_case, clippy::too_many_arguments)]
        #[derive(Clone, Copy)]
        pub struct GlFns {
            $( pub $field: $ty, )*
        }

        impl GlFns {
            #[allow(non_snake_case)]
            unsafe fn load(
                egl_get_proc: EglGetProcAddress,
                lib: *mut c_void,
            ) -> Option<Self> {
                $(
                    let $field = unsafe {
                        let name = CString::new(stringify!($field)).ok()?;
                        let addr = proc_addr(egl_get_proc, lib, &name);
                        if addr.is_null() {
                            return None;
                        }
                        std::mem::transmute::<*const c_void, $ty>(addr)
                    };
                )*
                Some(Self { $( $field, )* })
            }
        }
    };
}

declare_gl! {
    glGetString: unsafe extern "C" fn(c_uint) -> *const c_char,
    glGenTextures: unsafe extern "C" fn(c_int, *mut c_uint),
    glDeleteTextures: unsafe extern "C" fn(c_int, *const c_uint),
    glBindTexture: unsafe extern "C" fn(c_uint, c_uint),
    glActiveTexture: unsafe extern "C" fn(c_uint),
    glTexImage2D: unsafe extern "C" fn(c_uint, c_int, c_int, c_int, c_int, c_int, c_uint, c_uint, *const c_void),
    glTexSubImage2D: unsafe extern "C" fn(c_uint, c_int, c_int, c_int, c_int, c_int, c_uint, c_uint, *const c_void),
    glTexParameteri: unsafe extern "C" fn(c_uint, c_uint, c_int),
    glPixelStorei: unsafe extern "C" fn(c_uint, c_int),
    glGenFramebuffers: unsafe extern "C" fn(c_int, *mut c_uint),
    glDeleteFramebuffers: unsafe extern "C" fn(c_int, *const c_uint),
    glBindFramebuffer: unsafe extern "C" fn(c_uint, c_uint),
    glFramebufferTexture2D: unsafe extern "C" fn(c_uint, c_uint, c_uint, c_uint, c_int),
    glCheckFramebufferStatus: unsafe extern "C" fn(c_uint) -> c_uint,
    glViewport: unsafe extern "C" fn(c_int, c_int, c_int, c_int),
    glScissor: unsafe extern "C" fn(c_int, c_int, c_int, c_int),
    glEnable: unsafe extern "C" fn(c_uint),
    glDisable: unsafe extern "C" fn(c_uint),
    glBlendFunc: unsafe extern "C" fn(c_uint, c_uint),
    glClearColor: unsafe extern "C" fn(c_float, c_float, c_float, c_float),
    glClear: unsafe extern "C" fn(c_uint),
    glFinish: unsafe extern "C" fn(),
    glReadPixels: unsafe extern "C" fn(c_int, c_int, c_int, c_int, c_uint, c_uint, *mut c_void),
    glCreateShader: unsafe extern "C" fn(c_uint) -> c_uint,
    glShaderSource: unsafe extern "C" fn(c_uint, c_int, *const *const c_char, *const c_int),
    glCompileShader: unsafe extern "C" fn(c_uint),
    glGetShaderiv: unsafe extern "C" fn(c_uint, c_uint, *mut c_int),
    glGetShaderInfoLog: unsafe extern "C" fn(c_uint, c_int, *mut c_int, *mut c_char),
    glDeleteShader: unsafe extern "C" fn(c_uint),
    glCreateProgram: unsafe extern "C" fn() -> c_uint,
    glAttachShader: unsafe extern "C" fn(c_uint, c_uint),
    glLinkProgram: unsafe extern "C" fn(c_uint),
    glGetProgramiv: unsafe extern "C" fn(c_uint, c_uint, *mut c_int),
    glGetProgramInfoLog: unsafe extern "C" fn(c_uint, c_int, *mut c_int, *mut c_char),
    glUseProgram: unsafe extern "C" fn(c_uint),
    glDeleteProgram: unsafe extern "C" fn(c_uint),
    glGetUniformLocation: unsafe extern "C" fn(c_uint, *const c_char) -> c_int,
    glUniform1i: unsafe extern "C" fn(c_int, c_int),
    glUniform2f: unsafe extern "C" fn(c_int, c_float, c_float),
    glGenBuffers: unsafe extern "C" fn(c_int, *mut c_uint),
    glDeleteBuffers: unsafe extern "C" fn(c_int, *const c_uint),
    glBindBuffer: unsafe extern "C" fn(c_uint, c_uint),
    glBufferData: unsafe extern "C" fn(c_uint, isize, *const c_void, c_uint),
    glGenVertexArrays: unsafe extern "C" fn(c_int, *mut c_uint),
    glDeleteVertexArrays: unsafe extern "C" fn(c_int, *const c_uint),
    glBindVertexArray: unsafe extern "C" fn(c_uint),
    glEnableVertexAttribArray: unsafe extern "C" fn(c_uint),
    glVertexAttribPointer: unsafe extern "C" fn(c_uint, c_int, c_uint, u8, c_int, *const c_void),
    glDrawElements: unsafe extern "C" fn(c_uint, c_int, c_uint, *const c_void),
}

unsafe fn proc_addr(
    egl_get_proc: EglGetProcAddress,
    lib: *mut c_void,
    name: &CStr,
) -> *const c_void {
    let direct = unsafe { egl_get_proc(name.as_ptr()) };
    if !direct.is_null() {
        return direct;
    }
    unsafe { libc::dlsym(lib, name.as_ptr()) }
}

unsafe fn open_lib(names: &[&CStr]) -> Option<*mut c_void> {
    for name in names {
        let handle = unsafe { libc::dlopen(name.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
        if !handle.is_null() {
            return Some(handle);
        }
    }
    None
}

unsafe fn sym<T: Copy>(handle: *mut c_void, name: &CStr) -> Option<T> {
    let ptr = unsafe { libc::dlsym(handle, name.as_ptr()) } as *const c_void;
    if ptr.is_null() {
        None
    } else {
        Some(unsafe { std::mem::transmute_copy::<*const c_void, T>(&ptr) })
    }
}

/// Driver reported by the current EGL context.
#[derive(Clone, Debug)]
pub struct GlInfo {
    pub vendor: String,
    pub renderer: String,
    pub version: String,
}

impl GlInfo {
    /// True for Mesa's CPU fallbacks (llvmpipe / softpipe / swrast), where the
    /// hand-written CPU rasterizer is usually faster than going through GL.
    pub fn is_software(&self) -> bool {
        let renderer = self.renderer.to_ascii_lowercase();
        renderer.contains("llvmpipe")
            || renderer.contains("softpipe")
            || renderer.contains("swrast")
    }
}

fn gl_string(get_string: unsafe extern "C" fn(c_uint) -> *const c_char, name: c_uint) -> String {
    unsafe {
        let ptr = get_string(name);
        if ptr.is_null() {
            String::new()
        } else {
            CStr::from_ptr(ptr).to_string_lossy().into_owned()
        }
    }
}

/// An EGL context on top of a GBM device opened from a DRM node.
///
/// Rendering happens into an offscreen framebuffer owned by the renderer, so
/// no window surface is required (`EGL_KHR_surfaceless_context`); a 1×1 pbuffer
/// is created as a fallback when the driver insists on one.
pub struct GlContext {
    egl_lib: *mut c_void,
    gles_lib: *mut c_void,
    gbm_lib: *mut c_void,
    gbm_dev: *mut c_void,
    _fd: File,
    display: *mut c_void,
    context: *mut c_void,
    surface: *mut c_void,
    egl_make_current: EglMakeCurrent,
    egl_destroy_context: EglDestroyContext,
    egl_destroy_surface: EglDestroySurface,
    egl_terminate: EglTerminate,
    gbm_device_destroy: GbmDeviceDestroy,
    pub gl: GlFns,
    pub info: GlInfo,
}

impl GlContext {
    pub fn new(card_path: &str) -> Result<Self> {
        let fd = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(card_path)
            .map_err(|err| anyhow!("open {card_path}: {err}"))?;

        let gbm_lib = unsafe { open_lib(&[c"libgbm.so.1", c"libgbm.so"]) }
            .ok_or_else(|| anyhow!("libgbm not found"))?;
        let gbm_create: GbmCreateDevice = unsafe { sym(gbm_lib, c"gbm_create_device") }
            .ok_or_else(|| anyhow!("gbm_create_device"))?;
        let gbm_device_destroy: GbmDeviceDestroy = unsafe { sym(gbm_lib, c"gbm_device_destroy") }
            .ok_or_else(|| anyhow!("gbm_device_destroy"))?;
        let gbm_dev = unsafe { gbm_create(fd.as_raw_fd()) };
        if gbm_dev.is_null() {
            bail!("gbm_create_device failed for {card_path}");
        }

        let egl_lib = unsafe { open_lib(&[c"libEGL.so.1", c"libEGL.so"]) }
            .ok_or_else(|| anyhow!("libEGL not found"))?;
        let get_proc: EglGetProcAddress = unsafe { sym(egl_lib, c"eglGetProcAddress") }
            .ok_or_else(|| anyhow!("eglGetProcAddress"))?;

        let platform_display: EglGetPlatformDisplay = unsafe {
            let addr = proc_addr(get_proc, egl_lib, c"eglGetPlatformDisplayEXT");
            let addr = if addr.is_null() {
                libc::dlsym(egl_lib, c"eglGetPlatformDisplay".as_ptr())
            } else {
                addr
            };
            if addr.is_null() {
                bail!("eglGetPlatformDisplay unavailable");
            }
            std::mem::transmute::<*const c_void, EglGetPlatformDisplay>(addr)
        };

        let display = unsafe { platform_display(EGL_PLATFORM_GBM_KHR, gbm_dev, std::ptr::null()) };
        if display.is_null() {
            bail!("eglGetPlatformDisplay(GBM) returned no display");
        }

        let egl_initialize: EglInitialize =
            unsafe { sym(egl_lib, c"eglInitialize") }.ok_or_else(|| anyhow!("eglInitialize"))?;
        let (mut major, mut minor) = (0, 0);
        if unsafe { egl_initialize(display, &mut major, &mut minor) } == 0 {
            bail!("eglInitialize failed");
        }

        let egl_bind_api: EglBindApi =
            unsafe { sym(egl_lib, c"eglBindAPI") }.ok_or_else(|| anyhow!("eglBindAPI"))?;
        if unsafe { egl_bind_api(EGL_OPENGL_ES_API) } == 0 {
            bail!("eglBindAPI(OpenGL ES) failed");
        }

        let egl_choose_config: EglChooseConfig = unsafe { sym(egl_lib, c"eglChooseConfig") }
            .ok_or_else(|| anyhow!("eglChooseConfig"))?;
        let attrs = [
            EGL_SURFACE_TYPE,
            EGL_WINDOW_BIT,
            EGL_RENDERABLE_TYPE,
            EGL_OPENGL_ES3_BIT,
            EGL_RED_SIZE,
            8,
            EGL_GREEN_SIZE,
            8,
            EGL_BLUE_SIZE,
            8,
            EGL_ALPHA_SIZE,
            8,
            EGL_NONE,
        ];
        let mut config: *mut c_void = null_mut();
        let mut count = 0;
        unsafe { egl_choose_config(display, attrs.as_ptr(), &mut config, 1, &mut count) };
        if count == 0 || config.is_null() {
            bail!("no EGL config with ES3 + pbuffer support");
        }

        let egl_create_context: EglCreateContext = unsafe { sym(egl_lib, c"eglCreateContext") }
            .ok_or_else(|| anyhow!("eglCreateContext"))?;
        let context_attrs = [EGL_CONTEXT_CLIENT_VERSION, 3, EGL_NONE];
        let context =
            unsafe { egl_create_context(display, config, null_mut(), context_attrs.as_ptr()) };
        if context.is_null() {
            bail!("eglCreateContext(ES3) failed");
        }

        let egl_make_current: EglMakeCurrent =
            unsafe { sym(egl_lib, c"eglMakeCurrent") }.ok_or_else(|| anyhow!("eglMakeCurrent"))?;
        let mut surface: *mut c_void = null_mut();
        if unsafe { egl_make_current(display, surface, surface, context) } == 0 {
            let egl_create_pbuffer: EglCreatePbufferSurface =
                unsafe { sym(egl_lib, c"eglCreatePbufferSurface") }
                    .ok_or_else(|| anyhow!("eglCreatePbufferSurface"))?;
            let pbuffer_attrs = [EGL_WIDTH, 1, EGL_HEIGHT, 1, EGL_NONE];
            surface = unsafe { egl_create_pbuffer(display, config, pbuffer_attrs.as_ptr()) };
            if surface.is_null()
                || unsafe { egl_make_current(display, surface, surface, context) } == 0
            {
                bail!("eglMakeCurrent failed");
            }
        }

        let egl_destroy_context: EglDestroyContext = unsafe { sym(egl_lib, c"eglDestroyContext") }
            .ok_or_else(|| anyhow!("eglDestroyContext"))?;
        let egl_destroy_surface: EglDestroySurface = unsafe { sym(egl_lib, c"eglDestroySurface") }
            .ok_or_else(|| anyhow!("eglDestroySurface"))?;
        let egl_terminate: EglTerminate =
            unsafe { sym(egl_lib, c"eglTerminate") }.ok_or_else(|| anyhow!("eglTerminate"))?;

        let gles_lib = unsafe { open_lib(&[c"libGLESv2.so.2", c"libGLESv2.so"]) }
            .ok_or_else(|| anyhow!("libGLESv2 not found"))?;
        let gl = unsafe { GlFns::load(get_proc, gles_lib) }
            .ok_or_else(|| anyhow!("missing GLES3 entry points"))?;
        let info = GlInfo {
            vendor: gl_string(gl.glGetString, GL_VENDOR),
            renderer: gl_string(gl.glGetString, GL_RENDERER),
            version: gl_string(gl.glGetString, GL_VERSION),
        };

        Ok(Self {
            egl_lib,
            gles_lib,
            gbm_lib,
            gbm_dev,
            _fd: fd,
            display,
            context,
            surface,
            egl_make_current,
            egl_destroy_context,
            egl_destroy_surface,
            egl_terminate,
            gbm_device_destroy,
            gl,
            info,
        })
    }

    /// Makes this context current on the calling thread.
    pub fn make_current(&self) {
        unsafe {
            let _ = (self.egl_make_current)(self.display, self.surface, self.surface, self.context);
        }
    }
}

impl Drop for GlContext {
    fn drop(&mut self) {
        unsafe {
            let _ = (self.egl_make_current)(self.display, null_mut(), null_mut(), null_mut());
            if !self.surface.is_null() {
                let _ = (self.egl_destroy_surface)(self.display, self.surface);
            }
            if !self.context.is_null() {
                let _ = (self.egl_destroy_context)(self.display, self.context);
            }
            if !self.display.is_null() {
                let _ = (self.egl_terminate)(self.display);
            }
            if !self.gbm_dev.is_null() {
                (self.gbm_device_destroy)(self.gbm_dev);
            }
            libc::dlclose(self.gles_lib);
            libc::dlclose(self.egl_lib);
            libc::dlclose(self.gbm_lib);
        }
    }
}

/// Initialises EGL on `card_path` and reports the driver, tearing it down again.
pub fn probe(card_path: &str) -> Result<GlInfo> {
    let context = GlContext::new(card_path)?;
    Ok(context.info.clone())
}
