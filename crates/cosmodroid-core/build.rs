//! Resolves the effective `CosmoDroid` build version so CI auto-releases can stamp
//! the exact published `SemVer` tag (`COSMODROID_BUILD_VERSION`) without mutating
//! `Cargo.toml` or breaking `--locked` builds.

fn main() {
    println!("cargo:rerun-if-env-changed=COSMODROID_BUILD_VERSION");
    let pkg_version = env!("CARGO_PKG_VERSION");
    let effective = std::env::var("COSMODROID_BUILD_VERSION")
        .ok()
        .map(|raw| raw.trim().trim_start_matches(['v', 'V']).to_string())
        .filter(|val| !val.is_empty())
        .unwrap_or_else(|| pkg_version.to_string());
    println!("cargo:rustc-env=COSMODROID_EFFECTIVE_VERSION={effective}");
}
