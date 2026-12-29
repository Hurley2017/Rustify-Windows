use anyhow::{bail, Context, Result};
use clap::{Parser, ValueEnum};
use regex::Regex;
use reqwest::blocking::Client;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;
use zip::ZipArchive;

const DEFAULT_CATALOG: &str = include_str!("../catalog/apps.json");
const USER_AGENT: &str = concat!("Rustify-Windows/", env!("CARGO_PKG_VERSION"));

#[derive(Debug, Clone, Copy, ValueEnum, PartialEq, Eq)]
enum InstallMode {
    Setup,
    Portable,
}

impl InstallMode {
    fn as_str(self) -> &'static str {
        match self {
            InstallMode::Setup => "Setup",
            InstallMode::Portable => "Portable",
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum, PartialEq, Eq)]
enum ArchArg {
    Auto,
    X64,
    Arm64,
}

#[derive(Parser, Debug)]
#[command(
    name = "rustify",
    version,
    about = "Lightweight Rust installer for replacing native Windows apps with Rust alternatives"
)]
struct Cli {
    /// Specific app IDs to install (comma-separated or repeated)
    #[arg(short, long, value_delimiter = ',')]
    apps: Vec<String>,

    /// Select all enabled apps in the catalog
    #[arg(long)]
    all: bool,

    /// Preferred installation mode (falls back if unavailable)
    #[arg(short, long, value_enum, default_value_t = InstallMode::Setup)]
    mode: InstallMode,

    /// Target Windows CPU architecture
    #[arg(long, value_enum, default_value_t = ArchArg::Auto)]
    arch: ArchArg,

    /// Directory for downloaded installers and archives
    #[arg(long, default_value = "downloads")]
    download_dir: PathBuf,

    /// Directory for extracted portable apps (defaults to %LOCALAPPDATA%\Rustify-Windows)
    #[arg(long)]
    portable_dir: Option<PathBuf>,

    /// Path to a custom apps.json catalog (defaults to embedded catalog/apps.json)
    #[arg(long)]
    catalog: Option<PathBuf>,

    /// List catalog apps and their latest GitHub releases without downloading
    #[arg(short, long)]
    list: bool,

    /// Preview resolved download URLs and paths without downloading or installing
    #[arg(long)]
    dry_run: bool,

    /// Download (and verify SHA-256) without executing installers
    #[arg(long)]
    download_only: bool,

    /// Skip SHA-256 checksum verification
    #[arg(long)]
    skip_checksum: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Catalog {
    apps: Vec<AppEntry>,
    #[serde(default)]
    planned: Vec<PlannedEntry>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AppEntry {
    id: String,
    name: String,
    replaces: String,
    repo: String,
    enabled: bool,
    checksum_asset: Option<String>,
    assets: ArchAssets,
}

#[derive(Debug, Clone, Deserialize)]
struct ArchAssets {
    x64: Option<ModePatterns>,
    arm64: Option<ModePatterns>,
}

#[derive(Debug, Clone, Deserialize)]
struct ModePatterns {
    setup: Option<String>,
    portable: Option<String>,
}

#[derive(Debug, Deserialize)]
struct PlannedEntry {
    replaces: String,
    status: String,
    notes: String,
}

#[derive(Debug, Deserialize)]
struct GhRelease {
    tag_name: String,
    assets: Vec<GhAsset>,
}

#[derive(Debug, Clone, Deserialize)]
struct GhAsset {
    name: String,
    size: u64,
    browser_download_url: String,
}

struct ResolvedAsset {
    asset: GhAsset,
    checksum_asset: Option<GhAsset>,
    resolved_mode: InstallMode,
    used_fallback: bool,
}

struct SummaryRow {
    app: String,
    status: String,
    version: String,
}

fn detect_arch(arg: ArchArg) -> &'static str {
    match arg {
        ArchArg::X64 => "x64",
        ArchArg::Arm64 => "arm64",
        ArchArg::Auto => {
            if cfg!(target_arch = "aarch64") {
                "arm64"
            } else {
                "x64"
            }
        }
    }
}

fn default_portable_dir() -> PathBuf {
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        PathBuf::from(local).join("Rustify-Windows")
    } else {
        PathBuf::from("portable")
    }
}

fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.2} MB", b / MB)
    } else if b >= KB {
        format!("{:.1} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

fn load_catalog(path: Option<&Path>) -> Result<Catalog> {
    let raw = match path {
        Some(p) => fs::read_to_string(p)
            .with_context(|| format!("Failed to read catalog at {}", p.display()))?,
        None => DEFAULT_CATALOG.to_string(),
    };
    serde_json::from_str(&raw).context("Failed to parse catalog JSON")
}

fn build_client() -> Result<Client> {
    Client::builder()
        .user_agent(USER_AGENT)
        .timeout(Duration::from_secs(120))
        .build()
        .context("Failed to initialize HTTP client")
}

fn fetch_latest_release(client: &Client, repo: &str) -> Result<GhRelease> {
    let url = format!("https://api.github.com/repos/{repo}/releases/latest");
    let resp = client
        .get(&url)
        .header("Accept", "application/vnd.github+json")
        .send()
        .with_context(|| format!("Request failed for {url}"))?
        .error_for_status()
        .with_context(|| format!("GitHub API error for {repo}"))?;
    resp.json::<GhRelease>()
        .with_context(|| format!("Invalid JSON response for {repo}"))
}

fn resolve_asset(
    app: &AppEntry,
    release: &GhRelease,
    arch: &str,
    preferred: InstallMode,
) -> Result<Option<ResolvedAsset>> {
    let spec = match arch {
        "arm64" => app.assets.arm64.as_ref(),
        _ => app.assets.x64.as_ref(),
    };
    let Some(spec) = spec else {
        return Ok(None);
    };

    let (primary, fallback, fallback_mode) = match preferred {
        InstallMode::Setup => (spec.setup.as_deref(), spec.portable.as_deref(), InstallMode::Portable),
        InstallMode::Portable => (spec.portable.as_deref(), spec.setup.as_deref(), InstallMode::Setup),
    };

    let (pattern, resolved_mode, used_fallback) = if let Some(p) = primary.filter(|s| !s.is_empty()) {
        (p, preferred, false)
    } else if let Some(p) = fallback.filter(|s| !s.is_empty()) {
        (p, fallback_mode, true)
    } else {
        return Ok(None);
    };

    let re = Regex::new(pattern)
        .with_context(|| format!("Invalid asset regex '{pattern}' for {}", app.id))?;
    let Some(asset) = release.assets.iter().find(|a| re.is_match(&a.name)).cloned() else {
        return Ok(None);
    };

    let checksum_asset = if let Some(cs_pat) = app.checksum_asset.as_deref().filter(|s| !s.is_empty()) {
        let cs_re = Regex::new(cs_pat)
            .with_context(|| format!("Invalid checksum regex '{cs_pat}' for {}", app.id))?;
        release.assets.iter().find(|a| cs_re.is_match(&a.name)).cloned()
    } else {
        None
    };

    Ok(Some(ResolvedAsset {
        asset,
        checksum_asset,
        resolved_mode,
        used_fallback,
    }))
}

fn download_to_file(client: &Client, url: &str, dest: &Path) -> Result<()> {
    let mut resp = client
        .get(url)
        .send()
        .with_context(|| format!("Download request failed for {url}"))?
        .error_for_status()
        .with_context(|| format!("Download returned error for {url}"))?;

    let mut file =
        File::create(dest).with_context(|| format!("Failed to create {}", dest.display()))?;
    io::copy(&mut resp, &mut file)
        .with_context(|| format!("Failed while writing {}", dest.display()))?;
    file.flush()?;
    Ok(())
}

fn verify_sha256(client: &Client, file_path: &Path, asset_name: &str, checksum_url: &str) -> Result<bool> {
    let text = client
        .get(checksum_url)
        .send()
        .with_context(|| format!("Failed to download checksums from {checksum_url}"))?
        .error_for_status()?
        .text()?;

    let re = Regex::new(r"^([a-fA-F0-9]{64})\s+\*?(.+)$")?;
    let mut expected: Option<String> = None;

    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(caps) = re.captures(trimmed) {
            let hash = caps[1].to_ascii_lowercase();
            let name = caps[2].trim().trim_start_matches("./");
            if name == asset_name {
                expected = Some(hash);
                break;
            }
        }
    }

    let Some(expected) = expected else {
        println!("[WARN]    No checksum entry found for '{asset_name}'; skipping verification.");
        return Ok(true);
    };

    let mut file = File::open(file_path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let actual = format!("{:x}", hasher.finalize());

    if actual == expected {
        println!("[Rustify] SHA-256 verified for {asset_name}");
        Ok(true)
    } else {
        eprintln!("[ERROR]   SHA-256 mismatch for {asset_name}");
        eprintln!("          Expected: {expected}");
        eprintln!("          Actual:   {actual}");
        Ok(false)
    }
}

fn extract_zip(zip_path: &Path, dest_dir: &Path) -> Result<()> {
    let file = File::open(zip_path)?;
    let mut archive = ZipArchive::new(file)?;
    fs::create_dir_all(dest_dir)?;

    for i in 0..archive.len() {
        let mut entry = archive.by_index(i)?;
        let Some(rel_path) = entry.enclosed_name().map(PathBuf::from) else {
            continue;
        };
        let out_path = dest_dir.join(rel_path);
        if entry.is_dir() {
            fs::create_dir_all(&out_path)?;
        } else {
            if let Some(parent) = out_path.parent() {
                fs::create_dir_all(parent)?;
            }
            let mut out_file = File::create(&out_path)?;
            io::copy(&mut entry, &mut out_file)?;
        }
    }
    Ok(())
}

fn select_interactive(available: &[AppEntry]) -> Result<Vec<AppEntry>> {
    println!();
    println!("Available Rustify-Windows apps:");
    for (idx, app) in available.iter().enumerate() {
        println!(
            "  [{}] {:<12} (replaces {}) - {}",
            idx + 1,
            app.name,
            app.replaces,
            app.repo
        );
    }
    println!("  [A] All apps");
    println!("  [Q] Quit");
    print!("\nSelect apps (e.g. 1,3 or A): ");
    io::stdout().flush()?;

    let mut input = String::new();
    io::stdin().read_line(&mut input)?;
    let trimmed = input.trim();

    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("q") {
        return Ok(Vec::new());
    }
    if trimmed.eq_ignore_ascii_case("a") {
        return Ok(available.to_vec());
    }

    let mut seen = HashSet::new();
    let mut chosen = Vec::new();
    for tok in trimmed.split(|c: char| c == ',' || c.is_whitespace()) {
        if tok.is_empty() {
            continue;
        }
        if let Ok(num) = tok.parse::<usize>() {
            if num >= 1 && num <= available.len() {
                let app = &available[num - 1];
                if seen.insert(app.id.clone()) {
                    chosen.push(app.clone());
                }
                continue;
            }
        }
        let lower = tok.to_ascii_lowercase();
        if let Some(app) = available.iter().find(|a| a.id.eq_ignore_ascii_case(&lower)) {
            if seen.insert(app.id.clone()) {
                chosen.push(app.clone());
            }
        } else {
            println!("[WARN]    Ignoring unknown selection: '{tok}'");
        }
    }
    Ok(chosen)
}

fn run_list(client: &Client, catalog: &Catalog, enabled: &[AppEntry], arch: &str, mode: InstallMode) {
    println!();
    for app in enabled {
        println!("{} [{}] - replaces {}", app.name, app.id, app.replaces);
        println!("  Repo: {}", app.repo);
        match fetch_latest_release(client, &app.repo) {
            Ok(rel) => match resolve_asset(app, &rel, arch, mode) {
                Ok(Some(res)) => {
                    let fallback = if res.used_fallback {
                        format!(" (fallback to {})", res.resolved_mode.as_str())
                    } else {
                        String::new()
                    };
                    let cs = if res.checksum_asset.is_some() {
                        "checksum: yes"
                    } else {
                        "checksum: none"
                    };
                    println!(
                        "  Latest: {} -> {} ({}){} | {}",
                        rel.tag_name,
                        res.asset.name,
                        format_bytes(res.asset.size),
                        fallback,
                        cs
                    );
                }
                Ok(None) => println!("  Latest: {} -> no matching {arch} asset", rel.tag_name),
                Err(e) => println!("  Latest: {} -> resolve error: {e}", rel.tag_name),
            },
            Err(e) => println!("  Latest: failed to fetch ({e})"),
        }
    }

    if !catalog.planned.is_empty() {
        println!("\nPlanned (not yet in installer):");
        for p in &catalog.planned {
            println!("  - {} [{}]: {}", p.replaces, p.status, p.notes);
        }
    }
    println!();
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let catalog = load_catalog(cli.catalog.as_deref())?;
    let enabled: Vec<AppEntry> = catalog.apps.iter().filter(|a| a.enabled).cloned().collect();
    let arch = detect_arch(cli.arch);
    let portable_root = cli.portable_dir.clone().unwrap_or_else(default_portable_dir);
    let client = build_client()?;

    println!("\n=== Rustify-Windows Installer (Rust) ===");
    println!(
        "Architecture: {arch} | Mode: {} | Apps in catalog: {}",
        cli.mode.as_str(),
        enabled.len()
    );

    if cli.list {
        run_list(&client, &catalog, &enabled, arch, cli.mode);
        return Ok(());
    }

    let selected: Vec<AppEntry> = if cli.all {
        enabled.clone()
    } else if !cli.apps.is_empty() {
        let mut chosen = Vec::new();
        let mut seen = HashSet::new();
        for id in &cli.apps {
            let trimmed = id.trim().to_ascii_lowercase();
            if let Some(app) = enabled.iter().find(|a| a.id.eq_ignore_ascii_case(&trimmed)) {
                if seen.insert(app.id.clone()) {
                    chosen.push(app.clone());
                }
            } else {
                println!("[WARN]    Unknown app id '{id}' (skipped).");
            }
        }
        chosen
    } else {
        select_interactive(&enabled)?
    };

    if selected.is_empty() {
        println!("[Rustify] No apps selected. Exiting.");
        return Ok(());
    }

    if !cli.dry_run {
        fs::create_dir_all(&cli.download_dir)
            .with_context(|| format!("Failed to create {}", cli.download_dir.display()))?;
    }

    let mut summary: Vec<SummaryRow> = Vec::new();

    for app in &selected {
        println!("\n[Rustify] Processing {} ({})...", app.name, app.repo);

        let release = match fetch_latest_release(&client, &app.repo) {
            Ok(r) => r,
            Err(e) => {
                eprintln!("[ERROR]   Failed to fetch release for {}: {e}", app.repo);
                summary.push(SummaryRow {
                    app: app.name.clone(),
                    status: "Failed (API)".into(),
                    version: "-".into(),
                });
                continue;
            }
        };

        let resolved = match resolve_asset(app, &release, arch, cli.mode)? {
            Some(r) => r,
            None => {
                println!(
                    "[WARN]    No compatible {arch} asset found for {} ({}).",
                    app.name, release.tag_name
                );
                summary.push(SummaryRow {
                    app: app.name.clone(),
                    status: "Skipped (no asset)".into(),
                    version: release.tag_name,
                });
                continue;
            }
        };

        if resolved.used_fallback {
            println!(
                "[WARN]    {} has no {} build for {arch}; using {} instead.",
                app.name,
                cli.mode.as_str(),
                resolved.resolved_mode.as_str()
            );
        }

        let dest = cli.download_dir.join(&resolved.asset.name);
        if cli.dry_run {
            println!("  [DryRun] Version:  {}", release.tag_name);
            println!(
                "  [DryRun] Asset:    {} ({})",
                resolved.asset.name,
                format_bytes(resolved.asset.size)
            );
            println!("  [DryRun] URL:      {}", resolved.asset.browser_download_url);
            println!("  [DryRun] Dest:     {}", dest.display());
            match &resolved.checksum_asset {
                Some(cs) => println!("  [DryRun] Checksum: {}", cs.name),
                None => println!("  [DryRun] Checksum: (not provided by upstream release)"),
            }
            summary.push(SummaryRow {
                app: app.name.clone(),
                status: format!("DryRun ({})", resolved.resolved_mode.as_str()),
                version: release.tag_name,
            });
            continue;
        }

        println!(
            "[Rustify] Downloading {} ({})...",
            resolved.asset.name,
            format_bytes(resolved.asset.size)
        );
        if let Err(e) = download_to_file(&client, &resolved.asset.browser_download_url, &dest) {
            eprintln!("[ERROR]   Download failed for {}: {e}", app.name);
            summary.push(SummaryRow {
                app: app.name.clone(),
                status: "Failed (download)".into(),
                version: release.tag_name,
            });
            continue;
        }

        if !cli.skip_checksum {
            if let Some(cs) = &resolved.checksum_asset {
                match verify_sha256(&client, &dest, &resolved.asset.name, &cs.browser_download_url) {
                    Ok(true) => {}
                    Ok(false) => {
                        let _ = fs::remove_file(&dest);
                        summary.push(SummaryRow {
                            app: app.name.clone(),
                            status: "Failed (checksum)".into(),
                            version: release.tag_name,
                        });
                        continue;
                    }
                    Err(e) => {
                        eprintln!("[ERROR]   Checksum check failed for {}: {e}", app.name);
                        summary.push(SummaryRow {
                            app: app.name.clone(),
                            status: "Failed (checksum)".into(),
                            version: release.tag_name,
                        });
                        continue;
                    }
                }
            } else {
                println!(
                    "[WARN]    Upstream release does not publish a checksum file for {}.",
                    app.name
                );
            }
        }

        if cli.download_only {
            println!("[Rustify] Saved to {}", dest.display());
            summary.push(SummaryRow {
                app: app.name.clone(),
                status: "Downloaded".into(),
                version: release.tag_name,
            });
            continue;
        }

        match resolved.resolved_mode {
            InstallMode::Portable => {
                let app_dir = portable_root.join(&app.id);
                if resolved.asset.name.to_ascii_lowercase().ends_with(".zip") {
                    println!("[Rustify] Extracting archive to {}...", app_dir.display());
                    extract_zip(&dest, &app_dir)?;
                } else {
                    fs::create_dir_all(&app_dir)?;
                    let exe_dest = app_dir.join(&resolved.asset.name);
                    fs::copy(&dest, &exe_dest)?;
                    println!("[Rustify] Copied portable executable to {}", exe_dest.display());
                }
                summary.push(SummaryRow {
                    app: app.name.clone(),
                    status: "Installed (Portable)".into(),
                    version: release.tag_name,
                });
            }
            InstallMode::Setup => {
                println!("[Rustify] Launching installer for {}...", app.name);
                match Command::new(&dest).status() {
                    Ok(status) if status.success() => {
                        summary.push(SummaryRow {
                            app: app.name.clone(),
                            status: "Installed (Setup)".into(),
                            version: release.tag_name,
                        });
                    }
                    Ok(status) => {
                        let code = status
                            .code()
                            .map(|c| c.to_string())
                            .unwrap_or_else(|| "unknown".into());
                        println!("[WARN]    {} installer exited with code {code}.", app.name);
                        summary.push(SummaryRow {
                            app: app.name.clone(),
                            status: format!("Exited ({code})"),
                            version: release.tag_name,
                        });
                    }
                    Err(e) => {
                        eprintln!("[ERROR]   Failed to run installer for {}: {e}", app.name);
                        bail!("Could not launch {}", dest.display());
                    }
                }
            }
        }
    }

    println!("\n=== Summary ===");
    println!("{:<14} {:<24} {}", "App", "Status", "Version");
    println!("{:<14} {:<24} {}", "---", "------", "-------");
    for row in &summary {
        println!("{:<14} {:<24} {}", row.app, row.status, row.version);
    }
    println!();

    Ok(())
}
