//! Phase 8 CLI handlers: GitHub Releases self-updater, system setup helper,
//! privacy-redacted support bundle, host benchmarks, profile backup/restore, and shell completions.

use std::fmt::Write as _;
use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use clap::CommandFactory;
use cosmodroid_core::{ConfigRepository, CosmoDroidPaths};
use cosmodroid_doctor::run_diagnostics;
use cosmodroid_updater::github_updater::build_github_client;
use cosmodroid_updater::{
    DEFAULT_GITHUB_API_BASE, UpdateSource, apply_update, apply_user_setup, check_for_updates,
    detect_install_bin_dir, export_backup, export_support_bundle, format_benchmark_markdown,
    import_backup, inspect_setup_status, parse_github_repo_slug, render_privileged_fix_script,
    run_host_benchmark,
};

use crate::{BackupAction, Cli, UpdateAction};

pub async fn handle_update(action: UpdateAction) -> Result<()> {
    let paths = CosmoDroidPaths::resolve()?;
    let repo = ConfigRepository::new(paths);
    let mut cfg = repo.load_global_config()?;

    match action {
        UpdateAction::SetRepo { repo_slug } => {
            let (owner, name) = parse_github_repo_slug(&repo_slug)?;
            let normalized = format!("{owner}/{name}");
            cfg.github_repo.clone_from(&normalized);
            repo.save_global_config(&cfg)?;
            println!("Saved GitHub update repository -> {normalized}");
            Ok(())
        }
        UpdateAction::Check {
            repo_slug,
            api_base,
            prerelease,
        } => {
            let source = UpdateSource {
                github_repo: repo_slug.unwrap_or(cfg.github_repo),
                api_base_url: api_base.unwrap_or_else(|| DEFAULT_GITHUB_API_BASE.into()),
                include_prereleases: prerelease,
            };
            handle_update_check(&source).await
        }
        UpdateAction::Apply {
            repo_slug,
            api_base,
            bin_dir,
            public_key,
            prerelease,
            force,
        } => {
            let source = UpdateSource {
                github_repo: repo_slug.unwrap_or(cfg.github_repo),
                api_base_url: api_base.unwrap_or_else(|| DEFAULT_GITHUB_API_BASE.into()),
                include_prereleases: prerelease,
            };
            handle_update_apply(&source, bin_dir, public_key.as_deref(), force).await
        }
    }
}

async fn handle_update_check(source: &UpdateSource) -> Result<()> {
    let client = build_github_client()?;
    let res = check_for_updates(&client, source, cosmodroid_core::APP_VERSION).await?;
    println!("CosmoDroid GitHub Release Updater ({})", res.repo);
    println!("  installed : v{}", res.current_version);
    println!("  latest    : v{}", res.latest_version);
    if res.managed_by_flatpak {
        println!(
            "  package   : Flatpak (update with `flatpak update io.github.cosmodroid.CosmoDroid`)"
        );
    }
    if res.update_available {
        if let Some(rel) = res.release {
            println!("  status    : UPDATE AVAILABLE ({})", rel.tag_name);
            println!(
                "  asset     : {} ({} bytes)",
                rel.asset_name, rel.asset_size_bytes
            );
            println!("  url       : {}", rel.html_url);
            if !rel.body.trim().is_empty() {
                let preview: String = rel.body.lines().take(5).collect::<Vec<_>>().join("\n    ");
                println!("  notes     :\n    {preview}");
            }
        }
        println!("Run `cosmodroid update apply` to download, verify SHA-256, and install.");
    } else {
        println!("  status    : Up to date.");
    }
    Ok(())
}

async fn handle_update_apply(
    source: &UpdateSource,
    bin_dir: Option<PathBuf>,
    public_key: Option<&str>,
    force: bool,
) -> Result<()> {
    let client = build_github_client()?;
    let check = check_for_updates(&client, source, cosmodroid_core::APP_VERSION).await?;
    if !check.update_available && !force {
        println!(
            "CosmoDroid v{} is already up to date (latest: v{}). Pass --force to reinstall.",
            check.current_version, check.latest_version
        );
        return Ok(());
    }
    let release = check
        .release
        .context("no compatible Linux release asset published for this architecture")?;
    let target_dir = bin_dir.unwrap_or_else(detect_install_bin_dir);
    println!(
        "Downloading {} from {} -> {}...",
        release.asset_name,
        check.repo,
        target_dir.display()
    );
    let outcome = apply_update(&client, &release, &target_dir, public_key).await?;
    println!(
        "Updated CosmoDroid to v{} in {}",
        outcome.installed_version,
        outcome.install_dir.display()
    );
    println!("  SHA-256  : {}", outcome.asset_sha256);
    println!("  binaries : {}", outcome.updated_binaries.join(", "));
    println!("Restart `cosmodroid-daemon` and `cosmodroid-ui` to run the new version.");
    Ok(())
}

pub fn handle_setup(
    apply_user: bool,
    print_privileged_fix: bool,
    bin_dir: Option<PathBuf>,
) -> Result<()> {
    if print_privileged_fix {
        let user = std::env::var("USER").unwrap_or_else(|_| "$USER".into());
        print!("{}", render_privileged_fix_script(&user));
        return Ok(());
    }

    if apply_user {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .context("HOME environment variable is unset")?;
        let target_bin = bin_dir.unwrap_or_else(detect_install_bin_dir);
        let systemd_dir = home.join(".config/systemd/user");
        let apps_dir = home.join(".local/share/applications");
        let outcome = apply_user_setup(&target_bin, &systemd_dir, &apps_dir)?;
        println!(
            "Installed systemd user unit : {}",
            outcome.systemd_service_path.display()
        );
        println!(
            "Installed desktop launcher  : {}",
            outcome.desktop_entry_path.display()
        );
        println!("Next step: {}", outcome.next_command_hint);
        return Ok(());
    }

    let st = inspect_setup_status();
    println!("CosmoDroid Linux Setup Status:");
    println!("  /dev/kvm present     : {}", yes_no(st.kvm_present));
    println!("  /dev/kvm r/w access  : {}", yes_no(st.kvm_accessible));
    println!(
        "  udev rules installed : {}",
        yes_no(st.udev_rules_installed)
    );
    println!(
        "  systemd user service : {} ({})",
        yes_no(st.user_systemd_service_installed),
        st.user_systemd_service_path.display()
    );
    println!(
        "  desktop launcher     : {} ({})",
        yes_no(st.desktop_launcher_installed),
        st.desktop_launcher_path.display()
    );
    if !st.user_systemd_service_installed || !st.desktop_launcher_installed {
        println!(
            "Run `cosmodroid setup --apply-user` to install user desktop & daemon integration."
        );
    }
    if !st.kvm_accessible || !st.udev_rules_installed {
        println!("Run `cosmodroid setup --print-privileged-fix` to view the KVM/udev fix script.");
    }
    Ok(())
}

pub fn handle_support_bundle(out: Option<PathBuf>) -> Result<()> {
    let paths = CosmoDroidPaths::resolve()?;
    let report = run_diagnostics();
    let dest = out.unwrap_or_else(|| PathBuf::from("cosmodroid-support-bundle.zip"));
    let summary = export_support_bundle(&paths, &report, &dest)?;
    println!(
        "Exported privacy-redacted support bundle -> {} ({} files, {} bytes)",
        summary.output_path.display(),
        summary.file_count,
        summary.size_bytes
    );
    println!(
        "  excluded secrets: {}",
        summary.excluded_secrets.join(", ")
    );
    Ok(())
}

pub fn handle_bench(json: bool) -> Result<()> {
    let report = run_diagnostics();
    let bench = run_host_benchmark(&report);
    if json {
        println!("{}", serde_json::to_string_pretty(&bench)?);
    } else {
        print!("{}", format_benchmark_markdown(&bench));
    }
    Ok(())
}

pub fn handle_backup(action: BackupAction) -> Result<()> {
    let paths = CosmoDroidPaths::resolve()?;
    match action {
        BackupAction::Export {
            out,
            include_snapshots,
        } => {
            let summary = export_backup(&paths, &out, include_snapshots)?;
            println!(
                "Exported CosmoDroid backup -> {} ({} files, {} bytes, snapshots: {})",
                summary.archive_path.display(),
                summary.file_count,
                summary.total_bytes,
                yes_no(summary.includes_snapshots)
            );
        }
        BackupAction::Import { archive } => {
            let summary = import_backup(&paths, &archive)?;
            println!(
                "Restored CosmoDroid backup from {} ({} files, {} bytes)",
                summary.archive_path.display(),
                summary.file_count,
                summary.total_bytes
            );
        }
    }
    Ok(())
}

pub fn handle_completions(shell: &str) -> Result<()> {
    let cmd = Cli::command();
    let top_subs: Vec<(&str, String)> = cmd
        .get_subcommands()
        .map(|s| {
            let about = s
                .get_about()
                .map_or_else(String::new, ToString::to_string)
                .replace(['\'', '"', '\n'], " ");
            (s.get_name(), about)
        })
        .collect();

    let mut out = String::new();
    match shell.trim().to_ascii_lowercase().as_str() {
        "bash" => {
            let names: Vec<&str> = top_subs.iter().map(|(n, _)| *n).collect();
            let _ = writeln!(out, "# Bash completion for cosmodroid");
            let _ = writeln!(out, "_cosmodroid_complete() {{");
            let _ = writeln!(out, "    local cur=\"${{COMP_WORDS[COMP_CWORD]}}\"");
            let _ = writeln!(out, "    if [[ $COMP_CWORD -eq 1 ]]; then");
            let _ = writeln!(
                out,
                "        COMPREPLY=( $(compgen -W \"{}\" -- \"$cur\") )",
                names.join(" ")
            );
            let _ = writeln!(out, "        return 0");
            let _ = writeln!(out, "    fi");
            let _ = writeln!(out, "    case \"${{COMP_WORDS[1]}}\" in");
            for sub in cmd.get_subcommands() {
                let nested: Vec<&str> =
                    sub.get_subcommands().map(clap::Command::get_name).collect();
                if !nested.is_empty() {
                    let _ = writeln!(out, "        {})", sub.get_name());
                    let _ = writeln!(
                        out,
                        "            COMPREPLY=( $(compgen -W \"{}\" -- \"$cur\") ) ;;",
                        nested.join(" ")
                    );
                }
            }
            let _ = writeln!(out, "    esac");
            let _ = writeln!(out, "}}");
            let _ = writeln!(out, "complete -F _cosmodroid_complete cosmodroid");
        }
        "zsh" => {
            let _ = writeln!(out, "#compdef cosmodroid");
            let _ = writeln!(out, "_cosmodroid() {{");
            let _ = writeln!(out, "  local -a commands");
            let _ = writeln!(out, "  commands=(");
            for (name, about) in &top_subs {
                let _ = writeln!(out, "    '{name}:{about}'");
            }
            let _ = writeln!(out, "  )");
            let _ = writeln!(out, "  _describe 'command' commands");
            let _ = writeln!(out, "}}");
            let _ = writeln!(out, "compdef _cosmodroid cosmodroid");
        }
        "fish" => {
            let _ = writeln!(out, "# Fish completion for cosmodroid");
            for (name, about) in &top_subs {
                let _ = writeln!(
                    out,
                    "complete -c cosmodroid -n '__fish_use_subcommand' -a '{name}' -d '{about}'"
                );
            }
            for sub in cmd.get_subcommands() {
                let parent = sub.get_name();
                for child in sub.get_subcommands() {
                    let about = child
                        .get_about()
                        .map_or_else(String::new, ToString::to_string)
                        .replace(['\'', '"', '\n'], " ");
                    let _ = writeln!(
                        out,
                        "complete -c cosmodroid -n '__fish_seen_subcommand_from {parent}' -a '{}' -d '{about}'",
                        child.get_name()
                    );
                }
            }
        }
        other => bail!("unsupported shell '{other}' (expected: bash, zsh, or fish)"),
    }
    print!("{out}");
    Ok(())
}

const fn yes_no(v: bool) -> &'static str {
    if v { "yes" } else { "no" }
}
