//! Runtime GPU backend resolution and safe fallback ordering.

use cosmodroid_core::GpuBackend;
use cosmodroid_doctor::HostReport;

/// Resolves an instance's requested [`GpuBackend`] against the detected host capabilities.
///
/// When `requested == GpuBackend::Auto`, uses `report.recommended_gpu_backend`.
/// Explicit user overrides are preserved as-is so power users can test alternate renderers.
pub fn resolve_gpu_backend(requested: GpuBackend, report: &HostReport) -> GpuBackend {
    match requested {
        GpuBackend::Auto => report.recommended_gpu_backend,
        explicit => explicit,
    }
}

/// Ordered fallback sequence tried if a higher-performance GPU backend fails to initialize.
pub fn fallback_chain_for(primary: GpuBackend) -> Vec<GpuBackend> {
    match primary {
        GpuBackend::Venus | GpuBackend::Auto => {
            vec![
                GpuBackend::Venus,
                GpuBackend::Virgl,
                GpuBackend::SwiftShader,
            ]
        }
        GpuBackend::Gfxstream => vec![
            GpuBackend::Gfxstream,
            GpuBackend::Virgl,
            GpuBackend::SwiftShader,
        ],
        GpuBackend::Virgl => vec![GpuBackend::Virgl, GpuBackend::SwiftShader],
        GpuBackend::SwiftShader => vec![GpuBackend::SwiftShader],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fallback_chains_always_end_with_swiftshader() {
        for backend in [
            GpuBackend::Auto,
            GpuBackend::Venus,
            GpuBackend::Gfxstream,
            GpuBackend::Virgl,
            GpuBackend::SwiftShader,
        ] {
            let chain = fallback_chain_for(backend);
            assert_eq!(chain.last(), Some(&GpuBackend::SwiftShader));
        }
    }
}
