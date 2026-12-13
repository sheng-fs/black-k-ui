//! Minimal Wayland shm client used to validate the BLACK//K compositor (M7).
//!
//! Opens an xdg-toplevel, animates a glowing scan bar inside a dark green
//! gradient, and logs keyboard/pointer events. Runs for ~25 seconds.

use std::ffi::CString;
use std::os::fd::{AsFd, AsRawFd, FromRawFd, OwnedFd};
use std::time::{Duration, Instant};

use anyhow::Result;
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::{
    wl_buffer, wl_compositor, wl_keyboard, wl_output, wl_pointer, wl_region, wl_registry, wl_seat,
    wl_shm, wl_shm_pool, wl_surface,
};
use wayland_client::{Connection, Dispatch, QueueHandle, WEnum};
use wayland_protocols::xdg::shell::client::{xdg_surface, xdg_toplevel, xdg_wm_base};

const WIDTH: i32 = 480;
const HEIGHT: i32 = 270;

struct App {
    running: bool,
    configured: bool,
    keyboard: Option<wl_keyboard::WlKeyboard>,
    pointer: Option<wl_pointer::WlPointer>,
    keys: u32,
    buttons: u32,
    motions: u32,
}

impl App {
    fn new() -> Self {
        Self {
            running: true,
            configured: false,
            keyboard: None,
            pointer: None,
            keys: 0,
            buttons: 0,
            motions: 0,
        }
    }
}

wayland_client::delegate_noop!(App: ignore wl_compositor::WlCompositor);

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for App {
    fn event(
        _state: &mut Self,
        _proxy: &wl_registry::WlRegistry,
        _event: wl_registry::Event,
        _data: &GlobalListContents,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}
wayland_client::delegate_noop!(App: ignore wl_shm::WlShm);
wayland_client::delegate_noop!(App: ignore wl_shm_pool::WlShmPool);
wayland_client::delegate_noop!(App: ignore wl_region::WlRegion);
wayland_client::delegate_noop!(App: ignore wl_output::WlOutput);
wayland_client::delegate_noop!(App: ignore wl_surface::WlSurface);

impl Dispatch<wl_buffer::WlBuffer, ()> for App {
    fn event(
        _state: &mut Self,
        _proxy: &wl_buffer::WlBuffer,
        _event: wl_buffer::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_seat::WlSeat, ()> for App {
    fn event(
        state: &mut Self,
        proxy: &wl_seat::WlSeat,
        event: wl_seat::Event,
        _data: &(),
        _conn: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_seat::Event::Capabilities { capabilities } = event
            && let WEnum::Value(caps) = capabilities
        {
            if caps.contains(wl_seat::Capability::Keyboard) && state.keyboard.is_none() {
                state.keyboard = Some(proxy.get_keyboard(qh, ()));
                println!("[wlprobe] keyboard bound");
            }
            if caps.contains(wl_seat::Capability::Pointer) && state.pointer.is_none() {
                state.pointer = Some(proxy.get_pointer(qh, ()));
                println!("[wlprobe] pointer bound");
            }
        }
    }
}

impl Dispatch<wl_keyboard::WlKeyboard, ()> for App {
    fn event(
        state: &mut Self,
        _proxy: &wl_keyboard::WlKeyboard,
        event: wl_keyboard::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        match event {
            wl_keyboard::Event::Key { key, state: key_state, .. } => {
                state.keys += 1;
                println!("[wlprobe] key={key} state={key_state:?} total={}", state.keys);
            }
            wl_keyboard::Event::Enter { .. } => println!("[wlprobe] keyboard enter"),
            wl_keyboard::Event::Leave { .. } => println!("[wlprobe] keyboard leave"),
            _ => {}
        }
    }
}

impl Dispatch<wl_pointer::WlPointer, ()> for App {
    fn event(
        state: &mut Self,
        _proxy: &wl_pointer::WlPointer,
        event: wl_pointer::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        match event {
            wl_pointer::Event::Enter { surface_x, surface_y, .. } => {
                println!("[wlprobe] pointer enter at {surface_x:.0},{surface_y:.0}");
            }
            wl_pointer::Event::Motion { surface_x, surface_y, .. } => {
                state.motions += 1;
                if state.motions % 20 == 0 {
                    println!(
                        "[wlprobe] pointer motion {surface_x:.0},{surface_y:.0} ({} samples)",
                        state.motions
                    );
                }
            }
            wl_pointer::Event::Button { button, state: button_state, .. } => {
                state.buttons += 1;
                println!("[wlprobe] button={button} state={button_state:?}");
            }
            wl_pointer::Event::Leave { .. } => println!("[wlprobe] pointer leave"),
            _ => {}
        }
    }
}

impl Dispatch<xdg_wm_base::XdgWmBase, ()> for App {
    fn event(
        _state: &mut Self,
        proxy: &xdg_wm_base::XdgWmBase,
        event: xdg_wm_base::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let xdg_wm_base::Event::Ping { serial } = event {
            proxy.pong(serial);
        }
    }
}

impl Dispatch<xdg_surface::XdgSurface, ()> for App {
    fn event(
        state: &mut Self,
        proxy: &xdg_surface::XdgSurface,
        event: xdg_surface::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let xdg_surface::Event::Configure { serial } = event {
            proxy.ack_configure(serial);
            state.configured = true;
            println!("[wlprobe] configured (serial {serial})");
        }
    }
}

impl Dispatch<xdg_toplevel::XdgToplevel, ()> for App {
    fn event(
        state: &mut Self,
        _proxy: &xdg_toplevel::XdgToplevel,
        event: xdg_toplevel::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        match event {
            xdg_toplevel::Event::Close => {
                println!("[wlprobe] close requested");
                state.running = false;
            }
            xdg_toplevel::Event::Configure { width, height, .. } => {
                println!("[wlprobe] toplevel configure {width}x{height}");
            }
            _ => {}
        }
    }
}

fn make_pool(size: usize) -> Result<(OwnedFd, *mut u8)> {
    let name = CString::new("wlprobe")?;
    let fd = unsafe { libc::memfd_create(name.as_ptr(), libc::MFD_CLOEXEC) };
    if fd < 0 {
        anyhow::bail!("memfd_create: {}", std::io::Error::last_os_error());
    }
    let fd = unsafe { OwnedFd::from_raw_fd(fd) };
    if unsafe { libc::ftruncate(fd.as_raw_fd(), size as i64) } != 0 {
        anyhow::bail!("ftruncate: {}", std::io::Error::last_os_error());
    }
    let ptr = unsafe {
        libc::mmap(
            std::ptr::null_mut(),
            size,
            libc::PROT_READ | libc::PROT_WRITE,
            libc::MAP_SHARED,
            fd.as_raw_fd(),
            0,
        )
    };
    if ptr == libc::MAP_FAILED {
        anyhow::bail!("mmap: {}", std::io::Error::last_os_error());
    }
    Ok((fd, ptr as *mut u8))
}

fn paint(ptr: *mut u8, time: f32) {
    let width = WIDTH as usize;
    let height = HEIGHT as usize;
    let scan = (time * 150.0) % width as f32;
    for y in 0..height {
        for x in 0..width {
            let fx = x as f32 / width as f32;
            let fy = y as f32 / height as f32;
            let mut r = (6.0 + fx * 20.0) as u32;
            let mut g = (18.0 + fy * 70.0) as u32;
            let mut b = (12.0 + fx * 24.0) as u32;
            if (x as f32 - scan).abs() < 14.0 || (x as f32 - (scan - 40.0).rem_euclid(width as f32)).abs() < 4.0 {
                r = 40;
                g = 210;
                b = 110;
            }
            let value = (r << 16) | (g << 8) | b;
            unsafe {
                *(ptr as *mut u32).add(y * width + x) = value;
            }
        }
    }
}

fn main() -> Result<()> {
    let conn = Connection::connect_to_env()?;
    let (globals, mut event_queue) = registry_queue_init::<App>(&conn)?;
    let qh = event_queue.handle();

    let compositor: wl_compositor::WlCompositor = globals.bind(&qh, 4..=4, ())?;
    let shm: wl_shm::WlShm = globals.bind(&qh, 1..=1, ())?;
    let seat: wl_seat::WlSeat = globals.bind(&qh, 4..=7, ())?;
    let wm_base: xdg_wm_base::XdgWmBase = globals.bind(&qh, 1..=2, ())?;

    let surface = compositor.create_surface(&qh, ());
    let xdg_surface = wm_base.get_xdg_surface(&surface, &qh, ());
    let toplevel = xdg_surface.get_toplevel(&qh, ());
    toplevel.set_title("wlprobe // M7".to_string());
    let _ = &seat;
    surface.commit();

    let mut app = App::new();
    event_queue.roundtrip(&mut app)?;
    if !app.configured {
        anyhow::bail!("no xdg configure received");
    }

    let stride = WIDTH * 4;
    let size = (stride * HEIGHT) as usize;
    let (fd, pixels) = make_pool(size)?;
    let pool = shm.create_pool(fd.as_fd(), size as i32, &qh, ());
    let buffer = pool.create_buffer(
        0,
        WIDTH,
        HEIGHT,
        stride,
        wl_shm::Format::Xrgb8888,
        &qh,
        (),
    );
    println!("[wlprobe] window ready {WIDTH}x{HEIGHT}, timeframe 25s");

    let start = Instant::now();
    let mut frames = 0u32;
    while app.running && start.elapsed() < Duration::from_secs(25) {
        paint(pixels, start.elapsed().as_secs_f32());
        surface.attach(Some(&buffer), 0, 0);
        surface.damage(0, 0, WIDTH, HEIGHT);
        surface.commit();
        conn.flush()?;
        event_queue.roundtrip(&mut app)?;
        frames += 1;
        std::thread::sleep(Duration::from_millis(30));
    }

    println!(
        "[wlprobe] done after {frames} frames, keys={} buttons={} motions={}",
        app.keys, app.buttons, app.motions
    );
    Ok(())
}
