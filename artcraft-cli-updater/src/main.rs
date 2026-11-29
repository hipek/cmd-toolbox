use anyhow::{Context, Result, anyhow, bail};
use clap::Parser;
use flate2::read::GzDecoder;
use regex::Regex;
use reqwest::blocking::{Client, Response};
use reqwest::header::{ACCEPT, AUTHORIZATION, USER_AGENT};
use semver::Version;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;
use tempfile::NamedTempFile;

#[derive(Debug, Parser)]
#[command(version, about = "Update configured ArtCraft CLI tools")]
struct Args {
    /// Show planned actions without downloading or installing files.
    #[arg(long)]
    dry_run: bool,
    /// Reinstall even when installed version equals latest.
    #[arg(long)]
    force: bool,
    /// Process one CLI by config key or display name.
    #[arg(long, value_name = "NAME")]
    only: Option<String>,
    /// Show installed and latest versions without installing.
    #[arg(long)]
    list: bool,
    /// Print request and asset details to stderr.
    #[arg(long)]
    verbose: bool,
    /// Allow running as root on Unix.
    #[arg(long)]
    allow_root: bool,
    /// Use a config file other than ~/.artcraft-clis.json.
    #[arg(long, value_name = "PATH")]
    config: Option<PathBuf>,
}

#[derive(Debug, Deserialize)]
struct Config {
    schema_version: u32,
    clis: Vec<CliConfig>,
}

#[derive(Debug, Deserialize)]
struct CliConfig {
    key: String,
    name: String,
    owner: String,
    repo: String,
    binary_name: String,
    install_target: String,
    #[serde(default)]
    checksum_asset_pattern: Option<String>,
    platforms: std::collections::BTreeMap<String, PlatformConfig>,
}

#[derive(Debug, Deserialize)]
struct PlatformConfig {
    asset_pattern: String,
    archive_type: String,
    archive_binary: String,
    #[serde(default)]
    todo: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Release {
    tag_name: String,
    assets: Vec<ReleaseAsset>,
}

#[derive(Debug, Deserialize, Clone)]
struct ReleaseAsset {
    name: String,
    browser_download_url: String,
}

#[derive(Debug)]
struct Row {
    name: String,
    installed: String,
    latest: String,
    action: String,
    result: String,
}

fn main() {
    let args = Args::parse();
    if let Err(error) = run(args) {
        eprintln!("error: {error:#}");
        std::process::exit(1);
    }
}

fn run(args: Args) -> Result<()> {
    refuse_root(&args)?;
    let config_path = match args.config.as_ref() {
        Some(path) => path.clone(),
        None => dirs::home_dir()
            .context("could not determine home directory")?
            .join(".artcraft-clis.json"),
    };
    let config_text = fs::read_to_string(&config_path)
        .with_context(|| format!("cannot read config {}", config_path.display()))?;
    let config: Config = serde_json::from_str(&config_text)
        .with_context(|| format!("invalid JSON config {}", config_path.display()))?;
    validate_config(&config)?;

    let selected: Vec<&CliConfig> = config
        .clis
        .iter()
        .filter(|cli| {
            args.only.as_ref().is_none_or(|only| {
                cli.key.eq_ignore_ascii_case(only) || cli.name.eq_ignore_ascii_case(only)
            })
        })
        .collect();
    if selected.is_empty() {
        bail!(
            "no CLI matched --only{}",
            args.only
                .as_ref()
                .map(|s| format!(" {s}"))
                .unwrap_or_default()
        );
    }

    let platform = current_platform()?;
    let install_dir = install_directory()?;
    let client = Client::builder()
        .user_agent("artcraft-cli-updater/0.1")
        .timeout(Duration::from_secs(45))
        .build()
        .context("could not create HTTP client")?;

    let mut rows = Vec::with_capacity(selected.len());
    let mut any_failed = false;
    for cli in selected {
        eprintln!("checking {}", cli.name);
        let install_target = if platform.starts_with("windows-")
            && !cli.install_target.to_lowercase().ends_with(".exe")
        {
            format!("{}.exe", cli.install_target)
        } else {
            cli.install_target.clone()
        };
        let target = install_dir.join(install_target);
        let installed = detect_installed(cli, &target);
        let installed_label = installed
            .as_ref()
            .map(|v| v.to_string())
            .unwrap_or_else(|| "not installed".to_owned());
        let mut row = Row {
            name: cli.name.clone(),
            installed: installed_label,
            latest: "unknown".to_owned(),
            action: if args.list { "list" } else { "check" }.to_owned(),
            result: "failed".to_owned(),
        };

        let result = process_cli(
            cli,
            installed,
            &target,
            &install_dir,
            &platform,
            &client,
            &args,
            &mut row,
        );
        match result {
            Ok(()) => row.result = "ok".to_owned(),
            Err(error) => {
                any_failed = true;
                row.result = format!("failed: {error:#}");
                eprintln!("{}: {error:#}", cli.name);
            }
        }
        rows.push(row);
    }
    print_summary(&rows);
    if any_failed {
        std::process::exit(1);
    }
    Ok(())
}

fn validate_config(config: &Config) -> Result<()> {
    if config.schema_version != 1 {
        bail!(
            "unsupported config schema_version {}; expected 1",
            config.schema_version
        );
    }
    let mut keys = HashSet::new();
    let mut targets = HashSet::new();
    for cli in &config.clis {
        if cli.key.trim().is_empty() || cli.name.trim().is_empty() {
            bail!("CLI key and name must not be empty");
        }
        if !keys.insert(cli.key.to_lowercase()) {
            bail!("duplicate CLI key: {}", cli.key);
        }
        if !valid_target_name(&cli.install_target) {
            bail!(
                "{} has unsafe install_target {:?}; use a single filename",
                cli.key,
                cli.install_target
            );
        }
        if !targets.insert(cli.install_target.to_lowercase()) {
            bail!("duplicate install_target: {}", cli.install_target);
        }
        if cli.platforms.is_empty() {
            bail!("{} has no platform definitions", cli.key);
        }
        for (platform, spec) in &cli.platforms {
            if spec.asset_pattern.trim().is_empty() {
                bail!("{} {platform} has an empty asset_pattern", cli.key);
            }
            if !matches!(spec.archive_type.as_str(), "zip" | "tar.gz" | "tgz") {
                bail!(
                    "{} {platform} has unsupported archive_type {:?}",
                    cli.key,
                    spec.archive_type
                );
            }
            let archive_path = safe_archive_path(&spec.archive_binary)
                .with_context(|| format!("{} {platform} has unsafe archive_binary", cli.key))?;
            if archive_path.is_empty() {
                bail!("{} {platform} has an empty archive_binary", cli.key);
            }
        }
    }
    if config.clis.is_empty() {
        bail!("config contains no CLIs");
    }
    Ok(())
}

fn process_cli(
    cli: &CliConfig,
    installed: Option<Version>,
    target: &Path,
    install_dir: &Path,
    platform: &str,
    client: &Client,
    args: &Args,
    row: &mut Row,
) -> Result<()> {
    let release_url = format!(
        "https://api.github.com/repos/{}/{}/releases/latest",
        cli.owner, cli.repo
    );
    verbose(args, &format!("GET {release_url}"));
    let response = request_with_retries(client, &release_url, args)?;
    let release: Release = response.json().context("invalid GitHub release response")?;
    let latest = parse_version(&release.tag_name).with_context(|| {
        format!(
            "release tag {:?} is not a semantic version",
            release.tag_name
        )
    })?;
    row.latest = latest.to_string();

    if args.list {
        row.action = "list".to_owned();
        return Ok(());
    }
    if installed.as_ref() == Some(&latest) && !args.force {
        row.action = "up to date".to_owned();
        eprintln!("{} up to date ({latest})", cli.name);
        return Ok(());
    }

    let spec = cli
        .platforms
        .get(platform)
        .ok_or_else(|| anyhow!("{} has no asset config for platform {platform}", cli.name))?;
    if let Some(todo) = &spec.todo {
        bail!("asset config for {platform} is TODO: {todo}");
    }
    let archive = select_asset(
        &release.assets,
        &spec.asset_pattern,
        &latest,
        &release.tag_name,
    )
    .with_context(|| format!("cannot select {platform} asset"))?;
    verbose(args, &format!("selected asset {}", archive.name));
    row.action = if args.dry_run {
        "would install"
    } else if installed.is_some() {
        "update"
    } else {
        "install"
    }
    .to_owned();
    if args.dry_run {
        eprintln!("{} would install {}", cli.name, latest);
        return Ok(());
    }

    let archive_file = download_asset(client, &archive, args).context("archive download failed")?;
    verify_checksum_if_available(
        client,
        &release.assets,
        cli.checksum_asset_pattern.as_deref(),
        &archive,
        archive_file.path(),
        &latest,
        &release.tag_name,
        args,
    )?;

    fs::create_dir_all(install_dir)
        .with_context(|| format!("cannot create install directory {}", install_dir.display()))?;
    let stage_dir = tempfile::tempdir_in(install_dir).context("cannot create staging directory")?;
    let staged_binary = stage_dir.path().join(&cli.install_target);
    extract_binary(
        archive_file.path(),
        &spec.archive_type,
        &spec.archive_binary,
        &staged_binary,
    )?;
    atomic_install(&staged_binary, target)?;
    strip_quarantine(target);
    eprintln!("{} installed {}", cli.name, latest);
    Ok(())
}

fn request_with_retries(client: &Client, url: &str, args: &Args) -> Result<Response> {
    let mut last = None;
    for attempt in 1..=3 {
        let mut request = client
            .get(url)
            .header(ACCEPT, "application/vnd.github+json");
        if let Ok(token) = std::env::var("GITHUB_TOKEN") {
            if !token.trim().is_empty() {
                request = request.header(AUTHORIZATION, format!("Bearer {token}"));
            }
        }
        request = request.header(USER_AGENT, "artcraft-cli-updater");
        match request.send() {
            Ok(response) if response.status().is_server_error() => {
                last = Some(anyhow!("GitHub returned HTTP {}", response.status()));
            }
            Ok(response) if response.status().as_u16() == 403 => {
                bail!(
                    "GitHub returned 403 (rate limit or access denied); set GITHUB_TOKEN to raise API limits"
                )
            }
            Ok(response) if !response.status().is_success() => {
                bail!("GitHub returned HTTP {}", response.status())
            }
            Ok(response) => return Ok(response),
            Err(error) => last = Some(anyhow!("request failed: {error}")),
        }
        if attempt < 3 {
            let delay = Duration::from_millis(400 * (1 << (attempt - 1)));
            verbose(
                args,
                &format!(
                    "transient failure; retry {}/3 in {} ms",
                    attempt + 1,
                    delay.as_millis()
                ),
            );
            std::thread::sleep(delay);
        }
    }
    Err(last.unwrap_or_else(|| anyhow!("request failed")))
}

fn download_asset(client: &Client, asset: &ReleaseAsset, args: &Args) -> Result<NamedTempFile> {
    let mut file = NamedTempFile::new().context("cannot create download temp file")?;
    let mut last = None;
    for attempt in 1..=3 {
        file.as_file_mut().set_len(0)?;
        file.as_file_mut().seek(std::io::SeekFrom::Start(0))?;
        let mut request = client
            .get(&asset.browser_download_url)
            .header(USER_AGENT, "artcraft-cli-updater");
        if let Ok(token) = std::env::var("GITHUB_TOKEN") {
            if !token.trim().is_empty() {
                request = request.bearer_auth(token);
            }
        }
        match request.send() {
            Ok(response) if response.status().is_server_error() => {
                last = Some(anyhow!("download returned HTTP {}", response.status()));
            }
            Ok(response) if !response.status().is_success() => {
                bail!("download returned HTTP {}", response.status())
            }
            Ok(mut response) => match io::copy(&mut response, file.as_file_mut()) {
                Ok(_) => {
                    file.as_file_mut().flush()?;
                    return Ok(file);
                }
                Err(error) => last = Some(anyhow!("download stream failed: {error}")),
            },
            Err(error) => last = Some(anyhow!("download request failed: {error}")),
        }
        if attempt < 3 {
            let delay = Duration::from_millis(400 * (1 << (attempt - 1)));
            verbose(
                args,
                &format!(
                    "download failed; retry {}/3 in {} ms",
                    attempt + 1,
                    delay.as_millis()
                ),
            );
            std::thread::sleep(delay);
        }
    }
    Err(last.unwrap_or_else(|| anyhow!("download failed")))
}

fn verify_checksum_if_available(
    client: &Client,
    assets: &[ReleaseAsset],
    pattern: Option<&str>,
    archive: &ReleaseAsset,
    archive_path: &Path,
    version: &Version,
    tag: &str,
    args: &Args,
) -> Result<()> {
    let checksum_pattern = pattern.unwrap_or("SHA256SUMS.txt");
    let Some(checksum_asset) = select_optional_asset(assets, checksum_pattern, version, tag)?
    else {
        eprintln!("checksum asset unavailable for {}", archive.name);
        return Ok(());
    };
    let checksum_file =
        download_asset(client, &checksum_asset, args).context("checksum download failed")?;
    let text =
        fs::read_to_string(checksum_file.path()).context("checksum asset is not UTF-8 text")?;
    let expected = checksum_for_name(&text, &archive.name)
        .with_context(|| format!("checksum asset has no entry for {}", archive.name))?;
    let actual = sha256_file(archive_path)?;
    if !expected.eq_ignore_ascii_case(&actual) {
        bail!(
            "SHA-256 mismatch for {} (expected {}, got {})",
            archive.name,
            expected,
            actual
        );
    }
    verbose(args, &format!("checksum verified for {}", archive.name));
    Ok(())
}

fn select_optional_asset<'a>(
    assets: &'a [ReleaseAsset],
    pattern: &str,
    version: &Version,
    tag: &str,
) -> Result<Option<&'a ReleaseAsset>> {
    let regex = asset_regex(pattern, version, tag)?;
    let matching: Vec<&ReleaseAsset> = assets.iter().filter(|a| regex.is_match(&a.name)).collect();
    match matching.as_slice() {
        [] => Ok(None),
        [asset] => Ok(Some(*asset)),
        _ => bail!("checksum asset pattern {pattern:?} matched multiple assets"),
    }
}

fn select_asset<'a>(
    assets: &'a [ReleaseAsset],
    pattern: &str,
    version: &Version,
    tag: &str,
) -> Result<&'a ReleaseAsset> {
    let regex = asset_regex(pattern, version, tag)?;
    let matching: Vec<&ReleaseAsset> = assets.iter().filter(|a| regex.is_match(&a.name)).collect();
    match matching.as_slice() {
        [] => bail!(
            "no release asset matched {pattern:?}; assets: {}",
            assets
                .iter()
                .map(|a| a.name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ),
        [asset] => Ok(*asset),
        _ => bail!(
            "asset pattern {pattern:?} matched multiple assets: {}",
            matching
                .iter()
                .map(|a| a.name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

fn asset_regex(pattern: &str, version: &Version, tag: &str) -> Result<Regex> {
    let mut regex = regex::escape(pattern);
    regex = regex.replace("\\{version\\}", &regex::escape(&version.to_string()));
    regex = regex.replace("\\{tag\\}", &regex::escape(tag));
    regex = regex.replace("\\*", ".*");
    Regex::new(&format!("^{regex}$")).context("invalid asset pattern")
}

fn extract_binary(
    archive: &Path,
    archive_type: &str,
    binary_path: &str,
    destination: &Path,
) -> Result<()> {
    let expected = safe_archive_path(binary_path)?;
    let mut output = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(destination)
        .with_context(|| format!("cannot create staged binary {}", destination.display()))?;
    let mut found = false;
    let mut executable_mode = None;
    match archive_type {
        "zip" => {
            let file = File::open(archive)?;
            let mut zip = zip::ZipArchive::new(file).context("invalid ZIP archive")?;
            for index in 0..zip.len() {
                let mut entry = zip.by_index(index).context("cannot read ZIP entry")?;
                let entry_name = entry.name().to_owned();
                let normalized = safe_archive_path(&entry_name)
                    .with_context(|| format!("unsafe ZIP path {entry_name:?}"))?;
                let matches_binary = archive_entry_matches(&normalized, &expected);
                if entry.is_dir() {
                    continue;
                }
                if let Some(mode) = entry.unix_mode() {
                    if mode & 0o170000 == 0o120000 {
                        bail!("ZIP symlink entry is not allowed: {entry_name}");
                    }
                    if matches_binary {
                        executable_mode = Some(mode & 0o777);
                    }
                }
                if matches_binary {
                    if found {
                        bail!("archive contains duplicate configured binary path {binary_path:?}");
                    }
                    io::copy(&mut entry, &mut output)
                        .context("cannot extract configured binary")?;
                    found = true;
                }
            }
        }
        "tar.gz" | "tgz" => {
            let file = File::open(archive)?;
            let decoder = GzDecoder::new(file);
            let mut tar = tar::Archive::new(decoder);
            let entries = tar.entries().context("invalid tar.gz archive")?;
            for entry in entries {
                let mut entry = entry.context("cannot read tar entry")?;
                let entry_path = entry
                    .path()
                    .context("invalid tar path")?
                    .to_string_lossy()
                    .into_owned();
                let normalized = safe_archive_path(&entry_path)
                    .with_context(|| format!("unsafe tar path {entry_path:?}"))?;
                let entry_type = entry.header().entry_type();
                if entry_type.is_symlink() || entry_type.is_hard_link() {
                    bail!("tar links are not allowed: {entry_path}");
                }
                if entry_type.is_file() && archive_entry_matches(&normalized, &expected) {
                    if found {
                        bail!("archive contains duplicate configured binary path {binary_path:?}");
                    }
                    executable_mode = entry.header().mode().ok().map(|mode| mode & 0o777);
                    io::copy(&mut entry, &mut output)
                        .context("cannot extract configured binary")?;
                    found = true;
                }
            }
        }
        _ => bail!("unsupported archive type {archive_type:?}"),
    }
    if !found {
        bail!("archive does not contain configured binary path {binary_path:?}");
    }
    output.flush()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = executable_mode.unwrap_or(0o755) | 0o111;
        fs::set_permissions(destination, fs::Permissions::from_mode(mode))?;
    }
    #[cfg(not(unix))]
    let _ = executable_mode;
    Ok(())
}

fn safe_archive_path(raw: &str) -> Result<String> {
    let normalized = raw.replace('\\', "/");
    if normalized.starts_with('/')
        || normalized.starts_with("//")
        || normalized.as_bytes().get(1) == Some(&b':')
    {
        bail!("absolute archive path is not allowed: {raw:?}");
    }
    let path = Path::new(&normalized);
    let mut parts = Vec::new();
    for component in path.components() {
        match component {
            Component::Normal(part) => parts.push(part.to_string_lossy().to_string()),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                bail!("unsafe archive path: {raw:?}")
            }
        }
    }
    Ok(parts.join("/"))
}

fn archive_entry_matches(entry: &str, expected: &str) -> bool {
    if expected.contains('/') {
        entry == expected
    } else {
        entry.rsplit('/').next() == Some(expected)
    }
}

fn atomic_install(staged: &Path, target: &Path) -> Result<()> {
    let parent = target.parent().context("install target has no parent")?;
    let mut incoming =
        NamedTempFile::new_in(parent).context("cannot create incoming install file")?;
    let mut source = File::open(staged)?;
    io::copy(&mut source, incoming.as_file_mut()).context("cannot stage install binary")?;
    incoming.as_file_mut().flush()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(incoming.path(), fs::Permissions::from_mode(0o755))?;
    }

    let backup = unique_backup_path(target);
    let had_old = target.exists();
    if had_old {
        fs::rename(target, &backup)
            .with_context(|| format!("cannot move old binary to {}", backup.display()))?;
    }
    match incoming.persist(target) {
        Ok(_) => {
            if had_old {
                fs::remove_file(&backup).with_context(|| {
                    format!(
                        "installed new binary but could not remove backup {}",
                        backup.display()
                    )
                })?;
            }
            Ok(())
        }
        Err(error) => {
            if had_old {
                let _ = fs::rename(&backup, target);
            }
            Err(error.error).context("cannot atomically install new binary")
        }
    }
}

fn unique_backup_path(target: &Path) -> PathBuf {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let filename = target.file_name().unwrap_or_default().to_string_lossy();
    target.with_file_name(format!("{filename}.bak.{}.{}", std::process::id(), stamp))
}

fn detect_installed(cli: &CliConfig, target: &Path) -> Option<Version> {
    let command = if target.is_file() {
        target.to_path_buf()
    } else {
        PathBuf::from(&cli.binary_name)
    };
    let output = Command::new(command)
        .arg("--version")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .ok()?;
    let mut text = String::from_utf8_lossy(&output.stdout).to_string();
    text.push('\n');
    text.push_str(&String::from_utf8_lossy(&output.stderr));
    version_regex()
        .find(&text)
        .and_then(|m| parse_version(m.as_str()).ok())
}

fn version_regex() -> &'static Regex {
    static RE: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)v?\d+\.\d+\.\d+(?:-[0-9a-z.-]+)?(?:\+[0-9a-z.-]+)?").expect("static regex")
    })
}

fn parse_version(raw: &str) -> Result<Version> {
    let raw = raw.trim();
    let raw = raw
        .strip_prefix('v')
        .or_else(|| raw.strip_prefix('V'))
        .unwrap_or(raw);
    Version::parse(raw).context("invalid semantic version")
}

fn checksum_for_name(contents: &str, asset_name: &str) -> Result<String> {
    for line in contents.lines() {
        let line = line.trim();
        let mut fields = line.split_whitespace();
        let Some(hash) = fields.next() else { continue };
        let Some(name) = fields.next() else { continue };
        let name = name.trim_start_matches('*').trim_start_matches("./");
        if name == asset_name {
            if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
                bail!("invalid SHA-256 entry for {asset_name}");
            }
            return Ok(hash.to_owned());
        }
    }
    bail!("checksum entry not found")
}

fn sha256_file(path: &Path) -> Result<String> {
    let mut file = File::open(path)?;
    let mut hash = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hash.update(&buffer[..read]);
    }
    Ok(format!("{:x}", hash.finalize()))
}

fn current_platform() -> Result<String> {
    let os = std::env::consts::OS;
    let arch = std::env::consts::ARCH;
    let key = match (os, arch) {
        ("macos", "aarch64") => "macos-arm64",
        ("macos", "x86_64") => "macos-x64",
        ("linux", "x86_64") => "linux-x86_64",
        ("linux", "aarch64") => "linux-aarch64",
        ("linux", "x86") => "linux-x86",
        ("windows", "x86_64") => "windows-x64",
        ("windows", "aarch64") => "windows-arm64",
        ("windows", "x86") => "windows-x86",
        _ => bail!("unsupported platform/architecture: {os}/{arch}"),
    };
    Ok(key.to_owned())
}

fn install_directory() -> Result<PathBuf> {
    if let Some(root) = std::env::var_os("ARTCRAFT_HOME").filter(|s| !s.is_empty()) {
        return Ok(PathBuf::from(root).join("bin"));
    }
    Ok(dirs::home_dir()
        .context("could not determine home directory")?
        .join(".local")
        .join("bin"))
}

fn valid_target_name(name: &str) -> bool {
    !name.is_empty()
        && Path::new(name).file_name().is_some_and(|file| file == name)
        && !name.contains(['/', '\\'])
}

fn strip_quarantine(target: &Path) {
    #[cfg(target_os = "macos")]
    match Command::new("xattr")
        .args(["-d", "com.apple.quarantine"])
        .arg(target)
        .status()
    {
        Ok(status) if status.success() => {}
        Ok(_) => eprintln!(
            "warning: could not remove quarantine attribute from {}",
            target.display()
        ),
        Err(error) => {
            eprintln!("warning: xattr unavailable; could not remove quarantine attribute: {error}")
        }
    }
    #[cfg(not(target_os = "macos"))]
    let _ = target;
}

fn print_summary(rows: &[Row]) {
    let headers = [
        "CLI",
        "installed before",
        "latest",
        "action taken",
        "result",
    ];
    let mut widths = headers.map(str::len);
    for row in rows {
        let values = [
            row.name.as_str(),
            row.installed.as_str(),
            row.latest.as_str(),
            row.action.as_str(),
            row.result.as_str(),
        ];
        for (width, value) in widths.iter_mut().zip(values) {
            *width = (*width).max(value.len().min(64));
        }
    }
    let line = widths
        .iter()
        .map(|w| "-".repeat(*w))
        .collect::<Vec<_>>()
        .join("-+-");
    println!("{}", format_row(&headers, &widths));
    println!("{line}");
    for row in rows {
        let values = [
            row.name.as_str(),
            row.installed.as_str(),
            row.latest.as_str(),
            row.action.as_str(),
            row.result.as_str(),
        ];
        println!("{}", format_row(&values, &widths));
    }
}

fn format_row(values: &[&str], widths: &[usize]) -> String {
    values
        .iter()
        .zip(widths)
        .map(|(value, width)| format!("{:<width$}", truncate(value, *width), width = width))
        .collect::<Vec<_>>()
        .join(" | ")
}

fn truncate(value: &str, max: usize) -> String {
    if value.len() <= max {
        value.to_owned()
    } else if max <= 3 {
        value.chars().take(max).collect()
    } else {
        format!("{}...", value.chars().take(max - 3).collect::<String>())
    }
}

fn verbose(args: &Args, message: &str) {
    if args.verbose {
        eprintln!("verbose: {message}");
    }
}

fn refuse_root(args: &Args) -> Result<()> {
    #[cfg(unix)]
    if unsafe { libc::geteuid() } == 0 && !args.allow_root {
        bail!("refusing to run as root; pass --allow-root to override");
    }
    let _ = args;
    Ok(())
}

use std::io::Seek;
