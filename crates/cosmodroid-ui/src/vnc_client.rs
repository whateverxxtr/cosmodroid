//! Pure safe-Rust RFB 3.8 (VNC) client over a local Unix domain socket for embedding
//! QEMU's headless Android display (`-display egl-headless` / `-display none` + `-vnc unix:...`)
//! directly inside the `libcosmic` viewport with zero external windows.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cosmic::widget::image::Handle as ImageHandle;
use futures_util::SinkExt;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;
use tokio::sync::mpsc;
use tracing::{debug, info, warn};

use crate::display_bridge::{FrameStatsTracker, TransportMode};
use crate::media_capture::{ReplayClipBuffer, SharedReplayBuffer};

const RFB_VERSION_3_8: &[u8; 12] = b"RFB 003.008\n";
const SECURITY_TYPE_NONE: u8 = 1;
const ENCODING_RAW: i32 = 0;
const ENCODING_COPY_RECT: i32 = 1;
const ENCODING_DESKTOP_SIZE: i32 = -223;
const MAX_DIMENSION: usize = 8192;

/// Interactive mouse or keyboard input forwarded from the embedded COSMIC viewport to QEMU.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VncInputCommand {
    /// RFB `PointerEvent` (message type `5`).
    Pointer { x: u16, y: u16, button_mask: u8 },
    /// RFB `KeyEvent` (message type `4`) using standard X11 keysyms.
    Key { down: bool, keysym: u32 },
}

/// Live events emitted by the background display subscription (`RFB` or `QEMU D-Bus`) to `libcosmic`.
#[derive(Debug, Clone)]
pub enum VncStreamEvent {
    /// Handshake succeeded; carries the input sender channel for mouse/keyboard events.
    Connected {
        width: u32,
        height: u32,
        input_tx: mpsc::UnboundedSender<VncInputCommand>,
        transport: TransportMode,
    },
    /// New RGBA8888 Android framebuffer ready for direct GPU CAS shader or image presentation.
    Frame {
        seq: u64,
        width: u32,
        height: u32,
        pixels: Arc<Vec<u8>>,
        handle: ImageHandle,
        fps: f32,
        frame_time_ms: f32,
        transport: TransportMode,
    },
    /// Socket disconnected or not yet ready (subscription will keep retrying automatically).
    Disconnected(String),
}

enum WriterCommand {
    Input(VncInputCommand),
    RequestUpdate {
        incremental: bool,
        width: u16,
        height: u16,
    },
}

/// Builds an `iced` async stream that keeps an RFB 3.8 session attached to `socket_path`,
/// automatically reconnecting when QEMU boots or restarts.
pub fn vnc_display_stream(
    socket_path: PathBuf,
) -> impl futures_util::Stream<Item = VncStreamEvent> {
    let fps = Arc::new(AtomicU32::new(60));
    let replay = Arc::new(Mutex::new(ReplayClipBuffer::new(false, 10)));
    cosmic::iced::stream::channel(
        8,
        move |mut output: cosmic::iced::futures::channel::mpsc::Sender<VncStreamEvent>| async move {
            loop {
                if !socket_path.exists() {
                    tokio::time::sleep(Duration::from_millis(350)).await;
                    continue;
                }

                match run_vnc_session_with_options(
                    &socket_path,
                    Arc::clone(&fps),
                    Arc::clone(&replay),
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
                        debug!(socket = %socket_path.display(), error = %err, "VNC session ended");
                        let _ = output.send(VncStreamEvent::Disconnected(err)).await;
                    }
                }
                tokio::time::sleep(Duration::from_millis(600)).await;
            }
        },
    )
}

pub(crate) async fn run_vnc_session_with_options(
    socket_path: &Path,
    target_fps: Arc<AtomicU32>,
    replay_buffer: SharedReplayBuffer,
    output: &mut cosmic::iced::futures::channel::mpsc::Sender<VncStreamEvent>,
) -> Result<(), String> {
    let mut stream = UnixStream::connect(socket_path)
        .await
        .map_err(|e| format!("Ekran soketine bağlanılamadı: {e}"))?;

    let (init_w, init_h) = perform_rfb_handshake(&mut stream).await?;
    send_client_setup(&mut stream, init_w, init_h).await?;

    let (mut read_half, mut write_half) = stream.into_split();
    let (writer_tx, mut writer_rx) = mpsc::unbounded_channel::<WriterCommand>();
    let (input_tx, mut input_rx) = mpsc::unbounded_channel::<VncInputCommand>();

    // Forward UI input events into the single writer task so reads are never cancelled mid-frame.
    let writer_tx_for_input = writer_tx.clone();
    let input_forwarder = tokio::spawn(async move {
        while let Some(cmd) = input_rx.recv().await {
            if writer_tx_for_input.send(WriterCommand::Input(cmd)).is_err() {
                break;
            }
        }
    });

    let writer_task = tokio::spawn(async move {
        while let Some(cmd) = writer_rx.recv().await {
            let bytes: [u8; 10] = match cmd {
                WriterCommand::Input(VncInputCommand::Pointer { x, y, button_mask }) => {
                    let pkt = encode_pointer_event(x, y, button_mask);
                    if write_half.write_all(&pkt).await.is_err() {
                        break;
                    }
                    continue;
                }
                WriterCommand::Input(VncInputCommand::Key { down, keysym }) => {
                    let pkt = encode_key_event(down, keysym);
                    if write_half.write_all(&pkt).await.is_err() {
                        break;
                    }
                    continue;
                }
                WriterCommand::RequestUpdate {
                    incremental,
                    width,
                    height,
                } => encode_framebuffer_update_request(incremental, 0, 0, width, height),
            };
            if write_half.write_all(&bytes).await.is_err() {
                break;
            }
        }
    });

    info!(
        width = init_w,
        height = init_h,
        socket = %socket_path.display(),
        "embedded RFB 3.8 Android display connected"
    );

    let _ = output
        .send(VncStreamEvent::Connected {
            width: u32::from(init_w),
            height: u32::from(init_h),
            input_tx,
            transport: TransportMode::EmbeddedVnc,
        })
        .await;

    let read_result = run_rfb_reader_loop(
        &mut read_half,
        &writer_tx,
        output,
        init_w,
        init_h,
        target_fps,
        replay_buffer,
    )
    .await;

    drop(writer_tx);
    input_forwarder.abort();
    writer_task.abort();

    read_result
}

async fn perform_rfb_handshake(stream: &mut UnixStream) -> Result<(u16, u16), String> {
    let mut server_ver = [0u8; 12];
    stream
        .read_exact(&mut server_ver)
        .await
        .map_err(|e| format!("RFB sürüm okunamadı: {e}"))?;
    if !server_ver.starts_with(b"RFB ") {
        return Err("geçersiz RFB sunucu başlığı".into());
    }
    stream
        .write_all(RFB_VERSION_3_8)
        .await
        .map_err(|e| format!("RFB sürüm yanıtı yazılamadı: {e}"))?;

    let mut sec_count = [0u8; 1];
    stream
        .read_exact(&mut sec_count)
        .await
        .map_err(|e| format!("RFB güvenlik listesi okunamadı: {e}"))?;
    if sec_count[0] == 0 {
        let reason = read_rfb_string(stream).await.unwrap_or_default();
        return Err(format!("RFB sunucusu bağlantıyı reddetti: {reason}"));
    }

    let mut sec_types = vec![0u8; usize::from(sec_count[0])];
    stream
        .read_exact(&mut sec_types)
        .await
        .map_err(|e| format!("RFB güvenlik türleri okunamadı: {e}"))?;
    if !sec_types.contains(&SECURITY_TYPE_NONE) {
        return Err("RFB sunucusu yerel şifresiz oturumu desteklemiyor".into());
    }
    stream
        .write_all(&[SECURITY_TYPE_NONE])
        .await
        .map_err(|e| format!("RFB güvenlik seçimi yazılamadı: {e}"))?;

    let mut sec_result = [0u8; 4];
    stream
        .read_exact(&mut sec_result)
        .await
        .map_err(|e| format!("RFB güvenlik sonucu okunamadı: {e}"))?;
    if u32::from_be_bytes(sec_result) != 0 {
        let reason = read_rfb_string(stream).await.unwrap_or_default();
        return Err(format!("RFB kimlik doğrulama hatası: {reason}"));
    }

    // ClientInit: shared = 1
    stream
        .write_all(&[1u8])
        .await
        .map_err(|e| format!("ClientInit gönderilemedi: {e}"))?;

    // ServerInit: width(2) + height(2) + pixel_format(16) + name_len(4) + name
    let mut header = [0u8; 24];
    stream
        .read_exact(&mut header)
        .await
        .map_err(|e| format!("ServerInit okunamadı: {e}"))?;
    let width = u16::from_be_bytes([header[0], header[1]]);
    let height = u16::from_be_bytes([header[2], header[3]]);
    let name_len = u32::from_be_bytes([header[20], header[21], header[22], header[23]]) as usize;
    if name_len > 0 && name_len <= 65_536 {
        let mut name_buf = vec![0u8; name_len];
        stream
            .read_exact(&mut name_buf)
            .await
            .map_err(|e| format!("ServerInit adı okunamadı: {e}"))?;
    }

    if width == 0
        || height == 0
        || usize::from(width) > MAX_DIMENSION
        || usize::from(height) > MAX_DIMENSION
    {
        return Err(format!("geçersiz ekran boyutu: {width}x{height}"));
    }

    Ok((width, height))
}

async fn send_client_setup(stream: &mut UnixStream, width: u16, height: u16) -> Result<(), String> {
    // SetPixelFormat: 32bpp, depth 24, little-endian, true-color, RGB888 at byte offsets 0,1,2 -> RGBA!
    let mut set_pf = [0u8; 20];
    set_pf[0] = 0; // SetPixelFormat
    set_pf[4] = 32; // bits-per-pixel
    set_pf[5] = 24; // depth
    set_pf[6] = 0; // big-endian = false
    set_pf[7] = 1; // true-colour = true
    set_pf[8..10].copy_from_slice(&255u16.to_be_bytes());
    set_pf[10..12].copy_from_slice(&255u16.to_be_bytes());
    set_pf[12..14].copy_from_slice(&255u16.to_be_bytes());
    set_pf[14] = 0; // red-shift
    set_pf[15] = 8; // green-shift
    set_pf[16] = 16; // blue-shift
    stream
        .write_all(&set_pf)
        .await
        .map_err(|e| format!("SetPixelFormat yazılamadı: {e}"))?;

    // SetEncodings: Raw (0), CopyRect (1), DesktopSize (-223)
    let mut set_enc = Vec::with_capacity(16);
    set_enc.extend_from_slice(&[2u8, 0u8, 0u8, 3u8]);
    set_enc.extend_from_slice(&ENCODING_RAW.to_be_bytes());
    set_enc.extend_from_slice(&ENCODING_COPY_RECT.to_be_bytes());
    set_enc.extend_from_slice(&ENCODING_DESKTOP_SIZE.to_be_bytes());
    stream
        .write_all(&set_enc)
        .await
        .map_err(|e| format!("SetEncodings yazılamadı: {e}"))?;

    // Request initial full framebuffer
    let req = encode_framebuffer_update_request(false, 0, 0, width, height);
    stream
        .write_all(&req)
        .await
        .map_err(|e| format!("İlk ekran karesi istenemedi: {e}"))?;

    Ok(())
}

async fn run_rfb_reader_loop(
    reader: &mut tokio::net::unix::OwnedReadHalf,
    writer_tx: &mpsc::UnboundedSender<WriterCommand>,
    output: &mut cosmic::iced::futures::channel::mpsc::Sender<VncStreamEvent>,
    mut fb_w: u16,
    mut fb_h: u16,
    target_fps: Arc<AtomicU32>,
    replay_buffer: SharedReplayBuffer,
) -> Result<(), String> {
    let mut framebuffer = vec![0u8; usize::from(fb_w) * usize::from(fb_h) * 4];
    let mut scratch: Vec<u8> = Vec::new();
    let mut stats = FrameStatsTracker::default();
    let frame_seq = AtomicU64::new(0);
    let mut last_emit = Instant::now()
        .checked_sub(Duration::from_millis(20))
        .unwrap_or_else(Instant::now);

    loop {
        let mut msg_type = [0u8; 1];
        reader
            .read_exact(&mut msg_type)
            .await
            .map_err(|e| format!("RFB akışı kesildi: {e}"))?;

        match msg_type[0] {
            0 => {
                let (dirty, resized) = read_framebuffer_update(
                    reader,
                    &mut framebuffer,
                    &mut scratch,
                    &mut fb_w,
                    &mut fb_h,
                )
                .await?;

                // Pipeline the next frame request immediately before UI upload so QEMU stays busy
                if writer_tx
                    .send(WriterCommand::RequestUpdate {
                        incremental: !resized,
                        width: fb_w,
                        height: fb_h,
                    })
                    .is_err()
                {
                    return Ok(());
                }

                if dirty && !resized {
                    let now = Instant::now();
                    let fps_cap = target_fps.load(Ordering::Relaxed).clamp(15, 240);
                    let target_interval = Duration::from_micros(1_000_000 / u64::from(fps_cap));
                    if let Some(remaining) =
                        target_interval.checked_sub(now.saturating_duration_since(last_emit))
                    {
                        tokio::time::sleep(remaining).await;
                    }
                    let emit_at = Instant::now();
                    stats.record_frame_at(emit_at);
                    last_emit = emit_at;

                    let w = u32::from(fb_w);
                    let h = u32::from(fb_h);
                    let pixels = Arc::new(framebuffer.clone());
                    if let Ok(mut buf) = replay_buffer.lock() {
                        buf.push_frame(w, h, &pixels);
                    }
                    let seq = frame_seq.fetch_add(1, Ordering::Relaxed) + 1;
                    let handle = ImageHandle::from_rgba(w, h, framebuffer.clone());
                    if output
                        .send(VncStreamEvent::Frame {
                            seq,
                            width: w,
                            height: h,
                            pixels,
                            handle,
                            fps: stats.fps(),
                            frame_time_ms: stats.avg_frame_time_ms(),
                            transport: TransportMode::EmbeddedVnc,
                        })
                        .await
                        .is_err()
                    {
                        return Ok(());
                    }
                }
            }
            1 => {
                let mut hdr = [0u8; 5];
                reader
                    .read_exact(&mut hdr)
                    .await
                    .map_err(|e| format!("SetColourMapEntries başlığı okunamadı: {e}"))?;
                let n = usize::from(u16::from_be_bytes([hdr[3], hdr[4]]));
                drain_exact(reader, n * 6).await?;
            }
            2 => {}
            3 => {
                let mut hdr = [0u8; 7];
                reader
                    .read_exact(&mut hdr)
                    .await
                    .map_err(|e| format!("ServerCutText başlığı okunamadı: {e}"))?;
                let len = u32::from_be_bytes([hdr[3], hdr[4], hdr[5], hdr[6]]) as usize;
                drain_exact(reader, len).await?;
            }
            other => {
                return Err(format!("beklenmeyen RFB sunucu mesaj türü: {other}"));
            }
        }
    }
}

async fn read_framebuffer_update(
    reader: &mut tokio::net::unix::OwnedReadHalf,
    framebuffer: &mut Vec<u8>,
    scratch: &mut Vec<u8>,
    fb_w: &mut u16,
    fb_h: &mut u16,
) -> Result<(bool, bool), String> {
    let mut hdr = [0u8; 3];
    reader
        .read_exact(&mut hdr)
        .await
        .map_err(|e| format!("FramebufferUpdate başlığı okunamadı: {e}"))?;
    let num_rects = u16::from_be_bytes([hdr[1], hdr[2]]);

    let mut resized = false;
    let mut dirty = false;

    for _ in 0..num_rects {
        let mut rect_hdr = [0u8; 12];
        reader
            .read_exact(&mut rect_hdr)
            .await
            .map_err(|e| format!("Rect başlığı okunamadı: {e}"))?;
        let rx = u16::from_be_bytes([rect_hdr[0], rect_hdr[1]]);
        let ry = u16::from_be_bytes([rect_hdr[2], rect_hdr[3]]);
        let rw = u16::from_be_bytes([rect_hdr[4], rect_hdr[5]]);
        let rh = u16::from_be_bytes([rect_hdr[6], rect_hdr[7]]);
        let encoding = i32::from_be_bytes([rect_hdr[8], rect_hdr[9], rect_hdr[10], rect_hdr[11]]);

        match encoding {
            ENCODING_RAW => {
                let byte_len = usize::from(rw) * usize::from(rh) * 4;
                scratch.resize(byte_len, 0);
                reader
                    .read_exact(scratch)
                    .await
                    .map_err(|e| format!("Raw piksel verisi okunamadı: {e}"))?;
                blit_raw_rgba(framebuffer, *fb_w, *fb_h, rx, ry, rw, rh, scratch);
                dirty = true;
            }
            ENCODING_COPY_RECT => {
                let mut src_pos = [0u8; 4];
                reader
                    .read_exact(&mut src_pos)
                    .await
                    .map_err(|e| format!("CopyRect verisi okunamadı: {e}"))?;
                let sx = u16::from_be_bytes([src_pos[0], src_pos[1]]);
                let sy = u16::from_be_bytes([src_pos[2], src_pos[3]]);
                copy_rect_rgba(framebuffer, *fb_w, *fb_h, sx, sy, rx, ry, rw, rh);
                dirty = true;
            }
            ENCODING_DESKTOP_SIZE => {
                if rw > 0
                    && rh > 0
                    && usize::from(rw) <= MAX_DIMENSION
                    && usize::from(rh) <= MAX_DIMENSION
                {
                    *fb_w = rw;
                    *fb_h = rh;
                    framebuffer.clear();
                    framebuffer.resize(usize::from(*fb_w) * usize::from(*fb_h) * 4, 0);
                    resized = true;
                    debug!(width = *fb_w, height = *fb_h, "Android display resized");
                }
            }
            other => {
                warn!(encoding = other, "unsupported RFB encoding received");
                return Err(format!("desteklenmeyen RFB kodlaması: {other}"));
            }
        }
    }

    Ok((dirty, resized))
}

async fn read_rfb_string(stream: &mut UnixStream) -> Result<String, String> {
    let mut len_buf = [0u8; 4];
    stream
        .read_exact(&mut len_buf)
        .await
        .map_err(|e| e.to_string())?;
    let len = (u32::from_be_bytes(len_buf) as usize).min(4096);
    let mut bytes = vec![0u8; len];
    stream
        .read_exact(&mut bytes)
        .await
        .map_err(|e| e.to_string())?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

async fn drain_exact(
    reader: &mut tokio::net::unix::OwnedReadHalf,
    mut remaining: usize,
) -> Result<(), String> {
    let mut sink = [0u8; 4096];
    while remaining > 0 {
        let chunk = remaining.min(sink.len());
        reader
            .read_exact(&mut sink[..chunk])
            .await
            .map_err(|e| format!("RFB verisi atlanamadı: {e}"))?;
        remaining -= chunk;
    }
    Ok(())
}

/// Copies a Raw RGBA/RGBX rectangle into the framebuffer and forces alpha to `0xFF`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn blit_raw_rgba(
    fb: &mut [u8],
    fb_w: u16,
    fb_h: u16,
    rx: u16,
    ry: u16,
    rw: u16,
    rh: u16,
    src: &[u8],
) {
    let fw = usize::from(fb_w);
    let fh = usize::from(fb_h);
    let x = usize::from(rx);
    let y = usize::from(ry);
    let w = usize::from(rw);
    let h = usize::from(rh);

    let copy_w = w.min(fw.saturating_sub(x));
    let copy_h = h.min(fh.saturating_sub(y));
    if copy_w == 0 || copy_h == 0 {
        return;
    }

    for row in 0..copy_h {
        let src_start = row * w * 4;
        let dst_start = ((y + row) * fw + x) * 4;
        let row_bytes = copy_w * 4;
        if src_start + row_bytes > src.len() || dst_start + row_bytes > fb.len() {
            break;
        }
        let dst_slice = &mut fb[dst_start..dst_start + row_bytes];
        dst_slice.copy_from_slice(&src[src_start..src_start + row_bytes]);
        let (pixels, _) = dst_slice.as_chunks_mut::<4>();
        for px in pixels {
            px[3] = 0xFF;
        }
    }
}

/// Copies a rectangle from `(sx, sy)` to `(dx, dy)` inside `fb`, safely handling overlap.
#[allow(clippy::too_many_arguments)]
pub(crate) fn copy_rect_rgba(
    fb: &mut [u8],
    fb_w: u16,
    fb_h: u16,
    sx: u16,
    sy: u16,
    dx: u16,
    dy: u16,
    rw: u16,
    rh: u16,
) {
    let fw = usize::from(fb_w);
    let fh = usize::from(fb_h);
    let sx = usize::from(sx);
    let sy = usize::from(sy);
    let dx = usize::from(dx);
    let dy = usize::from(dy);
    let w = usize::from(rw)
        .min(fw.saturating_sub(sx))
        .min(fw.saturating_sub(dx));
    let h = usize::from(rh)
        .min(fh.saturating_sub(sy))
        .min(fh.saturating_sub(dy));
    if w == 0 || h == 0 {
        return;
    }

    let row_bytes = w * 4;
    let mut tmp = vec![0u8; row_bytes * h];
    for row in 0..h {
        let src_off = ((sy + row) * fw + sx) * 4;
        let tmp_off = row * row_bytes;
        tmp[tmp_off..tmp_off + row_bytes].copy_from_slice(&fb[src_off..src_off + row_bytes]);
    }
    for row in 0..h {
        let dst_off = ((dy + row) * fw + dx) * 4;
        let tmp_off = row * row_bytes;
        fb[dst_off..dst_off + row_bytes].copy_from_slice(&tmp[tmp_off..tmp_off + row_bytes]);
    }
}

/// Encodes an RFB `FramebufferUpdateRequest` (type `3`).
#[must_use]
pub(crate) fn encode_framebuffer_update_request(
    incremental: bool,
    x: u16,
    y: u16,
    width: u16,
    height: u16,
) -> [u8; 10] {
    let mut buf = [0u8; 10];
    buf[0] = 3;
    buf[1] = u8::from(incremental);
    buf[2..4].copy_from_slice(&x.to_be_bytes());
    buf[4..6].copy_from_slice(&y.to_be_bytes());
    buf[6..8].copy_from_slice(&width.to_be_bytes());
    buf[8..10].copy_from_slice(&height.to_be_bytes());
    buf
}

/// Encodes an RFB `PointerEvent` (type `5`).
#[must_use]
pub(crate) fn encode_pointer_event(x: u16, y: u16, button_mask: u8) -> [u8; 6] {
    let mut buf = [0u8; 6];
    buf[0] = 5;
    buf[1] = button_mask;
    buf[2..4].copy_from_slice(&x.to_be_bytes());
    buf[4..6].copy_from_slice(&y.to_be_bytes());
    buf
}

/// Encodes an RFB `KeyEvent` (type `4`).
#[must_use]
pub(crate) fn encode_key_event(down: bool, keysym: u32) -> [u8; 8] {
    let mut buf = [0u8; 8];
    buf[0] = 4;
    buf[1] = u8::from(down);
    buf[4..8].copy_from_slice(&keysym.to_be_bytes());
    buf
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::StreamExt;
    use tokio::net::UnixListener;

    #[test]
    fn raw_blit_and_copy_rect_preserve_opaque_rgba_pixels() {
        let mut fb = vec![0u8; 4 * 4 * 4];
        // 2x2 raw tile at (1, 1): RGB=(10, 20, 30), alpha=0 -> forced to 255
        let src = [
            10, 20, 30, 0, 40, 50, 60, 0, 70, 80, 90, 0, 100, 110, 120, 0,
        ];
        blit_raw_rgba(&mut fb, 4, 4, 1, 1, 2, 2, &src);
        assert_eq!(&fb[(4 + 1) * 4..(4 + 2) * 4], &[10, 20, 30, 255]);
        assert_eq!(&fb[(2 * 4 + 2) * 4..(2 * 4 + 3) * 4], &[100, 110, 120, 255]);

        // Overlapping CopyRect shift (1,1) -> (0,0)
        copy_rect_rgba(&mut fb, 4, 4, 1, 1, 0, 0, 2, 2);
        assert_eq!(&fb[0..4], &[10, 20, 30, 255]);
        assert_eq!(&fb[(4 + 1) * 4..(4 + 2) * 4], &[100, 110, 120, 255]);
    }

    #[test]
    fn encodes_rfb_pointer_and_key_packets() {
        assert_eq!(encode_pointer_event(320, 240, 1), [5, 1, 1, 64, 0, 240]);
        assert_eq!(
            encode_key_event(true, 0xFF0D),
            [4, 1, 0, 0, 0x00, 0x00, 0xFF, 0x0D]
        );
    }

    #[tokio::test]
    async fn rfb_client_completes_handshake_decodes_frame_and_forwards_input() {
        let sock_path =
            std::env::temp_dir().join(format!("cosmodroid-vnc-test-{}.sock", uuid::Uuid::new_v4()));
        let _ = std::fs::remove_file(&sock_path);
        let listener = UnixListener::bind(&sock_path).unwrap();

        let server = tokio::spawn(async move {
            let (mut conn, _) = listener.accept().await.unwrap();
            conn.write_all(RFB_VERSION_3_8).await.unwrap();
            let mut client_ver = [0u8; 12];
            conn.read_exact(&mut client_ver).await.unwrap();
            assert_eq!(&client_ver, RFB_VERSION_3_8);

            // Security: 1 type = None (1)
            conn.write_all(&[1u8, 1u8]).await.unwrap();
            let mut chosen = [0u8; 1];
            conn.read_exact(&mut chosen).await.unwrap();
            assert_eq!(chosen[0], 1);
            conn.write_all(&0u32.to_be_bytes()).await.unwrap();

            // ClientInit
            let mut shared = [0u8; 1];
            conn.read_exact(&mut shared).await.unwrap();
            assert_eq!(shared[0], 1);

            // ServerInit: 2x2 framebuffer
            let mut init = vec![0u8; 24];
            init[0..2].copy_from_slice(&2u16.to_be_bytes());
            init[2..4].copy_from_slice(&2u16.to_be_bytes());
            conn.write_all(&init).await.unwrap();

            // Read SetPixelFormat (20) + SetEncodings (16) + FramebufferUpdateRequest (10)
            let mut setup = [0u8; 46];
            conn.read_exact(&mut setup).await.unwrap();
            assert_eq!(setup[0], 0); // SetPixelFormat
            assert_eq!(setup[20], 2); // SetEncodings
            assert_eq!(setup[36], 3); // FramebufferUpdateRequest

            // Send 1 Raw rectangle covering 2x2 pixels
            let mut update = vec![0u8, 0u8, 0u8, 1u8]; // type 0, pad, 1 rect
            update.extend_from_slice(&0u16.to_be_bytes());
            update.extend_from_slice(&0u16.to_be_bytes());
            update.extend_from_slice(&2u16.to_be_bytes());
            update.extend_from_slice(&2u16.to_be_bytes());
            update.extend_from_slice(&0i32.to_be_bytes()); // Raw
            update.extend_from_slice(&[255, 0, 0, 0, 0, 255, 0, 0, 0, 0, 255, 0, 255, 255, 0, 0]);
            conn.write_all(&update).await.unwrap();

            // Wait for pointer event sent by client (skip any incremental update requests)
            loop {
                let mut t = [0u8; 1];
                conn.read_exact(&mut t).await.unwrap();
                match t[0] {
                    3 => {
                        let mut rest = [0u8; 9];
                        conn.read_exact(&mut rest).await.unwrap();
                    }
                    5 => {
                        let mut rest = [0u8; 5];
                        conn.read_exact(&mut rest).await.unwrap();
                        assert_eq!(rest[0], 1); // left mouse button down
                        assert_eq!(u16::from_be_bytes([rest[1], rest[2]]), 1);
                        assert_eq!(u16::from_be_bytes([rest[3], rest[4]]), 1);
                        break;
                    }
                    other => panic!("unexpected client msg {other}"),
                }
            }
        });

        let mut stream = std::pin::pin!(vnc_display_stream(sock_path.clone()));
        let input_tx = match stream.next().await.unwrap() {
            VncStreamEvent::Connected {
                width,
                height,
                input_tx,
                ..
            } => {
                assert_eq!((width, height), (2, 2));
                input_tx
            }
            other => panic!("expected Connected, got {other:?}"),
        };

        match stream.next().await.unwrap() {
            VncStreamEvent::Frame { width, height, .. } => {
                assert_eq!((width, height), (2, 2));
            }
            other => panic!("expected Frame, got {other:?}"),
        }

        input_tx
            .send(VncInputCommand::Pointer {
                x: 1,
                y: 1,
                button_mask: 1,
            })
            .unwrap();
        server.await.unwrap();
        let _ = std::fs::remove_file(&sock_path);
    }
}
