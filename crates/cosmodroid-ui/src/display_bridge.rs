//! QEMU `org.qemu.Display1` (`D-Bus GL` / `DMA-BUF`) viewport bridge & frame telemetry.
//!
//! Connects to the private peer D-Bus socket exposed by QEMU (`-display dbus,addr=...,gl=on`),
//! parses `DMA-BUF` scanout descriptors for zero-copy `wgpu`/Wayland presentation, provides a
//! safe `BGRA`/`BGRX` -> `RGBA` software fallback for `SwiftShader`/headless sessions, and
//! tracks real-time FPS & frame-time pacing for the viewport HUD.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use thiserror::Error;
use tracing::info;
use zbus::connection::Builder as ConnectionBuilder;

/// Standard QEMU D-Bus display object path for the primary graphics head.
pub const QEMU_CONSOLE_PATH: &str = "/org/qemu/Display1/Console_0";

/// Standard QEMU D-Bus console interface name.
pub const QEMU_CONSOLE_IFACE: &str = "org.qemu.Display1.Console";

/// Standard DRM `FourCC` code for `XRGB8888` (`'X' 'R' '2' '4'`, little-endian).
pub const DRM_FORMAT_XRGB8888: u32 = u32::from_le_bytes(*b"XR24");

/// Standard DRM `FourCC` code for `ARGB8888` (`'A' 'R' '2' '4'`, little-endian).
pub const DRM_FORMAT_ARGB8888: u32 = u32::from_le_bytes(*b"AR24");

/// Standard DRM `FourCC` code for `XBGR8888` (`'X' 'B' '2' '4'`, little-endian).
pub const DRM_FORMAT_XBGR8888: u32 = u32::from_le_bytes(*b"XB24");

/// Standard DRM `FourCC` code for `ABGR8888` (`'A' 'B' '2' '4'`, little-endian).
pub const DRM_FORMAT_ABGR8888: u32 = u32::from_le_bytes(*b"AB24");

/// Errors produced by the QEMU D-Bus display bridge.
#[derive(Debug, Error)]
pub enum DisplayBridgeError {
    #[error("invalid D-Bus display address '{addr}': {reason}")]
    InvalidAddress { addr: String, reason: String },

    #[error("D-Bus connection error: {0}")]
    Dbus(#[from] zbus::Error),

    #[error("unsupported framebuffer pixel stride/size: {0}")]
    InvalidBuffer(String),
}

/// Active transport mode delivering Android frames into the `libcosmic` viewport.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransportMode {
    /// Embedded RFB 3.8 framebuffer stream over local Unix socket (`egl-headless` / software).
    EmbeddedVnc,
    /// Zero-copy GPU texture sharing via Linux `DMA-BUF` file descriptors.
    DmaBufZeroCopy,
    /// Shared-memory / D-Bus pixel copy fallback (`SwiftShader` or non-DMA-BUF hosts).
    RgbaFallback,
    /// Waiting for QEMU display socket to publish its first scanout.
    Disconnected,
}

impl TransportMode {
    pub const fn label(self) -> &'static str {
        match self {
            Self::EmbeddedVnc => "Gömülü Ekran (GL/RFB)",
            Self::DmaBufZeroCopy => "DMA-BUF (Zero-Copy GPU)",
            Self::RgbaFallback => "SHM RGBA Fallback",
            Self::Disconnected => "Bağlı Değil",
        }
    }
}

/// Metadata describing a `DMA-BUF` scanout exported by QEMU `virtio-gpu` (`ScanoutDMABUF2`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DmaBufDescriptor {
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub fourcc: u32,
    pub modifier: u64,
    pub y0_top: bool,
}

impl DmaBufDescriptor {
    /// Converts the 32-bit DRM `FourCC` integer into its 4-character ASCII code (e.g. `"XR24"`).
    pub fn fourcc_str(&self) -> String {
        let bytes = self.fourcc.to_le_bytes();
        bytes
            .iter()
            .map(|&b| if b.is_ascii_graphic() { b as char } else { '?' })
            .collect()
    }

    /// Returns whether this `FourCC` format is directly importable as an 8-bit sRGB GPU texture.
    pub const fn is_supported_srgb_format(&self) -> bool {
        matches!(
            self.fourcc,
            DRM_FORMAT_XRGB8888 | DRM_FORMAT_ARGB8888 | DRM_FORMAT_XBGR8888 | DRM_FORMAT_ABGR8888
        )
    }
}

/// Decoded RGBA8888 frame ready to be uploaded to `iced::widget::image::Handle::from_rgba`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RgbaFrame {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

/// Connected peer handle to QEMU's private `org.qemu.Display1` D-Bus server.
pub struct QemuDisplaySession {
    address: String,
    connection: zbus::Connection,
}

impl QemuDisplaySession {
    /// Connects to a QEMU `-display dbus,addr=<addr>,gl=on` peer socket.
    pub async fn connect(address: &str) -> Result<Self, DisplayBridgeError> {
        let connection = ConnectionBuilder::address(address)
            .map_err(|e| DisplayBridgeError::InvalidAddress {
                addr: address.to_string(),
                reason: e.to_string(),
            })?
            .p2p()
            .build()
            .await?;

        info!(address, "connected to QEMU org.qemu.Display1 peer socket");
        Ok(Self {
            address: address.to_string(),
            connection,
        })
    }

    /// Returns the socket address this session is connected to.
    pub fn address(&self) -> &str {
        &self.address
    }

    /// Requests a guest display resize via `org.qemu.Display1.Console.SetUIInfo`.
    pub async fn set_ui_info(&self, width: u32, height: u32) -> Result<(), DisplayBridgeError> {
        let proxy = zbus::Proxy::new(
            &self.connection,
            "org.qemu",
            QEMU_CONSOLE_PATH,
            QEMU_CONSOLE_IFACE,
        )
        .await?;

        let width_mm = u16::try_from((width / 4).clamp(1, u32::from(u16::MAX))).unwrap_or(320);
        let height_mm = u16::try_from((height / 4).clamp(1, u32::from(u16::MAX))).unwrap_or(180);

        let _: () = proxy
            .call(
                "SetUIInfo",
                &(width_mm, height_mm, 0i32, 0i32, width, height),
            )
            .await?;
        Ok(())
    }
}

/// Converts a raw QEMU `PIXMAN_x8r8g8b8` / `BGRA` scanout buffer (with arbitrary row stride)
/// into tightly packed `RGBA8888` pixels suitable for `iced`/`wgpu` upload.
pub fn convert_bgrx_to_rgba(
    src: &[u8],
    width: u32,
    height: u32,
    stride: u32,
    opaque_alpha: bool,
) -> Result<RgbaFrame, DisplayBridgeError> {
    let w = width as usize;
    let h = height as usize;
    let row_stride = stride as usize;
    let min_row_bytes = w
        .checked_mul(4)
        .ok_or_else(|| DisplayBridgeError::InvalidBuffer("width overflow".into()))?;

    if row_stride < min_row_bytes {
        return Err(DisplayBridgeError::InvalidBuffer(format!(
            "stride {row_stride} is smaller than width*4 ({min_row_bytes})"
        )));
    }

    let required_src = row_stride
        .checked_mul(h)
        .ok_or_else(|| DisplayBridgeError::InvalidBuffer("buffer size overflow".into()))?;
    if src.len() < required_src {
        return Err(DisplayBridgeError::InvalidBuffer(format!(
            "source slice has {} bytes, need at least {required_src}",
            src.len()
        )));
    }

    let mut out = vec![0u8; min_row_bytes * h];
    for y in 0..h {
        let src_row = &src[y * row_stride..y * row_stride + min_row_bytes];
        let dst_row = &mut out[y * min_row_bytes..(y + 1) * min_row_bytes];

        let (src_pixels, _) = src_row.as_chunks::<4>();
        let (dst_pixels, _) = dst_row.as_chunks_mut::<4>();
        for (src_px, dst_px) in src_pixels.iter().zip(dst_pixels.iter_mut()) {
            dst_px[0] = src_px[2]; // R
            dst_px[1] = src_px[1]; // G
            dst_px[2] = src_px[0]; // B
            dst_px[3] = if opaque_alpha { 0xFF } else { src_px[3] }; // A
        }
    }

    Ok(RgbaFrame {
        width,
        height,
        pixels: out,
    })
}

/// Computes an aspect-ratio-preserving `(fit_width, fit_height)` rectangle inside a container.
pub fn fit_aspect_ratio(
    guest_w: u32,
    guest_h: u32,
    viewport_w: f32,
    viewport_h: f32,
) -> (f32, f32) {
    if guest_w == 0 || guest_h == 0 || viewport_w <= 0.0 || viewport_h <= 0.0 {
        return (0.0, 0.0);
    }

    #[allow(clippy::cast_precision_loss)]
    let guest_aspect = guest_w as f32 / guest_h as f32;
    let view_aspect = viewport_w / viewport_h;

    if guest_aspect > view_aspect {
        (viewport_w, viewport_w / guest_aspect)
    } else {
        (viewport_h * guest_aspect, viewport_h)
    }
}

/// Sliding-window frame pacing & FPS estimator for the viewport HUD.
#[derive(Debug, Clone)]
pub struct FrameStatsTracker {
    window: VecDeque<Instant>,
    max_window: Duration,
}

impl Default for FrameStatsTracker {
    fn default() -> Self {
        Self::new(Duration::from_secs(1))
    }
}

impl FrameStatsTracker {
    pub fn new(max_window: Duration) -> Self {
        Self {
            window: VecDeque::with_capacity(240),
            max_window,
        }
    }

    /// Records a presented frame timestamp and evicts samples outside the window.
    pub fn record_frame_at(&mut self, now: Instant) {
        self.window.push_back(now);
        while let Some(&front) = self.window.front() {
            if now.saturating_duration_since(front) > self.max_window {
                self.window.pop_front();
            } else {
                break;
            }
        }
    }

    /// Current rolling FPS estimate.
    pub fn fps(&self) -> f32 {
        if self.window.len() < 2 {
            return 0.0;
        }
        let span = self
            .window
            .back()
            .zip(self.window.front())
            .map_or(Duration::ZERO, |(b, f)| b.saturating_duration_since(*f));
        let secs = span.as_secs_f32();
        if secs <= f32::EPSILON {
            return 0.0;
        }
        #[allow(clippy::cast_precision_loss)]
        let frames = (self.window.len() - 1) as f32;
        frames / secs
    }

    /// Average frame time in milliseconds.
    pub fn avg_frame_time_ms(&self) -> f32 {
        let fps = self.fps();
        if fps <= f32::EPSILON {
            0.0
        } else {
            1000.0 / fps
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dmabuf_descriptor_decodes_drm_fourcc() {
        let desc = DmaBufDescriptor {
            width: 1920,
            height: 1080,
            stride: 7680,
            fourcc: DRM_FORMAT_XRGB8888,
            modifier: 0,
            y0_top: true,
        };
        assert_eq!(desc.fourcc_str(), "XR24");
        assert!(desc.is_supported_srgb_format());
    }

    #[test]
    fn converts_padded_bgrx_stride_into_tight_rgba() {
        // 2x1 pixels with 12-byte stride (4 bytes padding at end of row)
        // Pixel 0: B=10, G=20, R=30, X=0 -> RGBA(30, 20, 10, 255)
        // Pixel 1: B=40, G=50, R=60, X=0 -> RGBA(60, 50, 40, 255)
        let src = [10, 20, 30, 0, 40, 50, 60, 0, 99, 99, 99, 99];
        let frame = convert_bgrx_to_rgba(&src, 2, 1, 12, true).unwrap();
        assert_eq!(frame.pixels, vec![30, 20, 10, 255, 60, 50, 40, 255]);
    }

    #[test]
    fn computes_aspect_fit_and_rolling_fps() {
        let (w, h) = fit_aspect_ratio(1920, 1080, 1000.0, 1000.0);
        assert!((w - 1000.0).abs() < 0.01);
        assert!((h - 562.5).abs() < 0.01);

        let mut tracker = FrameStatsTracker::default();
        let t0 = Instant::now();
        for i in 0..=60u64 {
            tracker.record_frame_at(t0 + Duration::from_millis(i * 16));
        }
        assert!(tracker.fps() > 60.0 && tracker.fps() < 65.0);
        assert!(tracker.avg_frame_time_ms() > 15.0 && tracker.avg_frame_time_ms() < 17.0);
    }
}
