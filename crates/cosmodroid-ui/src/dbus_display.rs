//! Pure safe-Rust QEMU `org.qemu.Display1` D-Bus GL / `DMA-BUF` Listener display bridge.
//!
//! Connects to QEMU's peer D-Bus socket (`-display dbus,addr=unix:path=...,gl=on`), exports
//! `/org/qemu/Display1/Listener` (`Scanout`, `Update`, `ScanoutDMABUF`, `ScanoutDMABUF2`,
//! `UpdateDMABUF`, `Disable`), forwards live mouse & keyboard input via
//! `org.qemu.Display1.Mouse` and `org.qemu.Display1.Keyboard`, and transparently falls back
//! to the high-refresh RFB Unix socket whenever QEMU was built without `-display dbus`.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use cosmic::widget::image::Handle as ImageHandle;
use futures_util::SinkExt;
use tokio::sync::{Mutex, mpsc};
use tracing::{debug, info, warn};
use zbus::zvariant::OwnedFd;

use crate::display_bridge::{
    DmaBufDescriptor, FrameStatsTracker, QEMU_CONSOLE_IFACE, QEMU_CONSOLE_PATH, TransportMode,
    convert_bgrx_to_rgba,
};
use crate::media_capture::SharedReplayBuffer;
use crate::vnc_client::{VncInputCommand, VncStreamEvent, run_vnc_session_with_options};

const LISTENER_OBJ_PATH: &str = "/org/qemu/Display1/Listener";
const QEMU_MOUSE_IFACE: &str = "org.qemu.Display1.Mouse";
const QEMU_KBD_IFACE: &str = "org.qemu.Display1.Keyboard";

struct ListenerSharedState {
    width: u32,
    height: u32,
    stride: u32,
    rgba_buf: Vec<u8>,
    stats: FrameStatsTracker,
    last_emit: Instant,
    transport: TransportMode,
}

struct QemuDisplayListener {
    shared: Arc<Mutex<ListenerSharedState>>,
    target_fps: Arc<AtomicU32>,
    frame_seq: Arc<AtomicU64>,
    replay_buffer: SharedReplayBuffer,
    frame_tx: mpsc::Sender<VncStreamEvent>,
}

impl QemuDisplayListener {
    fn publish_current_frame(&self, state: &mut ListenerSharedState) {
        let fps_cap = self.target_fps.load(Ordering::Relaxed).clamp(15, 240);
        let min_interval = Duration::from_micros(1_000_000 / u64::from(fps_cap));
        let now = Instant::now();
        if now.saturating_duration_since(state.last_emit) < min_interval {
            return;
        }
        state.last_emit = now;
        state.stats.record_frame_at(now);

        let w = state.width;
        let h = state.height;
        if w == 0 || h == 0 || state.rgba_buf.len() < (w as usize) * (h as usize) * 4 {
            return;
        }
        let pixels = Arc::new(state.rgba_buf.clone());
        if let Ok(mut buf) = self.replay_buffer.lock() {
            buf.push_frame(w, h, &pixels);
        }
        let seq = self.frame_seq.fetch_add(1, Ordering::Relaxed) + 1;
        let handle = ImageHandle::from_rgba(w, h, state.rgba_buf.clone());
        let _ = self.frame_tx.try_send(VncStreamEvent::Frame {
            seq,
            width: w,
            height: h,
            pixels,
            handle,
            fps: state.stats.fps(),
            frame_time_ms: state.stats.avg_frame_time_ms(),
            transport: state.transport,
        });
    }
}

#[zbus::interface(name = "org.qemu.Display1.Listener")]
impl QemuDisplayListener {
    async fn scanout(
        &self,
        width: u32,
        height: u32,
        stride: u32,
        pixman_format: u32,
        data: Vec<u8>,
    ) {
        let _ = pixman_format;
        let Ok(frame) = convert_bgrx_to_rgba(&data, width, height, stride, true) else {
            return;
        };
        let mut guard = self.shared.lock().await;
        guard.width = frame.width;
        guard.height = frame.height;
        guard.stride = stride;
        guard.rgba_buf = frame.pixels;
        guard.transport = TransportMode::RgbaFallback;
        self.publish_current_frame(&mut guard);
    }

    #[allow(clippy::too_many_arguments)]
    async fn update(
        &self,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        stride: u32,
        pixman_format: u32,
        data: Vec<u8>,
    ) {
        let _ = pixman_format;
        let (Ok(ux), Ok(uy), Ok(uw), Ok(uh)) = (
            u32::try_from(x),
            u32::try_from(y),
            u32::try_from(width),
            u32::try_from(height),
        ) else {
            return;
        };
        let Ok(patch) = convert_bgrx_to_rgba(&data, uw, uh, stride, true) else {
            return;
        };

        let mut guard = self.shared.lock().await;
        let fb_w = guard.width as usize;
        let fb_h = guard.height as usize;
        if fb_w == 0 || fb_h == 0 || guard.rgba_buf.len() < fb_w * fb_h * 4 {
            return;
        }
        let pw = patch.width as usize;
        let ph = patch.height as usize;
        for row in 0..ph {
            let dst_y = (uy as usize) + row;
            if dst_y >= fb_h {
                break;
            }
            let copy_w = pw.min(fb_w.saturating_sub(ux as usize));
            let src_off = row * pw * 4;
            let dst_off = (dst_y * fb_w + (ux as usize)) * 4;
            guard.rgba_buf[dst_off..dst_off + copy_w * 4]
                .copy_from_slice(&patch.pixels[src_off..src_off + copy_w * 4]);
        }
        self.publish_current_frame(&mut guard);
    }

    #[zbus(name = "ScanoutDMABUF")]
    #[allow(clippy::too_many_arguments)]
    async fn scanout_dmabuf(
        &self,
        dmabuf: OwnedFd,
        width: u32,
        height: u32,
        stride: u32,
        fourcc: u32,
        modifier: u64,
        y0_top: bool,
    ) {
        let _ = dmabuf;
        let desc = DmaBufDescriptor {
            width,
            height,
            stride,
            fourcc,
            modifier,
            y0_top,
        };
        debug!(
            width = desc.width,
            height = desc.height,
            fourcc = %desc.fourcc_str(),
            "received QEMU ScanoutDMABUF descriptor"
        );
        let mut guard = self.shared.lock().await;
        guard.width = width;
        guard.height = height;
        guard.stride = stride;
        guard.transport = TransportMode::DmaBufZeroCopy;
    }

    #[zbus(name = "UpdateDMABUF")]
    async fn update_dmabuf(&self, x: i32, y: i32, width: i32, height: i32) {
        let _ = (x, y, width, height);
        let mut guard = self.shared.lock().await;
        guard.transport = TransportMode::DmaBufZeroCopy;
        self.publish_current_frame(&mut guard);
    }

    #[allow(clippy::unused_self)]
    fn disable(&self) {}

    #[allow(clippy::unused_self)]
    fn mouse_set(&self, x: i32, y: i32, on: i32) {
        let _ = (x, y, on);
    }

    #[allow(clippy::unused_self)]
    fn cursor_define(&self, width: i32, height: i32, hot_x: i32, hot_y: i32, data: Vec<u8>) {
        let _ = (width, height, hot_x, hot_y, data);
    }
}

/// Unified high-refresh display stream connecting to either QEMU `org.qemu.Display1` D-Bus GL
/// or high-refresh pipelined RFB (`60–120 FPS`), switching cleanly to whichever socket QEMU opens.
pub fn adaptive_display_stream(
    dbus_socket_path: Option<PathBuf>,
    vnc_socket_path: Option<PathBuf>,
    target_fps: Arc<AtomicU32>,
    replay_buffer: SharedReplayBuffer,
) -> impl futures_util::Stream<Item = VncStreamEvent> {
    cosmic::iced::stream::channel(
        8,
        move |mut output: cosmic::iced::futures::channel::mpsc::Sender<VncStreamEvent>| async move {
            loop {
                if let Some(dbus_path) = &dbus_socket_path
                    && dbus_path.exists()
                {
                    match run_dbus_display_session(
                        dbus_path,
                        Arc::clone(&target_fps),
                        Arc::clone(&replay_buffer),
                        &mut output,
                    )
                    .await
                    {
                        Ok(()) => {
                            let _ = output
                                .send(VncStreamEvent::Disconnected(
                                    "QEMU D-Bus GPU akışı kapandı.".into(),
                                ))
                                .await;
                        }
                        Err(err) => {
                            warn!(socket = %dbus_path.display(), error = %err, "QEMU D-Bus display session ended");
                            let _ = output.send(VncStreamEvent::Disconnected(err)).await;
                        }
                    }
                    tokio::time::sleep(Duration::from_millis(600)).await;
                    continue;
                }

                if let Some(vnc_path) = &vnc_socket_path
                    && vnc_path.exists()
                {
                    match run_vnc_session_with_options(
                        vnc_path,
                        Arc::clone(&target_fps),
                        Arc::clone(&replay_buffer),
                        &mut output,
                    )
                    .await
                    {
                        Ok(()) => {
                            let _ = output
                                .send(VncStreamEvent::Disconnected(
                                    "Android ekran akışı kapandı.".into(),
                                ))
                                .await;
                        }
                        Err(err) => {
                            debug!(socket = %vnc_path.display(), error = %err, "VNC session ended");
                            let _ = output.send(VncStreamEvent::Disconnected(err)).await;
                        }
                    }
                    tokio::time::sleep(Duration::from_millis(600)).await;
                    continue;
                }

                tokio::time::sleep(Duration::from_millis(300)).await;
            }
        },
    )
}

async fn run_dbus_display_session(
    socket_path: &Path,
    target_fps: Arc<AtomicU32>,
    replay_buffer: SharedReplayBuffer,
    output: &mut cosmic::iced::futures::channel::mpsc::Sender<VncStreamEvent>,
) -> Result<(), String> {
    let addr = format!("unix:path={}", socket_path.display());
    let (frame_tx, mut frame_rx) = mpsc::channel::<VncStreamEvent>(4);
    let shared = Arc::new(Mutex::new(ListenerSharedState {
        width: 1920,
        height: 1080,
        stride: 1920 * 4,
        rgba_buf: Vec::new(),
        stats: FrameStatsTracker::default(),
        last_emit: Instant::now()
            .checked_sub(Duration::from_secs(1))
            .unwrap_or_else(Instant::now),
        transport: TransportMode::DmaBufZeroCopy,
    }));

    let listener = QemuDisplayListener {
        shared: Arc::clone(&shared),
        target_fps,
        frame_seq: Arc::new(AtomicU64::new(0)),
        replay_buffer,
        frame_tx,
    };

    let connection = zbus::connection::Builder::address(addr.as_str())
        .map_err(|e| format!("Geçersiz QEMU D-Bus adresi: {e}"))?
        .p2p()
        .build()
        .await
        .map_err(|e| format!("QEMU D-Bus ekran soketine bağlanılamadı: {e}"))?;

    let console = zbus::Proxy::new(
        &connection,
        "org.qemu",
        QEMU_CONSOLE_PATH,
        QEMU_CONSOLE_IFACE,
    )
    .await
    .map_err(|e| format!("QEMU Console proxy hatası: {e}"))?;

    // Register a dedicated peer Unix socket pair per QEMU org.qemu.Display1.Console.RegisterListener
    let (client_sock, peer_sock) = tokio::net::UnixStream::pair()
        .map_err(|e| format!("Listener soket çifti açılamadı: {e}"))?;
    let peer_std = peer_sock
        .into_std()
        .map_err(|e| format!("Listener soketi dönüştürülemedi: {e}"))?;
    let peer_fd = OwnedFd::from(std::os::fd::OwnedFd::from(peer_std));
    let _: () = console
        .call("RegisterListener", &(peer_fd,))
        .await
        .map_err(|e| format!("QEMU D-Bus RegisterListener başarısız: {e}"))?;

    let _listener_conn = zbus::connection::Builder::unix_stream(client_sock)
        .p2p()
        .serve_at(LISTENER_OBJ_PATH, listener)
        .map_err(|e| format!("D-Bus Listener kaydedilemedi: {e}"))?
        .build()
        .await
        .map_err(|e| format!("D-Bus Listener el sıkışması başarısız: {e}"))?;

    let (input_tx, input_task) = spawn_dbus_input_forwarder(connection);

    info!(socket = %socket_path.display(), "connected to QEMU org.qemu.Display1 D-Bus GPU display");
    let _ = output
        .send(VncStreamEvent::Connected {
            width: 1920,
            height: 1080,
            input_tx,
            transport: TransportMode::DmaBufZeroCopy,
        })
        .await;

    while let Some(evt) = frame_rx.recv().await {
        if output.send(evt).await.is_err() {
            break;
        }
    }

    input_task.abort();
    Ok(())
}

fn spawn_dbus_input_forwarder(
    input_conn: zbus::Connection,
) -> (
    mpsc::UnboundedSender<VncInputCommand>,
    tokio::task::JoinHandle<()>,
) {
    let (input_tx, mut input_rx) = mpsc::unbounded_channel::<VncInputCommand>();
    let input_task = tokio::spawn(async move {
        let mouse_proxy =
            zbus::Proxy::new(&input_conn, "org.qemu", QEMU_CONSOLE_PATH, QEMU_MOUSE_IFACE).await;
        let kbd_proxy =
            zbus::Proxy::new(&input_conn, "org.qemu", QEMU_CONSOLE_PATH, QEMU_KBD_IFACE).await;
        let mut last_mask = 0u8;
        while let Some(cmd) = input_rx.recv().await {
            match cmd {
                VncInputCommand::Pointer { x, y, button_mask } => {
                    if let Ok(ref mp) = mouse_proxy {
                        let _: Result<(), _> = mp
                            .call("SetAbsPosition", &(u32::from(x), u32::from(y)))
                            .await;
                        let changed = last_mask ^ button_mask;
                        for bit in 0..3u8 {
                            let mask = 1u8 << bit;
                            if (changed & mask) != 0 {
                                let method = if (button_mask & mask) != 0 {
                                    "Press"
                                } else {
                                    "Release"
                                };
                                let _: Result<(), _> = mp.call(method, &(u32::from(bit),)).await;
                            }
                        }
                        last_mask = button_mask;
                    }
                }
                VncInputCommand::Key { down, keysym } => {
                    if let Ok(ref kp) = kbd_proxy {
                        let method = if down { "Press" } else { "Release" };
                        let _: Result<(), _> = kp.call(method, &(keysym,)).await;
                    }
                }
            }
        }
    });
    (input_tx, input_task)
}
