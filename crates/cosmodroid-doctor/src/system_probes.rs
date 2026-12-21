//! Additional Linux host probes for free storage capacity, user group membership
//! (`kvm`, `render`, `video`), and helper virtualization tools (`virtiofsd`, `pasta`/`passt`).

use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use cosmodroid_core::CosmoDroidPaths;

use crate::{CheckStatus, DiagnosticCheck};

/// Checks available disk space on the filesystem backing `CosmoDroidPaths::data_dir`.
pub fn probe_disk_space() -> DiagnosticCheck {
    let target = CosmoDroidPaths::resolve()
        .map_or_else(|_| PathBuf::from("/"), |p| existing_ancestor(&p.data_dir));

    let output = Command::new("df")
        .args(["-Pk"])
        .arg(&target)
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned());

    let Some(avail_mib) = output.as_deref().and_then(parse_df_avail_mib) else {
        return DiagnosticCheck {
            id: "disk_space".into(),
            category: "Storage".into(),
            title: "Free Disk Space".into(),
            status: CheckStatus::Warn,
            summary: format!(
                "Could not determine available disk space at {}",
                target.display()
            ),
            remediation: Some(
                "Ensure at least 10 GiB of free space is available under ~/.local/share/cosmodroid."
                    .into(),
            ),
        };
    };

    let free_gib = avail_mib / 1024;
    let (status, remediation) = if avail_mib < 4096 {
        (
            CheckStatus::Fail,
            Some(
                "Free at least 4 GiB (10 GiB+ recommended) for the first-launch Android EROFS image and userdata disk."
                    .into(),
            ),
        )
    } else if avail_mib < 10_240 {
        (
            CheckStatus::Warn,
            Some(
                "10 GiB+ free disk space is recommended for Android system images and multiple games."
                    .into(),
            ),
        )
    } else {
        (CheckStatus::Pass, None)
    };

    DiagnosticCheck {
        id: "disk_space".into(),
        category: "Storage".into(),
        title: "Free Disk Space".into(),
        status,
        summary: format!(
            "{free_gib} GiB ({avail_mib} MiB) available at {}",
            target.display()
        ),
        remediation,
    }
}

/// Checks whether the current user belongs to `kvm`, `render`, and `video` Linux groups.
pub fn probe_user_groups() -> DiagnosticCheck {
    let status_text = fs::read_to_string("/proc/self/status").unwrap_or_default();
    let etc_group = fs::read_to_string("/etc/group").unwrap_or_default();

    let gids = parse_proc_status_gids(&status_text);
    let gid_map = parse_etc_group_names(&etc_group);

    let member_names: BTreeSet<String> = gids
        .into_iter()
        .filter_map(|gid| gid_map.get(&gid).cloned())
        .collect();

    let relevant = ["kvm", "render", "video"];
    let mut present = Vec::new();
    let mut missing = Vec::new();

    for group in relevant {
        if member_names.contains(group) {
            present.push(group);
        } else {
            missing.push(group);
        }
    }

    if missing.is_empty() {
        DiagnosticCheck {
            id: "user_groups".into(),
            category: "Permissions".into(),
            title: "Hardware Access Groups".into(),
            status: CheckStatus::Pass,
            summary: format!("Current user belongs to: {}", present.join(", ")),
            remediation: None,
        }
    } else {
        let joined_missing = missing.join(",");
        let summary = if present.is_empty() {
            format!("Not in hardware access groups ({})", missing.join(", "))
        } else {
            format!(
                "Member of [{}]; missing [{}]",
                present.join(", "),
                missing.join(", ")
            )
        };
        DiagnosticCheck {
            id: "user_groups".into(),
            category: "Permissions".into(),
            title: "Hardware Access Groups".into(),
            status: CheckStatus::Warn,
            summary,
            remediation: Some(format!(
                "Run `sudo usermod -aG {joined_missing} $USER` (then log out/in) or install `packaging/udev/70-cosmodroid.rules`."
            )),
        }
    }
}

/// Checks for `virtiofsd` (host <-> Android shared folders) in `PATH` and standard libexec paths.
pub fn probe_virtiofsd() -> DiagnosticCheck {
    let fixed_candidates = [
        "/usr/libexec/virtiofsd",
        "/usr/lib/qemu/virtiofsd",
        "/usr/lib/virtiofsd",
    ];

    let found = find_on_path("virtiofsd").or_else(|| {
        fixed_candidates
            .iter()
            .map(PathBuf::from)
            .find(|p| p.is_file())
    });

    match found {
        Some(path) => DiagnosticCheck {
            id: "virtiofsd_bin".into(),
            category: "Helpers".into(),
            title: "Shared Folders (virtiofsd)".into(),
            status: CheckStatus::Pass,
            summary: format!("Found at {}", path.display()),
            remediation: None,
        },
        None => DiagnosticCheck {
            id: "virtiofsd_bin".into(),
            category: "Helpers".into(),
            title: "Shared Folders (virtiofsd)".into(),
            status: CheckStatus::Info,
            summary: "virtiofsd not found (optional; enables fast host ~/Downloads folder sharing)"
                .into(),
            remediation: Some("Install `virtiofsd` for native host-guest folder sharing.".into()),
        },
    }
}

/// Checks for `pasta` / `passt` (fast rootless user-mode networking for VMs).
pub fn probe_passt_network() -> DiagnosticCheck {
    let found = find_on_path("pasta").or_else(|| find_on_path("passt"));
    match found {
        Some(path) => DiagnosticCheck {
            id: "passt_bin".into(),
            category: "Helpers".into(),
            title: "Rootless Networking (passt/pasta)".into(),
            status: CheckStatus::Pass,
            summary: format!("Found at {}", path.display()),
            remediation: None,
        },
        None => DiagnosticCheck {
            id: "passt_bin".into(),
            category: "Helpers".into(),
            title: "Rootless Networking (passt/pasta)".into(),
            status: CheckStatus::Info,
            summary: "passt/pasta not found (will use QEMU built-in user-mode slirp networking)"
                .into(),
            remediation: Some(
                "Install `passt` for lower-latency rootless networking without slirp overhead."
                    .into(),
            ),
        },
    }
}

fn existing_ancestor(path: &Path) -> PathBuf {
    let mut current = path.to_path_buf();
    while !current.exists() {
        if let Some(parent) = current.parent() {
            current = parent.to_path_buf();
        } else {
            return PathBuf::from("/");
        }
    }
    current
}

fn find_on_path(binary: &str) -> Option<PathBuf> {
    let path_var = env::var_os("PATH")?;
    for dir in env::split_paths(&path_var) {
        let candidate = dir.join(binary);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

/// Parses available space in MiB from POSIX `df -Pk` output.
pub fn parse_df_avail_mib(output: &str) -> Option<u64> {
    let data_line = output.lines().nth(1)?;
    let cols: Vec<&str> = data_line.split_whitespace().collect();
    if cols.len() < 4 {
        return None;
    }
    let avail_kib: u64 = cols[3].parse().ok()?;
    Some(avail_kib / 1024)
}

/// Extracts primary and supplementary numeric GIDs from `/proc/self/status`.
pub fn parse_proc_status_gids(content: &str) -> BTreeSet<u32> {
    let mut gids = BTreeSet::new();
    for line in content.lines() {
        if let Some(rest) = line.strip_prefix("Gid:") {
            if let Some(primary) = rest.split_whitespace().next().and_then(|s| s.parse().ok()) {
                gids.insert(primary);
            }
        } else if let Some(rest) = line.strip_prefix("Groups:") {
            for token in rest.split_whitespace() {
                if let Ok(gid) = token.parse::<u32>() {
                    gids.insert(gid);
                }
            }
        }
    }
    gids
}

/// Parses `/etc/group` into a `gid -> group_name` map.
pub fn parse_etc_group_names(content: &str) -> BTreeMap<u32, String> {
    let mut map = BTreeMap::new();
    for line in content.lines() {
        let mut parts = line.split(':');
        let Some(name) = parts.next() else { continue };
        let Some(_pw) = parts.next() else { continue };
        let Some(gid_str) = parts.next() else {
            continue;
        };
        if let Ok(gid) = gid_str.parse::<u32>() {
            map.insert(gid, name.to_string());
        }
    }
    map
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_df_pk_available_space_in_mib() {
        let sample = "Filesystem     1024-blocks      Used Available Capacity Mounted on\n/dev/nvme0n1p2   487394816 120000000 342000000      26% /\n";
        assert_eq!(parse_df_avail_mib(sample), Some(342_000_000 / 1024));
    }

    #[test]
    fn parses_proc_status_and_etc_group_membership() {
        let status = "Name:\tcosmodroid\nGid:\t1000\t1000\t1000\t1000\nGroups:\t44 108 992 1000 \n";
        let etc_group = "video:x:44:user\nkvm:x:108:user\nrender:x:992:user\nuser:x:1000:\n";

        let gids = parse_proc_status_gids(status);
        let names = parse_etc_group_names(etc_group);

        let resolved: BTreeSet<&str> = gids
            .iter()
            .filter_map(|g| names.get(g).map(String::as_str))
            .collect();
        assert!(resolved.contains("kvm"));
        assert!(resolved.contains("render"));
        assert!(resolved.contains("video"));
    }
}
