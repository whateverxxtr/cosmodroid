//! Resolves the effective `CosmoDroid` guest-agent build version from `COSMODROID_BUILD_VERSION`.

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
