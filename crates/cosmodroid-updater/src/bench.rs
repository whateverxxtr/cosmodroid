//! Built-in host performance benchmark & GPU compatibility matrix reporter (`cosmodroid bench`).

use std::fmt::Write as _;
use std::fs;
use std::time::Instant;

use cosmodroid_core::GpuBackend;
use cosmodroid_doctor::{GpuVendor, HostReport};
use cosmodroid_input::{KeymapProfile, KeymapperEngine};
use serde::{Deserialize, Serialize};

/// Structured benchmark results suitable for JSON export or pasting into GitHub Issues.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BenchmarkReport {
    pub cosmodroid_version: String,
    pub arch: String,
    pub recommended_hypervisor: String,
    pub recommended_gpu: String,
    pub gpu_matrix_grade: String,
    pub input_p99_micros: u64,
    pub input_mean_micros: u64,
    pub frame_1080p_convert_ms: f64,
    pub frame_throughput_fps_ceiling: u32,
    pub temp_disk_read_mib_per_sec: u64,
}

/// Runs deterministic micro-benchmarks exercising `CosmoDroid`'s hot paths (10-slot Multi-Touch
/// `KeymapperEngine`, 1080p `BGRX -> RGBA` viewport conversion, and sequential storage reads).
#[allow(clippy::cast_precision_loss)]
pub fn run_host_benchmark(report: &HostReport) -> BenchmarkReport {
    let (input_mean_micros, input_p99_micros) = bench_keymapper_latency();
    let (frame_1080p_convert_ms, frame_throughput_fps_ceiling) = bench_1080p_bgrx_conversion();
    let temp_disk_read_mib_per_sec = bench_sequential_read_mib_per_sec();
    let gpu_matrix_grade = classify_gpu_matrix_grade(report).to_string();

    BenchmarkReport {
        cosmodroid_version: cosmodroid_core::APP_VERSION.into(),
        arch: report.arch.clone(),
        recommended_hypervisor: report.recommended_hypervisor.as_str().into(),
        recommended_gpu: report.recommended_gpu_backend.label().into(),
        gpu_matrix_grade,
        input_p99_micros,
        input_mean_micros,
        frame_1080p_convert_ms,
        frame_throughput_fps_ceiling,
        temp_disk_read_mib_per_sec,
    }
}

/// Formats a [`BenchmarkReport`] as a GitHub-flavored Markdown table.
pub fn format_benchmark_markdown(b: &BenchmarkReport) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "### CosmoDroid v{} Benchmark Report",
        b.cosmodroid_version
    );
    let _ = writeln!(out, "| Metric | Value |");
    let _ = writeln!(out, "| :--- | :--- |");
    let _ = writeln!(out, "| Architecture | `{}` |", b.arch);
    let _ = writeln!(
        out,
        "| Recommended Engine | `{}` |",
        b.recommended_hypervisor
    );
    let _ = writeln!(out, "| Recommended GPU | {} |", b.recommended_gpu);
    let _ = writeln!(out, "| GPU Matrix Tier | {} |", b.gpu_matrix_grade);
    let _ = writeln!(
        out,
        "| Keymapper 10-slot Multi-Touch Latency | mean `{} us` / p99 `{} us` |",
        b.input_mean_micros, b.input_p99_micros
    );
    let _ = writeln!(
        out,
        "| 1080p BGRX→RGBA Fallback Frame Copy | `{:.2} ms` (~{} FPS ceiling) |",
        b.frame_1080p_convert_ms, b.frame_throughput_fps_ceiling
    );
    let _ = writeln!(
        out,
        "| Sequential Storage Read (EROFS path) | `{} MiB/s` |",
        b.temp_disk_read_mib_per_sec
    );
    out
}

fn classify_gpu_matrix_grade(report: &HostReport) -> &'static str {
    let has_amd_intel = report
        .gpus
        .iter()
        .any(|g| matches!(g.vendor, GpuVendor::Amd | GpuVendor::Intel));
    let has_nvidia = report.gpus.iter().any(|g| g.vendor == GpuVendor::Nvidia);

    match report.recommended_gpu_backend {
        GpuBackend::Venus if has_amd_intel => {
            "Tier A — AMD/Intel Mesa VirtIO-GPU Venus (Zero-Copy DMA-BUF)"
        }
        GpuBackend::Gfxstream if has_nvidia => "Tier A — NVIDIA Vulkan WSI via crosvm + gfxstream",
        GpuBackend::Venus | GpuBackend::Gfxstream => "Tier A — Hardware Vulkan VirtIO-GPU",
        GpuBackend::Virgl => "Tier B — OpenGL ES VirGL Acceleration",
        GpuBackend::SwiftShader | GpuBackend::Auto => {
            "Tier C — CPU SwiftShader / Lavapipe Fallback"
        }
    }
}

fn bench_keymapper_latency() -> (u64, u64) {
    let mut engine = KeymapperEngine::new(1920, 1080);
    engine.load_profile(KeymapProfile::fps_template("com.bench.fps"));
    let mut samples = Vec::with_capacity(500);
    for idx in 0..500u32 {
        let t0 = Instant::now();
        let pressed = idx.is_multiple_of(2);
        let _ = engine.on_key_event("KeyW", pressed);
        let _ = engine.on_mouse_delta(12.0, -4.0);
        let us = u64::try_from(t0.elapsed().as_micros()).unwrap_or(0);
        samples.push(us);
    }
    samples.sort_unstable();
    let sum: u64 = samples.iter().sum();
    let mean = sum / (samples.len() as u64).max(1);
    let p99_idx = (samples.len() * 99) / 100;
    let p99 = samples[p99_idx.min(samples.len().saturating_sub(1))];
    (mean, p99)
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn bench_1080p_bgrx_conversion() -> (f64, u32) {
    // 1920 * 1080 * 4 bytes = 8,294,400 bytes per frame
    let pixels = 1920usize * 1080usize;
    let src = vec![0x7Fu8; pixels * 4];
    let mut dst = vec![0u8; pixels * 4];
    let iterations = 4u32;

    let t0 = Instant::now();
    for _ in 0..iterations {
        let (src_px, _) = src.as_chunks::<4>();
        let (dst_px, _) = dst.as_chunks_mut::<4>();
        for (s, d) in src_px.iter().zip(dst_px.iter_mut()) {
            d[0] = s[2];
            d[1] = s[1];
            d[2] = s[0];
            d[3] = 0xFF;
        }
        std::hint::black_box(&dst);
    }
    let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
    let per_frame_ms = (elapsed_ms / f64::from(iterations)).max(0.01);
    let fps_ceiling = ((1000.0 / per_frame_ms).round() as u32).clamp(1, 9999);
    (per_frame_ms, fps_ceiling)
}

fn bench_sequential_read_mib_per_sec() -> u64 {
    let probe = std::env::temp_dir().join(format!("cosmodroid-bench-{}.bin", std::process::id()));
    let size_mib = 16usize;
    let buf = vec![0x5Au8; size_mib * 1024 * 1024];
    if fs::write(&probe, &buf).is_err() {
        return 0;
    }
    let t0 = Instant::now();
    let data = fs::read(&probe).unwrap_or_default();
    std::hint::black_box(&data);
    let elapsed_us = u64::try_from(t0.elapsed().as_micros()).unwrap_or(1).max(1);
    let _ = fs::remove_file(&probe);
    // (size_mib * 1_000_000) / elapsed_us == MiB/s
    ((size_mib as u64).saturating_mul(1_000_000)) / elapsed_us
}

#[cfg(test)]
mod tests {
    use super::*;
    use cosmodroid_core::HypervisorKind;
    use cosmodroid_doctor::{DetectedGpu, ReadinessLevel};

    #[test]
    fn runs_host_benchmark_and_formats_markdown() {
        let report = HostReport {
            arch: "x86_64".into(),
            readiness: ReadinessLevel::Ready,
            recommended_hypervisor: HypervisorKind::Qemu,
            recommended_gpu_backend: GpuBackend::Venus,
            recommended_vcpus: 4,
            recommended_memory_mib: 4096,
            cosmic_detected: true,
            crosvm_available: false,
            crosvm_supports_gfxstream: false,
            total_host_ram_mib: 16_384,
            gpus: vec![DetectedGpu {
                card_name: "card0".into(),
                vendor: GpuVendor::Amd,
                driver: Some("amdgpu".into()),
            }],
            checks: Vec::new(),
        };
        let bench = run_host_benchmark(&report);
        assert!(bench.frame_throughput_fps_ceiling >= 1);
        assert!(bench.gpu_matrix_grade.contains("Tier A"));
        let md = format_benchmark_markdown(&bench);
        assert!(md.contains("Keymapper 10-slot Multi-Touch Latency"));
        assert!(md.contains("1080p BGRX"));
    }
}
