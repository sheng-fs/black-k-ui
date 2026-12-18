//! Minimal in-process Wayland compositor.
//!
//! Implements enough of the core protocol and stable xdg-shell to run shm
//! clients: `wl_compositor`, `wl_shm`, `wl_seat`, `wl_output`, `xdg_wm_base`
//! (toplevels + popups) and `xwayland_shell_v1` so Xwayland can connect.
//! Client buffers are copied into shared RGBA images that the HUD renders
//! into the centre column; keyboard and pointer events are fed back through
//! `wl_seat`, with an xkb keymap generated from libxkbcommon.
//!
//! Deliberately missing for now: dmabuf/EGL, subsurfaces, data devices,
//! frame throttling and server-side decorations.

use std::collections::HashMap;
use std::ffi::CStr;
use std::os::fd::{AsFd, AsRawFd, FromRawFd, OwnedFd};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;

use wayland_protocols::xdg::shell::server::{
    xdg_popup, xdg_positioner, xdg_surface, xdg_toplevel, xdg_wm_base,
};
use wayland_protocols::xwayland::shell::v1::server::{xwayland_shell_v1, xwayland_surface_v1};
use wayland_server::backend::{ClientData, ObjectId};
use wayland_server::protocol::{
    wl_buffer, wl_callback, wl_compositor, wl_keyboard, wl_output, wl_pointer, wl_region, wl_seat,
    wl_shm, wl_shm_pool, wl_surface,
};
use wayland_server::{
    DataInit, Dispatch, Display, DisplayHandle, GlobalDispatch, ListeningSocket, New, Resource,
};

/// A mapped client window as seen by the HUD.
pub struct Window {
    pub id: u64,
    pub title: String,
    pub width: u32,
    pub height: u32,
    /// RGBA8888, top-down.
    pub pixels: Vec<u8>,
    pub version: u64,
    /// Popups are drawn on top of their parent instead of being tiled.
    pub overlay: Option<Overlay>,
}

#[derive(Clone, Copy, Debug)]
pub struct Overlay {
    pub parent: u64,
    /// Offset relative to the parent surface, in parent pixels.
    pub dx: i32,
    pub dy: i32,
}

#[derive(Clone, Copy, Debug)]
pub struct WindowLayout {
    pub id: u64,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    /// Client pixels per HUD logical pixel, used to map pointer positions
    /// back into the (native-resolution) client surface.
    pub pixel_ratio: f32,
}

/// Input events from the HUD towards the focused client.
pub enum WlInput {
    Key {
        code: u32,
        pressed: bool,
        time: u32,
    },
    /// Depressed modifier mask (shift=1, ctrl=4, alt=8, super=64).
    Modifiers {
        mask: u32,
    },
    PointerMotion {
        x: f32,
        y: f32,
    },
    PointerButton {
        button: u32,
        pressed: bool,
    },
    PointerAxis {
        value: f32,
    },
    Focus(Option<u64>),
}

pub struct Shared {
    windows: Mutex<Vec<Window>>,
    inputs: Mutex<Vec<WlInput>>,
    layout: Mutex<Vec<WindowLayout>>,
    closes: Mutex<Vec<u64>>,
    next_id: AtomicU64,
    exit: AtomicBool,
}

#[derive(Clone, Debug)]
pub struct WindowInfo {
    pub id: u64,
    pub title: String,
    pub width: u32,
    pub height: u32,
    pub version: u64,
    pub overlay: Option<Overlay>,
}

pub struct Wayland {
    shared: Arc<Shared>,
}

impl Wayland {
    /// Start the compositor thread; returns `None` when the socket cannot be
    /// created, in which case the rest of the HUD keeps working.
    pub fn start() -> Option<Self> {
        let runtime_dir = match std::env::var("XDG_RUNTIME_DIR") {
            Ok(dir) if !dir.is_empty() => dir,
            _ => {
                let dir = format!("/tmp/blackk-runtime-{}", unsafe { libc::getuid() });
                let _ = std::fs::create_dir_all(&dir);
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
                dir
            }
        };
        // Children (the terminal shell) inherit these, so clients can connect.
        unsafe {
            std::env::set_var("XDG_RUNTIME_DIR", &runtime_dir);
            std::env::set_var("WAYLAND_DISPLAY", "wayland-1");
            std::env::set_var("DISPLAY", ":0");
        }

        let socket = match ListeningSocket::bind("wayland-1") {
            Ok(socket) => socket,
            Err(err) => {
                eprintln!("[wl] failed to bind wayland-1: {err}");
                return None;
            }
        };
        println!("[wl] listening on {runtime_dir}/wayland-1");

        let shared = Arc::new(Shared {
            windows: Mutex::new(Vec::new()),
            inputs: Mutex::new(Vec::new()),
            layout: Mutex::new(Vec::new()),
            closes: Mutex::new(Vec::new()),
            next_id: AtomicU64::new(1),
            exit: AtomicBool::new(false),
        });

        let thread_shared = Arc::clone(&shared);
        thread::Builder::new()
            .name("wayland".into())
            .spawn(move || {
                if let Err(err) = run(socket, Arc::clone(&thread_shared)) {
                    eprintln!("[wl] compositor stopped: {err}");
                }
            })
            .ok()?;

        spawn_xwayland(&runtime_dir);

        Some(Self { shared })
    }

    pub fn has_windows(&self) -> bool {
        self.shared
            .windows
            .lock()
            .map(|windows| {
                windows.iter().any(|window| {
                    // Helper surfaces (openbox/xcompmgr) are 1x1; only real
                    // client windows count for focus and input routing.
                    window.overlay.is_none() && window.width >= 32 && window.height >= 32
                })
            })
            .unwrap_or(false)
    }

    pub fn window_infos(&self) -> Vec<WindowInfo> {
        self.shared
            .windows
            .lock()
            .map(|windows| {
                windows
                    .iter()
                    .filter(|window| window.width > 0 && window.height > 0)
                    .map(|window| WindowInfo {
                        id: window.id,
                        title: window.title.clone(),
                        width: window.width,
                        height: window.height,
                        version: window.version,
                        overlay: window.overlay,
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Copy the latest committed pixels (only call when the version changed).
    pub fn copy_pixels(&self, id: u64) -> Option<(u32, u32, Vec<u8>)> {
        let windows = self.shared.windows.lock().ok()?;
        let window = windows.iter().find(|window| window.id == id)?;
        Some((window.width, window.height, window.pixels.clone()))
    }

    pub fn submit(&self, input: WlInput) {
        if let Ok(mut queue) = self.shared.inputs.lock() {
            queue.push(input);
        }
    }

    pub fn set_layout(&self, layout: Vec<WindowLayout>) {
        if let Ok(mut current) = self.shared.layout.lock() {
            *current = layout;
        }
    }

    /// Asks the client to close a toplevel (xdg_toplevel.close).
    pub fn close_window(&self, id: u64) {
        if let Ok(mut queue) = self.shared.closes.lock() {
            queue.push(id);
        }
    }
}

impl Drop for Wayland {
    fn drop(&mut self) {
        self.shared.exit.store(true, Ordering::Relaxed);
    }
}

struct ClientMarker;

impl ClientData for ClientMarker {}

fn run(socket: ListeningSocket, shared: Arc<Shared>) -> anyhow::Result<()> {
    let mut display = Display::<State>::new()
        .map_err(|err| anyhow::anyhow!("wayland display init failed: {err:?}"))?;
    let handle = display.handle();
    let mut handle = handle;

    handle.create_global::<State, wl_compositor::WlCompositor, _>(4, ());
    handle.create_global::<State, wl_shm::WlShm, _>(1, ());
    handle.create_global::<State, wl_seat::WlSeat, _>(7, ());
    handle.create_global::<State, wl_output::WlOutput, _>(3, ());
    handle.create_global::<State, xdg_wm_base::XdgWmBase, _>(2, ());
    handle.create_global::<State, xwayland_shell_v1::XwaylandShellV1, _>(1, ());

    let mut state = State::new(Arc::clone(&shared));
    let display_fd = display.as_fd().as_raw_fd();
    let socket_fd = socket.as_fd().as_raw_fd();

    while !shared.exit.load(Ordering::Relaxed) {
        let mut fds = [
            libc::pollfd {
                fd: display_fd,
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: socket_fd,
                events: libc::POLLIN,
                revents: 0,
            },
        ];
        unsafe {
            libc::poll(fds.as_mut_ptr(), 2, 10);
        }

        if fds[1].revents & libc::POLLIN != 0 {
            loop {
                match socket.accept() {
                    Ok(Some(stream)) => {
                        let _ = handle
                            .insert_client(stream, Arc::new(ClientMarker) as Arc<dyn ClientData>);
                    }
                    Ok(None) => break,
                    Err(err) => {
                        eprintln!("[wl] accept: {err}");
                        break;
                    }
                }
            }
        }

        state.drain_inputs(&handle);
        if fds[0].revents & libc::POLLIN != 0 {
            let _ = display.dispatch_clients(&mut state);
        }
        let _ = display.flush_clients();
    }

    println!("[wl] shutting down");
    Ok(())
}

struct State {
    shared: Arc<Shared>,
    surfaces: HashMap<ObjectId, SurfaceState>,
    buffers: HashMap<ObjectId, BufferData>,
    callbacks: HashMap<ObjectId, Vec<wl_callback::WlCallback>>,
    xdg_windows: HashMap<ObjectId, u64>,
    toplevels: HashMap<u64, xdg_toplevel::XdgToplevel>,
    positioners: HashMap<ObjectId, Arc<Mutex<PosState>>>,
    pointer: Option<wl_pointer::WlPointer>,
    keyboard: Option<wl_keyboard::WlKeyboard>,
    pointer_focus: Option<ObjectId>,
    keyboard_focus: Option<ObjectId>,
    serial: u32,
    time: u32,
    modifiers: u32,
}

struct SurfaceState {
    surface: wl_surface::WlSurface,
    window: Option<u64>,
    pending: Option<BufferData>,
    attach_null: bool,
    mapped: bool,
}

#[derive(Clone)]
struct BufferData {
    pool: Arc<Pool>,
    offset: usize,
    width: i32,
    height: i32,
    stride: i32,
    argb: bool,
    resource: Option<wl_buffer::WlBuffer>,
}

struct Pool {
    ptr: usize,
    len: usize,
    _fd: OwnedFd,
}

// The mapping is only touched from the compositor thread.
unsafe impl Send for Pool {}
unsafe impl Sync for Pool {}

struct XdgSurfaceData {
    surface: wl_surface::WlSurface,
}

struct ToplevelData {
    window: u64,
}

struct PopupData {
    window: u64,
}

#[derive(Default)]
struct PosState {
    width: i32,
    height: i32,
    anchor_rect: (i32, i32, i32, i32),
    offset: (i32, i32),
}

impl State {
    fn new(shared: Arc<Shared>) -> Self {
        Self {
            shared,
            surfaces: HashMap::new(),
            buffers: HashMap::new(),
            callbacks: HashMap::new(),
            xdg_windows: HashMap::new(),
            toplevels: HashMap::new(),
            positioners: HashMap::new(),
            pointer: None,
            keyboard: None,
            pointer_focus: None,
            keyboard_focus: None,
            serial: 1,
            time: 0,
            modifiers: 0,
        }
    }

    fn next_serial(&mut self) -> u32 {
        self.serial = self.serial.wrapping_add(1);
        self.serial
    }

    fn surface_of_window(&self, window: u64) -> Option<wl_surface::WlSurface> {
        self.surfaces
            .values()
            .find(|state| state.window == Some(window) && state.mapped)
            .map(|state| state.surface.clone())
    }

    fn surface_by_id(&self, id: &ObjectId) -> Option<wl_surface::WlSurface> {
        self.surfaces.get(id).map(|state| state.surface.clone())
    }

    fn remove_surface(&mut self, id: &ObjectId) {
        if let Some(surface) = self.surfaces.remove(id)
            && let Some(window) = surface.window
            && let Ok(mut windows) = self.shared.windows.lock()
        {
            windows.retain(|entry| entry.id != window);
        }
        self.callbacks.remove(id);
        if self.keyboard_focus.as_ref() == Some(id) {
            self.keyboard_focus = None;
        }
        if self.pointer_focus.as_ref() == Some(id) {
            self.pointer_focus = None;
        }
    }

    fn drain_inputs(&mut self, dhandle: &DisplayHandle) {
        let closes: Vec<u64> = self
            .shared
            .closes
            .lock()
            .map(|mut queue| std::mem::take(&mut *queue))
            .unwrap_or_default();
        for id in closes {
            match self.toplevels.get(&id) {
                Some(toplevel) => toplevel.close(),
                None => {
                    // Xwayland toplevels are plain X windows: focus the surface
                    // so openbox marks it active, then ask X to send
                    // WM_DELETE_WINDOW to the active window.
                    self.set_keyboard_focus(id);
                    std::thread::spawn(|| {
                        std::thread::sleep(std::time::Duration::from_millis(150));
                        let _ = Command::new("xdotool")
                            .args(["getactivewindow", "windowclose"])
                            .env("DISPLAY", ":0")
                            .stdin(Stdio::null())
                            .stdout(Stdio::null())
                            .stderr(Stdio::null())
                            .status();
                    });
                }
            }
        }

        let inputs: Vec<WlInput> = match self.shared.inputs.lock() {
            Ok(mut queue) => std::mem::take(&mut *queue),
            Err(_) => return,
        };
        let layout = self
            .shared
            .layout
            .lock()
            .map(|layout| layout.clone())
            .unwrap_or_default();

        for input in inputs {
            match input {
                WlInput::Key {
                    code,
                    pressed,
                    time,
                } => {
                    self.time = time;
                    if let (Some(keyboard), Some(_surface_id)) =
                        (self.keyboard.clone(), self.keyboard_focus.clone())
                    {
                        let state = if pressed {
                            wl_keyboard::KeyState::Pressed
                        } else {
                            wl_keyboard::KeyState::Released
                        };
                        let serial = self.next_serial();
                        keyboard.key(serial, time, code + 8, state);
                    }
                }
                WlInput::Modifiers { mask } => {
                    self.modifiers = mask;
                    if let Some(keyboard) = self.keyboard.clone() {
                        let serial = self.next_serial();
                        keyboard.modifiers(serial, mask, 0, 0, 0);
                    }
                }
                WlInput::PointerMotion { x, y } => self.pointer_motion(&layout, x, y),
                WlInput::PointerButton { button, pressed } => {
                    if let Some(pointer) = self.pointer.clone() {
                        let state = if pressed {
                            wl_pointer::ButtonState::Pressed
                        } else {
                            wl_pointer::ButtonState::Released
                        };
                        let serial = self.next_serial();
                        pointer.button(serial, self.time, button, state);
                    }
                }
                WlInput::PointerAxis { value } => {
                    if let Some(pointer) = self.pointer.as_ref() {
                        pointer.axis(self.time, wl_pointer::Axis::VerticalScroll, value as f64);
                    }
                }
                WlInput::Focus(window) => {
                    if let Some(window) = window {
                        self.set_keyboard_focus(window);
                    }
                }
            }
        }
        let _ = dhandle;
    }

    fn set_keyboard_focus(&mut self, window: u64) {
        let Some(surface) = self.surface_of_window(window) else {
            return;
        };
        let surface_id = surface.id();
        if self.keyboard_focus.as_ref() == Some(&surface_id) {
            return;
        }
        if let Some(keyboard) = self.keyboard.clone() {
            let old = self
                .keyboard_focus
                .clone()
                .and_then(|id| self.surface_by_id(&id));
            let serial = self.next_serial();
            if let Some(old) = old {
                keyboard.leave(serial, &old);
            }
            keyboard.enter(serial, &surface, Vec::new());
            keyboard.modifiers(serial, self.modifiers, 0, 0, 0);
        }
        self.keyboard_focus = Some(surface_id);
    }

    fn pointer_motion(&mut self, layout: &[WindowLayout], x: f32, y: f32) {
        let target = layout.iter().find(|entry| {
            x >= entry.x && y >= entry.y && x < entry.x + entry.width && y < entry.y + entry.height
        });
        let Some(pointer) = self.pointer.as_ref().cloned() else {
            return;
        };

        match target {
            Some(entry) => {
                let Some(surface) = self.surface_of_window(entry.id) else {
                    return;
                };
                let surface_id = surface.id();
                let ratio = entry.pixel_ratio.max(0.1);
                let local_x = ((x - entry.x) * ratio) as f64;
                let local_y = ((y - entry.y) * ratio) as f64;
                let serial = self.next_serial();
                if self.pointer_focus.as_ref() != Some(&surface_id) {
                    if let Some(old_id) = self.pointer_focus.as_ref()
                        && let Some(old) = self.surface_by_id(old_id)
                    {
                        pointer.leave(serial, &old);
                    }
                    pointer.enter(serial, &surface, local_x, local_y);
                    self.pointer_focus = Some(surface_id);
                } else {
                    pointer.motion(self.time, local_x, local_y);
                }
            }
            None => {
                if let Some(old_id) = self.pointer_focus.take()
                    && let Some(old) = self.surface_by_id(&old_id)
                {
                    let serial = self.next_serial();
                    pointer.leave(serial, &old);
                }
            }
        }
    }

    fn upload(&mut self, window: u64, buffer: &BufferData) {
        let width = buffer.width.max(0) as usize;
        let height = buffer.height.max(0) as usize;
        let stride = buffer.stride.max(0) as usize;
        if width == 0 || height == 0 || buffer.offset + stride * height > buffer.pool.len {
            return;
        }

        let Ok(mut windows) = self.shared.windows.lock() else {
            return;
        };
        let Some(target) = windows.iter_mut().find(|entry| entry.id == window) else {
            return;
        };
        target.width = width as u32;
        target.height = height as u32;
        target.pixels.resize(width * height * 4, 0);

        for y in 0..height {
            let src = buffer.pool.ptr + buffer.offset + y * stride;
            let dst = &mut target.pixels[y * width * 4..(y + 1) * width * 4];
            for x in 0..width {
                let base = src + x * 4;
                let (b, g, r, a) = unsafe {
                    (
                        *(base as *const u8),
                        *((base + 1) as *const u8),
                        *((base + 2) as *const u8),
                        *((base + 3) as *const u8),
                    )
                };
                dst[x * 4] = r;
                dst[x * 4 + 1] = g;
                dst[x * 4 + 2] = b;
                dst[x * 4 + 3] = if buffer.argb { a } else { 255 };
            }
        }
        target.version += 1;
    }
}

/* ---------------- globals ---------------- */

impl GlobalDispatch<wl_compositor::WlCompositor, ()> for State {
    fn bind(
        _state: &mut State,
        _handle: &DisplayHandle,
        _client: &wayland_server::Client,
        resource: New<wl_compositor::WlCompositor>,
        _data: &(),
        data_init: &mut DataInit<'_, State>,
    ) {
        let _compositor = data_init.init(resource, ());
    }
}

impl GlobalDispatch<wl_shm::WlShm, ()> for State {
    fn bind(
        _state: &mut State,
        _handle: &DisplayHandle,
        _client: &wayland_server::Client,
        resource: New<wl_shm::WlShm>,
        _data: &(),
        data_init: &mut DataInit<'_, State>,
    ) {
        let shm = data_init.init(resource, ());
        shm.format(wl_shm::Format::Argb8888);
        shm.format(wl_shm::Format::Xrgb8888);
    }
}

impl GlobalDispatch<wl_seat::WlSeat, ()> for State {
    fn bind(
        _state: &mut State,
        _handle: &DisplayHandle,
        _client: &wayland_server::Client,
        resource: New<wl_seat::WlSeat>,
        _data: &(),
        data_init: &mut DataInit<'_, State>,
    ) {
        let seat = data_init.init(resource, ());
        seat.name("seat0".to_string());
        seat.capabilities(wl_seat::Capability::Pointer | wl_seat::Capability::Keyboard);
    }
}

impl GlobalDispatch<wl_output::WlOutput, ()> for State {
    fn bind(
        _state: &mut State,
        _handle: &DisplayHandle,
        _client: &wayland_server::Client,
        resource: New<wl_output::WlOutput>,
        _data: &(),
        data_init: &mut DataInit<'_, State>,
    ) {
        let output = data_init.init(resource, ());
        output.geometry(
            0,
            0,
            340,
            270,
            wl_output::Subpixel::Unknown,
            "BLACK//K".to_string(),
            "Virtual-1".to_string(),
            wl_output::Transform::Normal,
        );
        output.mode(wl_output::Mode::Current, 1280, 800, 60000);
        output.scale(1);
        output.done();
    }
}

impl GlobalDispatch<xdg_wm_base::XdgWmBase, ()> for State {
    fn bind(
        _state: &mut State,
        _handle: &DisplayHandle,
        _client: &wayland_server::Client,
        resource: New<xdg_wm_base::XdgWmBase>,
        _data: &(),
        data_init: &mut DataInit<'_, State>,
    ) {
        let _wm_base = data_init.init(resource, ());
    }
}

/* ---------------- wl_compositor / wl_surface / wl_region ---------------- */

impl Dispatch<wl_compositor::WlCompositor, ()> for State {
    fn request(
        state: &mut State,
        _client: &wayland_server::Client,
        _resource: &wl_compositor::WlCompositor,
        request: wl_compositor::Request,
        _data: &(),
        _dhandle: &DisplayHandle,
        data_init: &mut DataInit<'_, State>,
    ) {
        match request {
            wl_compositor::Request::CreateSurface { id } => {
                let surface = data_init.init(id, ());
                state.surfaces.insert(
                    surface.id(),
                    SurfaceState {
                        surface,
                        window: None,
                        pending: None,
                        attach_null: false,
                        mapped: false,
                    },
                );
            }
            wl_compositor::Request::CreateRegion { id } => {
                let _region = data_init.init(id, ());
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_region::WlRegion, ()> for State {
    fn request(
        _state: &mut State,
        _client: &wayland_server::Client,
        _resource: &wl_region::WlRegion,
        _request: wl_region::Request,
        _data: &(),
        _dhandle: &DisplayHandle,
        _data_init: &mut DataInit<'_, State>,
    ) {
    }
}

impl Dispatch<wl_surface::WlSurface, ()> for State {
    fn destroyed(
        state: &mut State,
        _client: wayland_server::backend::ClientId,
        resource: &wl_surface::WlSurface,
        _data: &(),
    ) {
        state.remove_surface(&resource.id());
    }

    fn request(
        state: &mut State,
        _client: &wayland_server::Client,
        resource: &wl_surface::WlSurface,
        request: wl_surface::Request,
        _data: &(),
        dhandle: &DisplayHandle,
        data_init: &mut DataInit<'_, State>,
    ) {
        let id = resource.id();
        match request {
            wl_surface::Request::Attach { buffer, .. } => {
                if let Some(surface_state) = state.surfaces.get_mut(&id) {
                    match buffer {
                        Some(buffer) => {
                            surface_state.pending = state.buffers.get(&buffer.id()).cloned();
                            surface_state.attach_null = false;
                        }
                        None => {
                            surface_state.pending = None;
                            surface_state.attach_null = true;
                        }
                    }
                }
            }
            wl_surface::Request::Frame { callback } => {
                let callback = data_init.init(callback, ());
                state.callbacks.entry(id).or_default().push(callback);
            }
            wl_surface::Request::Commit => {
                let (pending, attach_null, window) = match state.surfaces.get_mut(&id) {
                    Some(surface_state) => (
                        surface_state.pending.take(),
                        std::mem::take(&mut surface_state.attach_null),
                        surface_state.window,
                    ),
                    None => return,
                };

                if let Some(buffer) = pending {
                    if let Some(surface_state) = state.surfaces.get_mut(&id) {
                        surface_state.mapped = true;
                    }
                    if let Some(window) = window {
                        state.upload(window, &buffer);
                    }
                    // Pixels are copied, so the client may reuse the buffer.
                    if let Some(resource) = buffer.resource.as_ref() {
                        resource.release();
                    }
                } else if attach_null {
                    if let Some(surface_state) = state.surfaces.get_mut(&id) {
                        surface_state.mapped = false;
                    }
                    if let Some(window) = window
                        && let Ok(mut windows) = state.shared.windows.lock()
                        && let Some(entry) = windows.iter_mut().find(|entry| entry.id == window)
                    {
                        entry.width = 0;
                        entry.height = 0;
                        entry.pixels.clear();
                        entry.version += 1;
                    }
                }

                let now = state.time;
                if let Some(callbacks) = state.callbacks.remove(&id) {
                    for callback in callbacks {
                        callback.done(now);
                        let _ = dhandle
                            .backend_handle()
                            .destroy_object::<State>(&callback.id());
                    }
                }
            }
            wl_surface::Request::Destroy => {
                state.remove_surface(&id);
            }
            _ => {}
        }
    }
}

/* ---------------- wl_shm ---------------- */

impl Dispatch<wl_shm::WlShm, ()> for State {
    fn request(
        _state: &mut State,
        _client: &wayland_server::Client,
        _resource: &wl_shm::WlShm,
        request: wl_shm::Request,
        _data: &(),
        _dhandle: &DisplayHandle,
        data_init: &mut DataInit<'_, State>,
    ) {
        if let wl_shm::Request::CreatePool { id, fd, size } = request
            && let Some(pool) = map_pool(fd, size as usize)
        {
            let _pool = data_init.init(id, Arc::new(pool));
        }
    }
}

impl Dispatch<wl_shm_pool::WlShmPool, Arc<Pool>> for State {
    fn request(
        state: &mut State,
        _client: &wayland_server::Client,
        _resource: &wl_shm_pool::WlShmPool,
        request: wl_shm_pool::Request,
        pool: &Arc<Pool>,
        _dhandle: &DisplayHandle,
        data_init: &mut DataInit<'_, State>,
    ) {
        if let wl_shm_pool::Request::CreateBuffer {
            id,
            offset,
            width,
            height,
            stride,
            format,
        } = request
        {
            let argb = matches!(
                format,
                wayland_server::WEnum::Value(wl_shm::Format::Argb8888)
            );
            let buffer = BufferData {
                pool: Arc::clone(pool),
                offset: offset as usize,
                width,
                height,
                stride,
                argb,
                resource: None,
            };
            let buffer_resource = data_init.init(id, buffer);
            let stored = BufferData {
                pool: Arc::clone(pool),
                offset: offset as usize,
                width,
                height,
                stride,
                argb,
                resource: Some(buffer_resource.clone()),
            };
            state.buffers.insert(buffer_resource.id(), stored);
        }
    }
}

impl Dispatch<wl_buffer::WlBuffer, BufferData> for State {
    fn request(
        state: &mut State,
        _client: &wayland_server::Client,
        resource: &wl_buffer::WlBuffer,
        _request: wl_buffer::Request,
        _data: &BufferData,
        _dhandle: &DisplayHandle,
        _data_init: &mut DataInit<'_, State>,
    ) {
        state.buffers.remove(&resource.id());
    }
}

impl Dispatch<wl_callback::WlCallback, ()> for State {
    fn request(
        _state: &mut State,
        _client: &wayland_server::Client,
        _resource: &wl_callback::WlCallback,
        _request: wl_callback::Request,
        _data: &(),
        _dhandle: &DisplayHandle,
        _data_init: &mut DataInit<'_, State>,
    ) {
    }
}

/* ---------------- wl_seat / wl_pointer / wl_keyboard ---------------- */

impl Dispatch<wl_seat::WlSeat, ()> for State {
    fn request(
        state: &mut State,
        _client: &wayland_server::Client,
        _resource: &wl_seat::WlSeat,
        request: wl_seat::Request,
        _data: &(),
        _dhandle: &DisplayHandle,
        data_init: &mut DataInit<'_, State>,
    ) {
        match request {
            wl_seat::Request::GetPointer { id } => {
                let pointer = data_init.init(id, ());
                state.pointer = Some(pointer);
            }
            wl_seat::Request::GetKeyboard { id } => {
                let keyboard = data_init.init(id, ());
                if let Some(keymap) = keymap_bytes()
                    && let Some(fd) = memfd_bytes(keymap)
                {
                    keyboard.keymap(
                        wl_keyboard::KeymapFormat::XkbV1,
                        fd.as_fd(),
                        keymap.len() as u32,
                    );
                }
                keyboard.repeat_info(25, 600);
                state.keyboard = Some(keyboard);
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_pointer::WlPointer, ()> for State {
    fn request(
        _state: &mut State,
        _client: &wayland_server::Client,
        _resource: &wl_pointer::WlPointer,
        _request: wl_pointer::Request,
        _data: &(),
        _dhandle: &DisplayHandle,
        _data_init: &mut DataInit<'_, State>,
    ) {
    }
}

impl Dispatch<wl_keyboard::WlKeyboard, ()> for State {
    fn request(
        _state: &mut State,
        _client: &wayland_server::Client,
        _resource: &wl_keyboard::WlKeyboard,
        _request: wl_keyboard::Request,
        _data: &(),
        _dhandle: &DisplayHandle,
        _data_init: &mut DataInit<'_, State>,
    ) {
    }
}

impl Dispatch<wl_output::WlOutput, ()> for State {
    fn request(
        _state: &mut State,
        _client: &wayland_server::Client,
        _resource: &wl_output::WlOutput,
        _request: wl_output::Request,
        _data: &(),
        _dhandle: &DisplayHandle,
        _data_init: &mut DataInit<'_, State>,
    ) {
    }
}

/* ---------------- xdg-shell ---------------- */

impl Dispatch<xdg_wm_base::XdgWmBase, ()> for State {
    fn request(
        state: &mut State,
        _client: &wayland_server::Client,
        _resource: &xdg_wm_base::XdgWmBase,
        request: xdg_wm_base::Request,
        _data: &(),
        _dhandle: &DisplayHandle,
        data_init: &mut DataInit<'_, State>,
    ) {
        match request {
            xdg_wm_base::Request::GetXdgSurface { id, surface } => {
                let _xdg_surface = data_init.init(
                    id,
                    XdgSurfaceData {
                        surface: surface.clone(),
                    },
                );
                let _ = &mut state.surfaces;
            }
            xdg_wm_base::Request::CreatePositioner { id } => {
                let state_data = Arc::new(Mutex::new(PosState::default()));
                let positioner = data_init.init(id, Arc::clone(&state_data));
                state.positioners.insert(positioner.id(), state_data);
            }
            xdg_wm_base::Request::Pong { .. } => {}
            _ => {}
        }
    }
}

impl Dispatch<xdg_surface::XdgSurface, XdgSurfaceData> for State {
    fn request(
        state: &mut State,
        _client: &wayland_server::Client,
        resource: &xdg_surface::XdgSurface,
        request: xdg_surface::Request,
        data: &XdgSurfaceData,
        _dhandle: &DisplayHandle,
        data_init: &mut DataInit<'_, State>,
    ) {
        match request {
            xdg_surface::Request::GetToplevel { id } => {
                let window = state.shared.next_id.fetch_add(1, Ordering::Relaxed);
                let surface = data.surface.clone();
                let toplevel = data_init.init(id, ToplevelData { window });
                state.toplevels.insert(window, toplevel.clone());
                state.xdg_windows.insert(resource.id(), window);
                if let Some(entry) = state.surfaces.get_mut(&surface.id()) {
                    entry.window = Some(window);
                }
                if let Ok(mut windows) = state.shared.windows.lock() {
                    windows.push(Window {
                        id: window,
                        title: "wl-surface".to_string(),
                        width: 0,
                        height: 0,
                        pixels: Vec::new(),
                        version: 0,
                        overlay: None,
                    });
                }
                toplevel.configure(0, 0, Vec::new());
                let serial = state.next_serial();
                resource.configure(serial);
            }
            xdg_surface::Request::GetPopup {
                id,
                parent,
                positioner,
            } => {
                let (dx, dy) = match state
                    .positioners
                    .get(&positioner.id())
                    .and_then(|pos| pos.lock().ok())
                {
                    Some(pos) => popup_position(&pos),
                    None => (0, 0),
                };
                let window = state.shared.next_id.fetch_add(1, Ordering::Relaxed);
                let surface = data.surface.clone();
                let popup = data_init.init(id, PopupData { window });
                let parent_window = parent
                    .as_ref()
                    .and_then(|parent| state.xdg_windows.get(&parent.id()).copied());
                state.xdg_windows.insert(resource.id(), window);
                if let Some(entry) = state.surfaces.get_mut(&surface.id()) {
                    entry.window = Some(window);
                }
                if let Ok(mut windows) = state.shared.windows.lock() {
                    windows.push(Window {
                        id: window,
                        title: "menu".to_string(),
                        width: 0,
                        height: 0,
                        pixels: Vec::new(),
                        version: 0,
                        overlay: Some(Overlay {
                            parent: parent_window.unwrap_or(0),
                            dx,
                            dy,
                        }),
                    });
                }
                popup.configure(dx, dy, 0, 0);
                let serial = state.next_serial();
                resource.configure(serial);
            }
            xdg_surface::Request::AckConfigure { .. } => {}
            _ => {}
        }
    }

    fn destroyed(
        state: &mut State,
        _client: wayland_server::backend::ClientId,
        resource: &xdg_surface::XdgSurface,
        _data: &XdgSurfaceData,
    ) {
        state.xdg_windows.remove(&resource.id());
    }
}

impl Dispatch<xdg_toplevel::XdgToplevel, ToplevelData> for State {
    fn request(
        state: &mut State,
        _client: &wayland_server::Client,
        _resource: &xdg_toplevel::XdgToplevel,
        request: xdg_toplevel::Request,
        data: &ToplevelData,
        _dhandle: &DisplayHandle,
        _data_init: &mut DataInit<'_, State>,
    ) {
        if let xdg_toplevel::Request::SetTitle { title } = request
            && let Ok(mut windows) = state.shared.windows.lock()
            && let Some(entry) = windows.iter_mut().find(|entry| entry.id == data.window)
        {
            entry.title = title;
        }
    }

    fn destroyed(
        state: &mut State,
        _client: wayland_server::backend::ClientId,
        _resource: &xdg_toplevel::XdgToplevel,
        data: &ToplevelData,
    ) {
        state.toplevels.remove(&data.window);
    }
}

impl Dispatch<xdg_popup::XdgPopup, PopupData> for State {
    fn request(
        state: &mut State,
        _client: &wayland_server::Client,
        _resource: &xdg_popup::XdgPopup,
        request: xdg_popup::Request,
        data: &PopupData,
        _dhandle: &DisplayHandle,
        _data_init: &mut DataInit<'_, State>,
    ) {
        if let xdg_popup::Request::Destroy = request
            && let Ok(mut windows) = state.shared.windows.lock()
        {
            windows.retain(|entry| entry.id != data.window);
        }
    }
}

impl Dispatch<xdg_positioner::XdgPositioner, Arc<Mutex<PosState>>> for State {
    fn request(
        _state: &mut State,
        _client: &wayland_server::Client,
        _resource: &xdg_positioner::XdgPositioner,
        request: xdg_positioner::Request,
        data: &Arc<Mutex<PosState>>,
        _dhandle: &DisplayHandle,
        _data_init: &mut DataInit<'_, State>,
    ) {
        let Ok(mut pos) = data.lock() else {
            return;
        };
        match request {
            xdg_positioner::Request::SetSize { width, height } => {
                pos.width = width;
                pos.height = height;
            }
            xdg_positioner::Request::SetAnchorRect {
                x,
                y,
                width,
                height,
            } => {
                pos.anchor_rect = (x, y, width, height);
            }
            xdg_positioner::Request::SetOffset { x, y } => {
                pos.offset = (x, y);
            }
            _ => {}
        }
    }

    fn destroyed(
        state: &mut State,
        _client: wayland_server::backend::ClientId,
        resource: &xdg_positioner::XdgPositioner,
        _data: &Arc<Mutex<PosState>>,
    ) {
        state.positioners.remove(&resource.id());
    }
}

impl GlobalDispatch<xwayland_shell_v1::XwaylandShellV1, ()> for State {
    fn bind(
        _state: &mut State,
        _handle: &DisplayHandle,
        _client: &wayland_server::Client,
        resource: New<xwayland_shell_v1::XwaylandShellV1>,
        _data: &(),
        data_init: &mut DataInit<'_, State>,
    ) {
        let _shell = data_init.init(resource, ());
    }
}

impl Dispatch<xwayland_shell_v1::XwaylandShellV1, ()> for State {
    fn request(
        state: &mut State,
        _client: &wayland_server::Client,
        _resource: &xwayland_shell_v1::XwaylandShellV1,
        request: xwayland_shell_v1::Request,
        _data: &(),
        _dhandle: &DisplayHandle,
        data_init: &mut DataInit<'_, State>,
    ) {
        if let xwayland_shell_v1::Request::GetXwaylandSurface { id, surface } = request {
            let _surface = data_init.init(id, ());
            // Rootless Xwayland surfaces are toplevel windows in their own
            // right: the X window manager handles positioning, so the
            // compositor just presents each surface.
            let window = state.shared.next_id.fetch_add(1, Ordering::Relaxed);
            if let Some(entry) = state.surfaces.get_mut(&surface.id()) {
                entry.window = Some(window);
            }
            if let Ok(mut windows) = state.shared.windows.lock() {
                windows.push(Window {
                    id: window,
                    title: "x11-window".to_string(),
                    width: 0,
                    height: 0,
                    pixels: Vec::new(),
                    version: 0,
                    overlay: None,
                });
            }
        }
    }
}

impl Dispatch<xwayland_surface_v1::XwaylandSurfaceV1, ()> for State {
    fn request(
        _state: &mut State,
        _client: &wayland_server::Client,
        _resource: &xwayland_surface_v1::XwaylandSurfaceV1,
        _request: xwayland_surface_v1::Request,
        _data: &(),
        _dhandle: &DisplayHandle,
        _data_init: &mut DataInit<'_, State>,
    ) {
    }
}

/* ---------------- helpers ---------------- */

/// Anchors a popup at the bottom-left of its anchor rect plus the offset.
/// This matches the default dropdown/context-menu placement closely enough.
fn popup_position(pos: &PosState) -> (i32, i32) {
    let (x, y, _, height) = pos.anchor_rect;
    (x + pos.offset.0, y + height + pos.offset.1)
}

fn map_pool(fd: OwnedFd, size: usize) -> Option<Pool> {
    if size == 0 {
        return None;
    }
    let ptr = unsafe {
        libc::mmap(
            std::ptr::null_mut(),
            size,
            libc::PROT_READ,
            libc::MAP_SHARED,
            fd.as_raw_fd(),
            0,
        )
    };
    if ptr == libc::MAP_FAILED {
        return None;
    }
    Some(Pool {
        ptr: ptr as usize,
        len: size,
        _fd: fd,
    })
}

/* ---------------- xwayland / keymap ---------------- */

fn spawn_xwayland(runtime_dir: &str) {
    if std::path::Path::new("/tmp/.X11-unix/X0").exists() {
        eprintln!("[wl] display :0 already active, not starting another Xwayland");
        return;
    }
    let stderr = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open("/tmp/blackk-xwayland.log")
        .map(Stdio::from)
        .unwrap_or_else(|_| Stdio::null());
    match Command::new("Xwayland")
        // `-ac` disables X access control: the HUD runs as root but desktop
        // apps are dropped to the logged-in user, which would otherwise be
        // rejected with "Authorization required".
        .args([":0", "-rootless", "-noreset", "-ac"])
        .env("XDG_RUNTIME_DIR", runtime_dir)
        .env("WAYLAND_DISPLAY", "wayland-1")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(stderr)
        .spawn()
    {
        Ok(mut child) => {
            println!("[wl] Xwayland started (pid {})", child.id());
            thread::spawn(move || {
                for _ in 0..50 {
                    if std::path::Path::new("/tmp/.X11-unix/X0").exists() {
                        break;
                    }
                    thread::sleep(std::time::Duration::from_millis(100));
                }
                // Rootless Xwayland needs a window manager for focus and a
                // compositor for redirected windows. Decorations are disabled
                // so only the HUD's black frame wraps the client surface.
                spawn_window_manager();
                spawn_x11_daemon("xcompmgr", &["-n"]);
                let _ = child.wait();
                eprintln!("[wl] Xwayland exited");
            });
        }
        Err(err) => eprintln!("[wl] failed to start Xwayland: {err}"),
    }
}

fn spawn_window_manager() {
    // An openbox instance from a previous HUD run would keep its old theme.
    let _ = Command::new("pkill")
        .args(["-x", "openbox"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();

    let dir = std::env::temp_dir().join("blackk-openbox");
    let _ = std::fs::create_dir_all(&dir);
    let config = dir.join("rc.xml");
    let rc = r#"<?xml version="1.0" encoding="UTF-8"?>
<openbox_config xmlns="http://openbox.org/3.4/rc">
  <theme>
    <name>Nightmare</name>
    <font place="ActiveWindow">
      <name>sans</name>
      <size>8</size>
      <weight>bold</weight>
      <slant>normal</slant>
    </font>
    <font place="InactiveWindow">
      <name>sans</name>
      <size>8</size>
      <weight>normal</weight>
      <slant>normal</slant>
    </font>
  </theme>
  <titleLayout>NLIMC</titleLayout>
  <applications>
    <application class="*">
      <decor>no</decor>
      <maximized>no</maximized>
    </application>
    <application name="*">
      <decor>no</decor>
      <maximized>no</maximized>
    </application>
  </applications>
</openbox_config>
"#;
    let _ = std::fs::write(&config, rc);
    let _ = Command::new("openbox")
        .arg("--config-file")
        .arg(&config)
        .env("DISPLAY", ":0")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
}

fn spawn_x11_daemon(program: &str, args: &[&str]) {
    let _ = Command::new(program)
        .args(args)
        .env("DISPLAY", ":0")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
}

static KEYMAP: OnceLock<Option<Vec<u8>>> = OnceLock::new();

fn keymap_bytes() -> Option<&'static [u8]> {
    KEYMAP.get_or_init(load_keymap).as_deref()
}

#[repr(C)]
struct XkbRuleNames {
    rules: *const libc::c_char,
    model: *const libc::c_char,
    layout: *const libc::c_char,
    variant: *const libc::c_char,
    options: *const libc::c_char,
}

fn load_keymap() -> Option<Vec<u8>> {
    unsafe {
        let lib = libc::dlopen(
            c"libxkbcommon.so.0".as_ptr(),
            libc::RTLD_LAZY | libc::RTLD_LOCAL,
        );
        if lib.is_null() {
            eprintln!("[wl] libxkbcommon.so.0 unavailable, no keymap");
            return None;
        }

        let context_new: unsafe extern "C" fn(u32) -> *mut libc::c_void =
            load_sym(lib, c"xkb_context_new")?;
        let keymap_new: unsafe extern "C" fn(
            *mut libc::c_void,
            *const XkbRuleNames,
            u32,
        ) -> *mut libc::c_void = load_sym(lib, c"xkb_keymap_new_from_names")?;
        let keymap_as_string: unsafe extern "C" fn(*mut libc::c_void, u32) -> *mut libc::c_char =
            load_sym(lib, c"xkb_keymap_get_as_string")?;
        let keymap_unref: unsafe extern "C" fn(*mut libc::c_void) =
            load_sym(lib, c"xkb_keymap_unref")?;
        let context_unref: unsafe extern "C" fn(*mut libc::c_void) =
            load_sym(lib, c"xkb_context_unref")?;

        let context = context_new(0);
        if context.is_null() {
            libc::dlclose(lib);
            return None;
        }
        let names = XkbRuleNames {
            rules: c"evdev".as_ptr(),
            model: c"pc105".as_ptr(),
            layout: c"us".as_ptr(),
            variant: c"".as_ptr(),
            options: std::ptr::null(),
        };
        let keymap = keymap_new(context, &names, 0);
        if keymap.is_null() {
            context_unref(context);
            libc::dlclose(lib);
            eprintln!("[wl] xkb keymap creation failed");
            return None;
        }
        let text = keymap_as_string(keymap, 1);
        let bytes = if text.is_null() {
            None
        } else {
            let copy = CStr::from_ptr(text).to_bytes_with_nul().to_vec();
            libc::free(text as *mut libc::c_void);
            Some(copy)
        };
        keymap_unref(keymap);
        context_unref(context);
        libc::dlclose(lib);
        if bytes.is_none() {
            eprintln!("[wl] xkb keymap serialization failed");
        }
        bytes
    }
}

unsafe fn load_sym<T>(lib: *mut libc::c_void, name: &CStr) -> Option<T> {
    let ptr = unsafe { libc::dlsym(lib, name.as_ptr()) };
    if ptr.is_null() {
        return None;
    }
    Some(unsafe { std::mem::transmute_copy(&ptr) })
}

fn memfd_bytes(bytes: &[u8]) -> Option<OwnedFd> {
    let raw = unsafe { libc::memfd_create(c"blackk-keymap".as_ptr(), libc::MFD_CLOEXEC) };
    if raw < 0 {
        return None;
    }
    let fd = unsafe { OwnedFd::from_raw_fd(raw) };
    let mut written = 0;
    while written < bytes.len() {
        let chunk = &bytes[written..];
        let n = unsafe { libc::write(raw, chunk.as_ptr() as *const libc::c_void, chunk.len()) };
        if n <= 0 {
            return None;
        }
        written += n as usize;
    }
    unsafe {
        libc::lseek(raw, 0, libc::SEEK_SET);
    }
    Some(fd)
}
