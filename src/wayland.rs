//! Wayland client using zwlr_layer_shell_v1 (OVERLAY, TOP|RIGHT, click-through) and wl_shm.

use std::ffi::CString;
use std::os::unix::io::{AsFd, AsRawFd, BorrowedFd, FromRawFd, OwnedFd};

use wayland_client::protocol::{
    wl_buffer, wl_compositor, wl_region, wl_registry, wl_shm, wl_shm_pool, wl_surface,
};
use wayland_client::{Connection, Dispatch, EventQueue, QueueHandle};
use wayland_protocols_wlr::layer_shell::v1::client::{zwlr_layer_shell_v1, zwlr_layer_surface_v1};

use crate::render::RenderedFrame;

pub struct OverlayClient {
    pub conn: Connection,
    event_queue: EventQueue<State>,
    state: State,
    margin: i32,
}

#[derive(Default)]
struct State {
    compositor: Option<wl_compositor::WlCompositor>,
    shm: Option<wl_shm::WlShm>,
    layer_shell: Option<zwlr_layer_shell_v1::ZwlrLayerShellV1>,

    surface: Option<wl_surface::WlSurface>,
    layer_surface: Option<zwlr_layer_surface_v1::ZwlrLayerSurfaceV1>,
    buffer: Option<wl_buffer::WlBuffer>,
    pool: Option<wl_shm_pool::WlShmPool>,
    shm_fd: Option<OwnedFd>,
    shm_len: usize,
    configured: bool,
    visible: bool,
}

impl OverlayClient {
    pub fn connect(margin: i32) -> Result<Self, String> {
        let conn = Connection::connect_to_env()
            .map_err(|e| format!("failed to connect to Wayland: {e}"))?;
        let display = conn.display();
        let mut event_queue = conn.new_event_queue();
        let qh = event_queue.handle();

        let mut state = State::default();
        display.get_registry(&qh, ());
        event_queue
            .roundtrip(&mut state)
            .map_err(|e| format!("Wayland roundtrip failed: {e}"))?;

        if state.compositor.is_none() || state.shm.is_none() || state.layer_shell.is_none() {
            return Err(
                "Wayland compositor does not expose required globals (wl_compositor, wl_shm, zwlr_layer_shell_v1)"
                    .to_string(),
            );
        }

        Ok(Self {
            conn,
            event_queue,
            state,
            margin,
        })
    }

    pub fn fd(&self) -> std::os::unix::io::RawFd {
        use std::os::unix::io::AsRawFd;
        self.conn.as_fd().as_raw_fd()
    }

    pub fn dispatch_pending(&mut self) -> Result<(), String> {
        let _ = self.conn.flush();
        if let Some(guard) = self.conn.prepare_read() {
            let _ = guard.read();
        }
        self.event_queue
            .dispatch_pending(&mut self.state)
            .map_err(|e| format!("Wayland dispatch failed: {e}"))?;
        Ok(())
    }

    pub fn show(&mut self, frame: &RenderedFrame) -> Result<(), String> {
        if !self.state.visible {
            let qh = self.event_queue.handle();
            let compositor = self.state.compositor.as_ref().unwrap();
            let layer_shell = self.state.layer_shell.as_ref().unwrap();

            let surface = compositor.create_surface(&qh, ());
            // Empty input region => total click-through.
            let empty_region = compositor.create_region(&qh, ());
            surface.set_input_region(Some(&empty_region));
            empty_region.destroy();

            let layer_surface = layer_shell.get_layer_surface(
                &surface,
                None,
                zwlr_layer_shell_v1::Layer::Overlay,
                "sysoverlay".to_string(),
                &qh,
                (),
            );
            layer_surface.set_anchor(
                zwlr_layer_surface_v1::Anchor::Top | zwlr_layer_surface_v1::Anchor::Right,
            );
            layer_surface.set_margin(self.margin, self.margin, 0, 0);
            layer_surface.set_exclusive_zone(0);
            layer_surface
                .set_keyboard_interactivity(zwlr_layer_surface_v1::KeyboardInteractivity::None);
            layer_surface.set_size(frame.width as u32, frame.height as u32);
            surface.commit();

            self.state.surface = Some(surface);
            self.state.layer_surface = Some(layer_surface);
            self.state.configured = false;
            self.state.visible = true;

            self.event_queue
                .roundtrip(&mut self.state)
                .map_err(|e| format!("Wayland configure roundtrip failed: {e}"))?;
        }

        self.present(frame)
    }

    pub fn present(&mut self, frame: &RenderedFrame) -> Result<(), String> {
        if !self.state.visible {
            return Ok(());
        }
        let qh = self.event_queue.handle();
        let shm = self.state.shm.as_ref().unwrap();
        let surface = self.state.surface.as_ref().unwrap();
        let layer_surface = self.state.layer_surface.as_ref().unwrap();

        let size = frame.pixels.len();
        if self.state.shm_fd.is_none() || self.state.shm_len != size {
            if let Some(old_buf) = self.state.buffer.take() {
                old_buf.destroy();
            }
            if let Some(old_pool) = self.state.pool.take() {
                old_pool.destroy();
            }
            let fd = create_shm_fd(size)?;
            let pool = shm.create_pool(unsafe { BorrowedFd::borrow_raw(fd.as_raw_fd()) }, size as i32, &qh, ());
            self.state.shm_fd = Some(fd);
            self.state.shm_len = size;
            self.state.pool = Some(pool);
        }

        let fd = self.state.shm_fd.as_ref().unwrap();
        write_shm_bytes(fd, &frame.pixels)?;

        if let Some(old_buf) = self.state.buffer.take() {
            old_buf.destroy();
        }
        let pool = self.state.pool.as_ref().unwrap();
        let buffer = pool.create_buffer(
            0,
            frame.width as i32,
            frame.height as i32,
            (frame.width * 4) as i32,
            wl_shm::Format::Argb8888,
            &qh,
            (),
        );

        layer_surface.set_size(frame.width as u32, frame.height as u32);
        surface.attach(Some(&buffer), 0, 0);
        surface.damage_buffer(0, 0, frame.width as i32, frame.height as i32);
        surface.commit();

        self.state.buffer = Some(buffer);
        let _ = self.conn.flush();
        Ok(())
    }

    pub fn hide(&mut self) {
        if !self.state.visible {
            return;
        }
        if let Some(buf) = self.state.buffer.take() {
            buf.destroy();
        }
        if let Some(pool) = self.state.pool.take() {
            pool.destroy();
        }
        self.state.shm_fd = None;
        self.state.shm_len = 0;
        if let Some(ls) = self.state.layer_surface.take() {
            ls.destroy();
        }
        if let Some(s) = self.state.surface.take() {
            s.destroy();
        }
        self.state.configured = false;
        self.state.visible = false;
        let _ = self.conn.flush();
    }
}

fn create_shm_fd(size: usize) -> Result<OwnedFd, String> {
    let name = CString::new("sysoverlay-shm").unwrap();
    let raw = unsafe { libc::memfd_create(name.as_ptr(), libc::MFD_CLOEXEC) };
    if raw < 0 {
        return Err("memfd_create failed".to_string());
    }
    let fd = unsafe { OwnedFd::from_raw_fd(raw) };
    if unsafe { libc::ftruncate(fd.as_raw_fd(), size as libc::off_t) } < 0 {
        return Err("ftruncate failed".to_string());
    }
    Ok(fd)
}

fn write_shm_bytes(fd: &OwnedFd, data: &[u8]) -> Result<(), String> {
    let n = unsafe {
        libc::pwrite(
            fd.as_raw_fd(),
            data.as_ptr() as *const libc::c_void,
            data.len(),
            0,
        )
    };
    if n < 0 || n as usize != data.len() {
        return Err("pwrite to shm fd failed".to_string());
    }
    Ok(())
}

impl Dispatch<wl_registry::WlRegistry, ()> for State {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global {
            name,
            interface,
            version,
        } = event
        {
            match interface.as_str() {
                "wl_compositor" => {
                    state.compositor =
                        Some(registry.bind::<wl_compositor::WlCompositor, _, _>(name, version.min(4), qh, ()));
                }
                "wl_shm" => {
                    state.shm = Some(registry.bind::<wl_shm::WlShm, _, _>(name, 1, qh, ()));
                }
                "zwlr_layer_shell_v1" => {
                    state.layer_shell = Some(
                        registry.bind::<zwlr_layer_shell_v1::ZwlrLayerShellV1, _, _>(
                            name,
                            version.min(4),
                            qh,
                            (),
                        ),
                    );
                }
                _ => {}
            }
        }
    }
}

impl Dispatch<zwlr_layer_surface_v1::ZwlrLayerSurfaceV1, ()> for State {
    fn event(
        state: &mut Self,
        ls: &zwlr_layer_surface_v1::ZwlrLayerSurfaceV1,
        event: zwlr_layer_surface_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            zwlr_layer_surface_v1::Event::Configure { serial, .. } => {
                ls.ack_configure(serial);
                state.configured = true;
            }
            zwlr_layer_surface_v1::Event::Closed => {
                state.visible = false;
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_compositor::WlCompositor, ()> for State {
    fn event(_: &mut Self, _: &wl_compositor::WlCompositor, _: wl_compositor::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}
impl Dispatch<wl_surface::WlSurface, ()> for State {
    fn event(_: &mut Self, _: &wl_surface::WlSurface, _: wl_surface::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}
impl Dispatch<wl_region::WlRegion, ()> for State {
    fn event(_: &mut Self, _: &wl_region::WlRegion, _: wl_region::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}
impl Dispatch<wl_shm::WlShm, ()> for State {
    fn event(_: &mut Self, _: &wl_shm::WlShm, _: wl_shm::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}
impl Dispatch<wl_shm_pool::WlShmPool, ()> for State {
    fn event(_: &mut Self, _: &wl_shm_pool::WlShmPool, _: wl_shm_pool::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}
impl Dispatch<wl_buffer::WlBuffer, ()> for State {
    fn event(_: &mut Self, _: &wl_buffer::WlBuffer, _: wl_buffer::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}
impl Dispatch<zwlr_layer_shell_v1::ZwlrLayerShellV1, ()> for State {
    fn event(_: &mut Self, _: &zwlr_layer_shell_v1::ZwlrLayerShellV1, _: zwlr_layer_shell_v1::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}
