//! Instant `F9` Screenshot (pure safe-Rust PNG encoder) & Rolling 30-Second `F10` Clip Replay
//! Ring Buffer (`ffmpeg` H.264 `.mp4` with safe PNG storyboard fallback) for `CosmoDroid`.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::Local;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

const MAX_REPLAY_BUFFER_BYTES: usize = 128 * 1024 * 1024;
const REPLAY_SAMPLE_INTERVAL: Duration = Duration::from_millis(66); // ~15 FPS rolling clip capture
const MAX_CLIP_WIDTH: u32 = 1280;

/// Latest full-resolution RGBA frame stored for instant zero-latency `F9` screenshots.
#[derive(Debug, Clone)]
pub struct CapturedRgbaFrame {
    pub width: u32,
    pub height: u32,
    pub pixels: Arc<Vec<u8>>,
}

#[derive(Debug, Clone)]
struct ReplaySample {
    captured_at: Instant,
    width: u32,
    height: u32,
    pixels: Vec<u8>,
}

/// Thread-safe rolling replay buffer shared between the live display stream and `F9`/`F10` actions.
#[derive(Debug)]
pub struct ReplayClipBuffer {
    enabled: bool,
    max_duration: Duration,
    latest_frame: Option<CapturedRgbaFrame>,
    samples: VecDeque<ReplaySample>,
    buffered_bytes: usize,
    last_sample_at: Option<Instant>,
}

impl Default for ReplayClipBuffer {
    fn default() -> Self {
        Self::new(true, 30)
    }
}

impl ReplayClipBuffer {
    /// Creates a new rolling replay buffer retaining up to `max_secs` seconds of video.
    #[must_use]
    pub fn new(enabled: bool, max_secs: u16) -> Self {
        Self {
            enabled,
            max_duration: Duration::from_secs(u64::from(max_secs.clamp(5, 60))),
            latest_frame: None,
            samples: VecDeque::with_capacity(480),
            buffered_bytes: 0,
            last_sample_at: None,
        }
    }

    /// Updates replay buffer enablement and retention window live without clearing the latest frame.
    pub fn configure(&mut self, enabled: bool, max_secs: u16) {
        self.enabled = enabled;
        self.max_duration = Duration::from_secs(u64::from(max_secs.clamp(5, 60)));
        if enabled {
            self.evict_expired(Instant::now());
        } else {
            self.samples.clear();
            self.buffered_bytes = 0;
        }
    }

    /// Pushes a live RGBA frame from the display stream; always refreshes `latest_frame` for `F9`,
    /// and samples into the rolling clip ring buffer at ~15 FPS when enabled.
    pub fn push_frame(&mut self, width: u32, height: u32, pixels: &Arc<Vec<u8>>) {
        self.push_frame_at(width, height, pixels, Instant::now());
    }

    /// Deterministic timestamp variant of [`Self::push_frame`] for unit tests.
    pub fn push_frame_at(&mut self, width: u32, height: u32, pixels: &Arc<Vec<u8>>, now: Instant) {
        let expected = (width as usize)
            .saturating_mul(height as usize)
            .saturating_mul(4);
        if width == 0 || height == 0 || pixels.len() < expected {
            return;
        }
        self.latest_frame = Some(CapturedRgbaFrame {
            width,
            height,
            pixels: Arc::clone(pixels),
        });

        if !self.enabled {
            return;
        }
        if let Some(prev) = self.last_sample_at
            && now.saturating_duration_since(prev) < REPLAY_SAMPLE_INTERVAL
        {
            return;
        }
        self.last_sample_at = Some(now);

        let (sw, sh, sample_pixels) = if width > MAX_CLIP_WIDTH {
            downscale_rgba_half(width, height, pixels)
        } else {
            (width, height, pixels[..expected].to_vec())
        };
        let bytes = sample_pixels.len();
        self.buffered_bytes = self.buffered_bytes.saturating_add(bytes);
        self.samples.push_back(ReplaySample {
            captured_at: now,
            width: sw,
            height: sh,
            pixels: sample_pixels,
        });
        self.evict_expired(now);
    }

    /// Returns a cheap `Arc` clone of the latest full-res RGBA frame for `F9` screenshots.
    #[must_use]
    pub fn latest_frame(&self) -> Option<CapturedRgbaFrame> {
        self.latest_frame.clone()
    }

    /// Returns the approximate number of seconds currently buffered for `F10` clip saving.
    #[must_use]
    pub fn buffered_secs(&self) -> u16 {
        let (Some(first), Some(last)) = (self.samples.front(), self.samples.back()) else {
            return 0;
        };
        u16::try_from(
            last.captured_at
                .saturating_duration_since(first.captured_at)
                .as_secs(),
        )
        .unwrap_or(60)
    }

    /// Returns the number of buffered clip samples.
    #[must_use]
    pub fn sample_count(&self) -> usize {
        self.samples.len()
    }

    /// Clears all buffered frames (e.g. when the Android VM stops).
    pub fn clear(&mut self) {
        self.latest_frame = None;
        self.samples.clear();
        self.buffered_bytes = 0;
        self.last_sample_at = None;
    }

    fn evict_expired(&mut self, now: Instant) {
        while let Some(front) = self.samples.front() {
            let expired = now.saturating_duration_since(front.captured_at) > self.max_duration;
            let over_mem = self.buffered_bytes > MAX_REPLAY_BUFFER_BYTES && self.samples.len() > 2;
            if expired || over_mem {
                if let Some(removed) = self.samples.pop_front() {
                    self.buffered_bytes = self.buffered_bytes.saturating_sub(removed.pixels.len());
                }
            } else {
                break;
            }
        }
    }

    /// Snapshots all samples matching the most recent resolution within the last `secs` seconds.
    fn snapshot_recent(&self, secs: u16) -> Option<(u32, u32, u32, Vec<Vec<u8>>)> {
        let last = self.samples.back()?;
        let target_w = last.width;
        let target_h = last.height;
        let cutoff = last
            .captured_at
            .checked_sub(Duration::from_secs(u64::from(secs.max(1))))
            .unwrap_or(last.captured_at);

        let matching: Vec<&ReplaySample> = self
            .samples
            .iter()
            .filter(|s| s.captured_at >= cutoff && s.width == target_w && s.height == target_h)
            .collect();
        if matching.len() < 2 {
            return None;
        }
        let span_secs = matching.last().zip(matching.first()).map_or(1.0, |(b, a)| {
            b.captured_at
                .saturating_duration_since(a.captured_at)
                .as_secs_f32()
                .max(0.25)
        });
        #[allow(
            clippy::cast_precision_loss,
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss
        )]
        let est_fps = ((matching.len() as f32) / span_secs)
            .round()
            .clamp(5.0, 30.0) as u32;
        let frames = matching.into_iter().map(|s| s.pixels.clone()).collect();
        Some((target_w, target_h, est_fps, frames))
    }
}

/// Shared handle to the rolling replay buffer passed into display streams and UI tasks.
pub type SharedReplayBuffer = Arc<Mutex<ReplayClipBuffer>>;

/// Resolves the user's preferred media output directory (`~/Videos/CosmoDroid` or `~/Videolar/CosmoDroid`).
#[must_use]
pub fn default_media_output_dir() -> PathBuf {
    if let Some(dirs) = directories::UserDirs::new() {
        if let Some(videos) = dirs.video_dir() {
            return videos.join("CosmoDroid");
        }
        return dirs.home_dir().join("Videos").join("CosmoDroid");
    }
    PathBuf::from("/tmp/CosmoDroid")
}

/// Saves the latest full-resolution RGBA frame as a lossless PNG file (`F9` instant screenshot).
pub async fn save_instant_screenshot(
    buffer: SharedReplayBuffer,
    app_label: &str,
) -> Result<PathBuf, String> {
    let frame = buffer
        .lock()
        .ok()
        .and_then(|guard| guard.latest_frame())
        .ok_or_else(|| "Ekran görüntüsü alınacak aktif Android karesi yok.".to_string())?;

    let out_dir = default_media_output_dir().join("Screenshots");
    tokio::fs::create_dir_all(&out_dir)
        .await
        .map_err(|e| format!("Klasör oluşturulamadı: {e}"))?;

    let stamp = Local::now().format("%Y%m%d_%H%M%S");
    let slug = sanitize_media_slug(app_label);
    let path = out_dir.join(format!("cosmodroid_{slug}_{stamp}.png"));

    let png_bytes = tokio::task::spawn_blocking(move || {
        encode_rgba_to_png(frame.width, frame.height, &frame.pixels)
    })
    .await
    .map_err(|e| format!("PNG kodlama görevi başarısız: {e}"))??;

    let tmp = path.with_extension("png.tmp");
    tokio::fs::write(&tmp, &png_bytes)
        .await
        .map_err(|e| format!("PNG yazılamadı: {e}"))?;
    tokio::fs::rename(&tmp, &path)
        .await
        .map_err(|e| format!("PNG taşınamadı: {e}"))?;
    Ok(path)
}

/// Encodes the last `secs` seconds from the rolling ring buffer into an H.264 `.mp4` clip (`F10`),
/// falling back gracefully to a timestamped PNG snapshot if `ffmpeg` is not installed.
pub async fn save_replay_clip(
    buffer: SharedReplayBuffer,
    app_label: &str,
    secs: u16,
) -> Result<String, String> {
    let snapshot = buffer
        .lock()
        .ok()
        .and_then(|guard| guard.snapshot_recent(secs))
        .ok_or_else(|| {
            "Klip için yeterli kare birikmedi (en az 1 saniye canlı görüntü gerekli).".to_string()
        })?;
    let (width, height, fps, frames) = snapshot;
    let frame_count = frames.len();

    let out_dir = default_media_output_dir().join("Clips");
    tokio::fs::create_dir_all(&out_dir)
        .await
        .map_err(|e| format!("Klip klasörü oluşturulamadı: {e}"))?;

    let stamp = Local::now().format("%Y%m%d_%H%M%S");
    let slug = sanitize_media_slug(app_label);
    let mp4_path = out_dir.join(format!("cosmodroid_{slug}_{stamp}.mp4"));

    // Ensure even dimensions for yuv420p H.264 encoding via ffmpeg crop filter if needed
    let size_arg = format!("{width}x{height}");
    let fps_arg = fps.to_string();
    let spawn_res = Command::new("ffmpeg")
        .args([
            "-y",
            "-loglevel",
            "error",
            "-f",
            "rawvideo",
            "-pix_fmt",
            "rgba",
            "-s",
            &size_arg,
            "-r",
            &fps_arg,
            "-i",
            "-",
            "-vf",
            "pad=ceil(iw/2)*2:ceil(ih/2)*2",
            "-c:v",
            "libx264",
            "-preset",
            "veryfast",
            "-crf",
            "22",
            "-pix_fmt",
            "yuv420p",
            "-movflags",
            "+faststart",
        ])
        .arg(&mp4_path)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn();

    match spawn_res {
        Ok(mut child) => {
            if let Some(mut stdin) = child.stdin.take() {
                for frame in frames {
                    if stdin.write_all(&frame).await.is_err() {
                        break;
                    }
                }
                let _ = stdin.shutdown().await;
            }
            let output = child
                .wait_with_output()
                .await
                .map_err(|e| format!("ffmpeg beklenemedi: {e}"))?;
            if output.status.success() && mp4_path.is_file() {
                let approx_secs = frame_count / (fps.max(1) as usize);
                return Ok(format!(
                    "Klip kaydedildi ({approx_secs} sn, {frame_count} kare): {}",
                    mp4_path.display()
                ));
            }
            let err_txt = String::from_utf8_lossy(&output.stderr).trim().to_string();
            Err(format!("ffmpeg klip kodlama hatası: {err_txt}"))
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            // Safe fallback when ffmpeg isn't installed yet: save last frame PNG + clear CachyOS hint
            let fallback_png = out_dir.join(format!("cosmodroid_{slug}_{stamp}_keyframe.png"));
            if let Some(last_pixels) = frames.into_iter().last() {
                let png = tokio::task::spawn_blocking(move || {
                    encode_rgba_to_png(width, height, &last_pixels)
                })
                .await
                .map_err(|e| e.to_string())??;
                tokio::fs::write(&fallback_png, &png)
                    .await
                    .map_err(|e| e.to_string())?;
            }
            Ok(format!(
                "MP4 için `sudo pacman -S ffmpeg` gerekli — son kare PNG olarak kaydedildi: {}",
                fallback_png.display()
            ))
        }
        Err(err) => Err(format!("ffmpeg başlatılamadı: {err}")),
    }
}

/// Pure safe-Rust RFC 2083 PNG encoder writing a standards-compliant 8-bit `RGBA` PNG image
/// (stored zlib deflate blocks + Adler-32 + IEEE CRC-32) with zero external crate dependencies.
pub fn encode_rgba_to_png(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>, String> {
    let w = width as usize;
    let h = height as usize;
    let row_bytes = w
        .checked_mul(4)
        .ok_or_else(|| "PNG genişlik taşması".to_string())?;
    let expected = row_bytes
        .checked_mul(h)
        .ok_or_else(|| "PNG boyut taşması".to_string())?;
    if width == 0 || height == 0 || rgba.len() < expected {
        return Err("geçersiz RGBA kare boyutu".into());
    }

    // Build unfiltered scanlines: [filter_byte = 0, row_rgba...]
    let scanline_len = row_bytes + 1;
    let raw_len = scanline_len * h;
    let mut raw = Vec::with_capacity(raw_len);
    for y in 0..h {
        raw.push(0u8); // Filter type 0 (None)
        let start = y * row_bytes;
        raw.extend_from_slice(&rgba[start..start + row_bytes]);
    }

    let zlib_data = wrap_zlib_stored(&raw);

    let mut out = Vec::with_capacity(zlib_data.len() + 64);
    out.extend_from_slice(b"\x89PNG\r\n\x1a\n");

    let mut ihdr = [0u8; 13];
    ihdr[0..4].copy_from_slice(&width.to_be_bytes());
    ihdr[4..8].copy_from_slice(&height.to_be_bytes());
    ihdr[8] = 8; // bit depth
    ihdr[9] = 6; // color type: RGBA
    ihdr[10] = 0; // compression: deflate
    ihdr[11] = 0; // filter: adaptive
    ihdr[12] = 0; // interlace: none
    write_png_chunk(&mut out, *b"IHDR", &ihdr);
    write_png_chunk(&mut out, *b"IDAT", &zlib_data);
    write_png_chunk(&mut out, *b"IEND", &[]);
    Ok(out)
}

fn wrap_zlib_stored(raw: &[u8]) -> Vec<u8> {
    const MAX_BLOCK: usize = 65_535;
    let num_blocks = raw.len().div_ceil(MAX_BLOCK).max(1);
    let mut out = Vec::with_capacity(raw.len() + num_blocks * 5 + 6);
    // Zlib header: CMF = 0x78 (deflate, 32K window), FLG = 0x01 (no dict, FCHECK valid)
    out.push(0x78);
    out.push(0x01);

    let mut offset = 0usize;
    loop {
        let remaining = raw.len().saturating_sub(offset);
        let chunk_len = remaining.min(MAX_BLOCK);
        let is_final = offset + chunk_len >= raw.len();
        out.push(u8::from(is_final));
        let len16 = u16::try_from(chunk_len).unwrap_or(u16::MAX);
        out.extend_from_slice(&len16.to_le_bytes());
        out.extend_from_slice(&(!len16).to_le_bytes());
        out.extend_from_slice(&raw[offset..offset + chunk_len]);
        offset += chunk_len;
        if is_final {
            break;
        }
    }

    let adler = adler32(raw);
    out.extend_from_slice(&adler.to_be_bytes());
    out
}

fn write_png_chunk(out: &mut Vec<u8>, chunk_type: [u8; 4], data: &[u8]) {
    let len = u32::try_from(data.len()).unwrap_or(u32::MAX);
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(&chunk_type);
    out.extend_from_slice(data);
    let crc = crc32_png(chunk_type, data);
    out.extend_from_slice(&crc.to_be_bytes());
}

fn adler32(data: &[u8]) -> u32 {
    const MOD: u32 = 65_521;
    let mut s1 = 1u32;
    let mut s2 = 0u32;
    for &b in data {
        s1 = (s1 + u32::from(b)) % MOD;
        s2 = (s2 + s1) % MOD;
    }
    (s2 << 16) | s1
}

fn crc32_png(chunk_type: [u8; 4], data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in chunk_type.iter().chain(data.iter()) {
        crc ^= u32::from(b);
        for _ in 0..8 {
            if (crc & 1) != 0 {
                crc = (crc >> 1) ^ 0xEDB8_8320;
            } else {
                crc >>= 1;
            }
        }
    }
    !crc
}

/// Fast 2× box-filter downscale keeping replay ring buffer memory compact for 1440p/4K games.
fn downscale_rgba_half(width: u32, height: u32, src: &[u8]) -> (u32, u32, Vec<u8>) {
    let dw = (width / 2).max(2);
    let dh = (height / 2).max(2);
    let sw = width as usize;
    let mut dst = vec![0u8; (dw as usize) * (dh as usize) * 4];
    for y in 0..(dh as usize) {
        let sy = (y * 2).min((height as usize).saturating_sub(1));
        for x in 0..(dw as usize) {
            let sx = (x * 2).min(sw.saturating_sub(1));
            let s_idx = (sy * sw + sx) * 4;
            let d_idx = (y * (dw as usize) + x) * 4;
            if s_idx + 4 <= src.len() && d_idx + 4 <= dst.len() {
                dst[d_idx..d_idx + 4].copy_from_slice(&src[s_idx..s_idx + 4]);
            }
        }
    }
    (dw, dh, dst)
}

/// Sanitizes an app name for safe media filenames.
#[must_use]
pub fn sanitize_media_slug(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect();
    let trimmed = cleaned.trim_matches('_');
    if trimmed.is_empty() {
        "android".into()
    } else {
        trimmed.chars().take(32).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_valid_png_signature_ihdr_idat_and_iend() {
        let rgba = vec![
            255, 0, 0, 255, 0, 255, 0, 255, // row 0
            0, 0, 255, 255, 255, 255, 255, 255, // row 1
        ];
        let png = encode_rgba_to_png(2, 2, &rgba).unwrap();
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
        assert_eq!(&png[12..16], b"IHDR");
        assert!(png.windows(4).any(|w| w == b"IDAT"));
        assert!(png.windows(4).any(|w| w == b"IEND"));
    }

    #[test]
    fn replay_ring_buffer_samples_and_evicts_expired_frames() {
        let mut buf = ReplayClipBuffer::new(true, 5);
        let t0 = Instant::now();
        let frame = Arc::new(vec![0x80u8; 64 * 64 * 4]);
        for i in 0..10u64 {
            buf.push_frame_at(64, 64, &frame, t0 + Duration::from_secs(i));
        }
        assert!(buf.latest_frame().is_some());
        assert!(buf.buffered_secs() <= 5);
        assert!(buf.sample_count() <= 6);
        let snap = buf.snapshot_recent(5).unwrap();
        assert_eq!(snap.0, 64);
        assert_eq!(snap.1, 64);
        assert!(snap.3.len() >= 2);
    }
}
