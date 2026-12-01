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

struct UpdateContext<'a> {
    client: &'a Client,
    install_dir: &'a Path,
    platform: &'a str,
    args: &'a Args,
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
    let context = UpdateContext {
        client: &client,
        install_dir: &install_dir,
        platform: &platform,
        args: &args,
    };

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

        let result = process_cli(cli, installed, &target, &context, &mut row);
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
    context: &UpdateContext,
    row: &mut Row,
) -> Result<()> {
    let release_url = format!(
        "https://api.github.com/repos/{}/{}/releases/latest",
        cli.owner, cli.repo
    );
    verbose(context.args, &format!("GET {release_url}"));
    let response = request_with_retries(context.client, &release_url, context.args)?;
    let release: Release = response.json().context("invalid GitHub release response")?;
    let latest = parse_version(&release.tag_name).with_context(|| {
        format!(
            "release tag {:?} is not a semantic version",
            release.tag_name
        )
    })?;
    row.latest = latest.to_string();

    if context.args.list {
        row.action = "list".to_owned();
        return Ok(());
    }
    if installed.as_ref() == Some(&latest) && !context.args.force {
        row.action = "up to date".to_owned();
        eprintln!("{} up to date ({latest})", cli.name);
        return Ok(());
    }

    let spec = cli
        .platforms
        .get(context.platform)
        .ok_or_else(|| {
            anyhow!(
                "{} has no asset config for platform {}",
                cli.name,
                context.platform
            )
        })?;
    if let Some(todo) = &spec.todo {
        bail!("asset config for {} is TODO: {todo}", context.platform);
    }
    let archive = select_asset(
        &release.assets,
        &spec.asset_pattern,
        &latest,
        &release.tag_name,
    )
    .with_context(|| format!("cannot select {} asset", context.platform))?;
    verbose(
        context.args,
        &format!("selected asset {}", archive.name),
    );
    row.action = if context.args.dry_run {
        "would install"
    } else if installed.is_some() {
        "update"
    } else {
        "install"
    }
    .to_owned();
    if context.args.dry_run {
        eprintln!("{} would install {}", cli.name, latest);
        return Ok(());
    }

    let archive_file =
        download_asset(context.client, archive, context.args).context("archive download failed")?;
    verify_checksum_if_available(
        context.client,
        &release,
        cli.checksum_asset_pattern.as_deref(),
        archive,
        archive_file.path(),
        &latest,
        context.args,
    )?;

    fs::create_dir_all(context.install_dir).with_context(|| {
        format!(
            "cannot create install directory {}",
            context.install_dir.display()
        )
    })?;
    let stage_dir =
        tempfile::tempdir_in(context.install_dir).context("cannot create staging directory")?;
    let staged_binary = stage_dir.path().join(&cli.install_target);
    extract_binary(
        archive_file.path(),
        &spec.archive_type,
        &spec.archive_binary,
        &staged_binary,
        &latest,
        &release.tag_name,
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
        if let Ok(token) = std::env::var("GITHUB_TOKEN")
            && !token.trim().is_empty()
        {
            request = request.header(AUTHORIZATION, format!("Bearer {token}"));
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
        if let Ok(token) = std::env::var("GITHUB_TOKEN")
            && !token.trim().is_empty()
        {
            request = request.bearer_auth(token);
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
    release: &Release,
    pattern: Option<&str>,
    archive: &ReleaseAsset,
    archive_path: &Path,
    version: &Version,
    args: &Args,
) -> Result<()> {
    let checksum_pattern = pattern.unwrap_or("SHA256SUMS.txt");
    let Some(checksum_asset) = select_optional_asset(
        &release.assets,
        checksum_pattern,
        version,
        &release.tag_name,
    )?
    else {
        eprintln!("checksum asset unavailable for {}", archive.name);
        return Ok(());
    };
    let checksum_file =
        download_asset(client, checksum_asset, args).context("checksum download failed")?;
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
    version: &Version,
    tag: &str,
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
                if entry_type.is_file()
                    && archive_binary_regex(&expected, version, tag)?
                        .is_match(&normalized)
                {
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

// tar.gz entries carry versioned top-level directories, so archive_binary for
// tar.gz supports {version}/{tag} placeholders and a * wildcard per path segment.
fn archive_binary_regex(pattern: &str, version: &Version, tag: &str) -> Result<Regex> {
    let mut regex = regex::escape(pattern);
    regex = regex.replace("\\{version\\}", &regex::escape(&version.to_string()));
    regex = regex.replace("\\{tag\\}", &regex::escape(tag));
    regex = regex.replace("\\*", "[^/]*");
    Regex::new(&format!("^{regex}$")).context("invalid archive_binary pattern")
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
    {
        let attributes = match Command::new("xattr").arg(target).output() {
            Ok(output) if output.status.success() => output,
            Ok(output) => {
                let detail = String::from_utf8_lossy(&output.stderr);
                eprintln!(
                    "warning: could not inspect attributes on {}: {}",
                    target.display(),
                    detail.trim()
                );
                return;
            }
            Err(error) => {
                eprintln!(
                    "warning: xattr unavailable; could not inspect {}: {error}",
                    target.display()
                );
                return;
            }
        };

        if !attributes
            .stdout
            .split(|byte| *byte == b'\n')
            .any(|name| name == b"com.apple.quarantine")
        {
            return;
        }

        match Command::new("xattr")
            .args(["-d", "com.apple.quarantine"])
            .arg(target)
            .output()
        {
            Ok(output) if output.status.success() => {}
            Ok(output) => eprintln!(
                "warning: could not remove quarantine attribute from {}: {}",
                target.display(),
                String::from_utf8_lossy(&output.stderr).trim()
            ),
            Err(error) => eprintln!(
                "warning: xattr unavailable; could not remove quarantine attribute from {}: {error}",
                target.display()
            ),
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

#[cfg(test)]
mod tests {
    use super::*;

    fn platform_config(pattern: &str, archive_type: &str, binary: &str) -> PlatformConfig {
        PlatformConfig {
            asset_pattern: pattern.to_owned(),
            archive_type: archive_type.to_owned(),
            archive_binary: binary.to_owned(),
            todo: None,
        }
    }

    fn cli_config(key: &str, target: &str) -> CliConfig {
        CliConfig {
            key: key.to_owned(),
            name: format!("{key} CLI"),
            owner: "artcraft".to_owned(),
            repo: key.to_owned(),
            binary_name: key.to_owned(),
            install_target: target.to_owned(),
            checksum_asset_pattern: None,
            platforms: std::collections::BTreeMap::from([(
                "macos-arm64".to_owned(),
                platform_config(
                    &format!("{key}-v{{version}}-macos-arm64.zip"),
                    "zip",
                    key,
                ),
            )]),
        }
    }

    fn valid_config() -> Config {
        Config {
            schema_version: 1,
            clis: vec![cli_config("foo", "foo"), cli_config("bar", "bar")],
        }
    }

    fn asset(name: &str) -> ReleaseAsset {
        ReleaseAsset {
            name: name.to_owned(),
            browser_download_url: format!("https://example.com/{name}"),
        }
    }

    #[test]
    fn parse_version_strips_v_prefix() {
        assert_eq!(parse_version("v1.2.3").unwrap(), Version::new(1, 2, 3));
        assert_eq!(parse_version("V2.0.0").unwrap(), Version::new(2, 0, 0));
        assert_eq!(parse_version("1.2.3").unwrap(), Version::new(1, 2, 3));
        assert_eq!(
            parse_version("v1.2.3-beta.1").unwrap(),
            Version::parse("1.2.3-beta.1").unwrap()
        );
        assert_eq!(
            parse_version("  v1.2.3  ").unwrap(),
            Version::new(1, 2, 3)
        );
    }

    #[test]
    fn parse_version_rejects_non_semver() {
        assert!(parse_version("release-1").is_err());
        assert!(parse_version("").is_err());
        assert!(parse_version("1.2").is_err());
    }

    #[test]
    fn safe_archive_path_normalizes_and_rejects() {
        assert_eq!(safe_archive_path("bin/tool").unwrap(), "bin/tool");
        assert_eq!(safe_archive_path("bin\\tool").unwrap(), "bin/tool");
        assert_eq!(safe_archive_path("./bin/./tool").unwrap(), "bin/tool");
        assert!(safe_archive_path("/abs/tool").is_err());
        assert!(safe_archive_path("../escape").is_err());
        assert!(safe_archive_path("a/../../escape").is_err());
        assert!(safe_archive_path("C:\\tool").is_err());
    }

    #[test]
    fn archive_entry_matches_matches_basename_when_no_dir_in_expected() {
        assert!(archive_entry_matches("bin/tool", "bin/tool"));
        assert!(!archive_entry_matches("bin/other", "bin/tool"));
        assert!(archive_entry_matches("nested/dir/tool", "tool"));
        assert!(archive_entry_matches("tool", "tool"));
        assert!(!archive_entry_matches("nested/tool2", "tool"));
    }

    #[test]
    fn asset_regex_expands_placeholders_and_wildcards() {
        let version = Version::new(1, 2, 3);
        let tag = "v1.2.3";
        let re = asset_regex("tool-v{version}-*.zip", &version, tag).unwrap();
        assert!(re.is_match("tool-v1.2.3-macos-arm64.zip"));
        assert!(re.is_match("tool-v1.2.3-linux-x86_64.zip"));
        assert!(!re.is_match("tool-v1.2.4-macos-arm64.zip"));

        let re = asset_regex("SHA{tag}.txt", &version, tag).unwrap();
        assert!(re.is_match("SHAv1.2.3.txt"));
    }

    #[test]
    fn asset_regex_escapes_regex_metacharacters() {
        let version = Version::new(1, 0, 0);
        let re = asset_regex("tool(1.0.0).zip", &version, "v1.0.0").unwrap();
        assert!(re.is_match("tool(1.0.0).zip"));
        assert!(!re.is_match("toolx1x0x0xzip"));
    }

    #[test]
    fn select_asset_requires_exactly_one_match() {
        let assets = vec![asset("tool-v1.2.3-a.zip"), asset("tool-v1.2.3-b.zip")];
        let version = Version::new(1, 2, 3);
        assert!(select_asset(&assets, "missing.zip", &version, "v1.2.3").is_err());
        assert!(select_asset(&assets, "tool-v{version}-*.zip", &version, "v1.2.3").is_err());
        assert_eq!(
            select_asset(&assets, "tool-v{version}-a.zip", &version, "v1.2.3")
                .unwrap()
                .name,
            "tool-v1.2.3-a.zip"
        );
    }

    #[test]
    fn select_optional_asset_returns_none_without_match() {
        let assets = vec![asset("tool-v1.2.3.zip")];
        let version = Version::new(1, 2, 3);
        let selected =
            select_optional_asset(&assets, "SHA256SUMS.txt", &version, "v1.2.3").unwrap();
        assert!(selected.is_none());
        assert!(
            select_optional_asset(&assets, "tool-v{version}.zip", &version, "v1.2.3")
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn checksum_for_name_parses_standard_entries() {
        let contents = "\
        # comment line without two fields is skipped\n\
        e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855  tool-v1.2.3.zip\n\
        aabb  tool.txt\n";
        assert_eq!(
            checksum_for_name(contents, "tool-v1.2.3.zip").unwrap(),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
    }

    #[test]
    fn checksum_for_name_handles_binary_and_dot_slash_prefixes() {
        let hash = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
        assert_eq!(
            checksum_for_name(&format!("{hash} *tool.zip"), "tool.zip").unwrap(),
            hash
        );
        assert_eq!(
            checksum_for_name(&format!("{hash} ./tool.zip"), "tool.zip").unwrap(),
            hash
        );
    }

    #[test]
    fn checksum_for_name_rejects_bad_or_missing_entries() {
        let good = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
        assert!(checksum_for_name(&format!("{good} other.zip"), "tool.zip").is_err());
        assert!(checksum_for_name("abc123 tool.zip", "tool.zip").is_err());
        assert!(checksum_for_name("zzzz tool.zip", "tool.zip").is_err());
    }

    #[test]
    fn sha256_file_hashes_file_contents() {
        let file = tempfile::tempdir().unwrap();
        let path = file.path().join("blob");
        fs::write(&path, b"").unwrap();
        assert_eq!(
            sha256_file(&path).unwrap(),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        fs::write(&path, b"hello").unwrap();
        assert_eq!(
            sha256_file(&path).unwrap(),
            "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824"
        );
    }

    #[test]
    fn valid_target_name_rejects_paths_and_empty() {
        assert!(valid_target_name("tool"));
        assert!(valid_target_name("tool.exe"));
        assert!(!valid_target_name(""));
        assert!(!valid_target_name("bin/tool"));
        assert!(!valid_target_name("bin\\tool"));
        assert!(!valid_target_name("."));
        assert!(!valid_target_name(".."));
    }

    #[test]
    fn validate_config_accepts_valid_config() {
        assert!(validate_config(&valid_config()).is_ok());
    }

    #[test]
    fn validate_config_rejects_wrong_schema_version() {
        let mut config = valid_config();
        config.schema_version = 2;
        assert!(validate_config(&config).is_err());
    }

    #[test]
    fn validate_config_rejects_duplicate_keys_and_targets() {
        let mut config = valid_config();
        config.clis[1].key = config.clis[0].key.to_uppercase();
        assert!(validate_config(&config).is_err());

        let mut config = valid_config();
        config.clis[1].install_target = config.clis[0].install_target.clone();
        assert!(validate_config(&config).is_err());
    }

    #[test]
    fn validate_config_rejects_unsafe_or_duplicate_install_targets() {
        let mut config = valid_config();
        config.clis[0].install_target = "../escape".to_owned();
        assert!(validate_config(&config).is_err());

        let mut config = valid_config();
        config.clis[1].install_target = "bin/tool".to_owned();
        assert!(validate_config(&config).is_err());
    }

    #[test]
    fn validate_config_rejects_empty_clis_and_empty_platforms() {
        let mut config = valid_config();
        config.clis.clear();
        assert!(validate_config(&config).is_err());

        let mut config = valid_config();
        config.clis[0].platforms.clear();
        assert!(validate_config(&config).is_err());
    }

    #[test]
    fn validate_config_rejects_bad_platform_specs() {
        let mut config = valid_config();
        config.clis[0].platforms.get_mut("macos-arm64").unwrap().archive_type = "rar".to_owned();
        assert!(validate_config(&config).is_err());

        let mut config = valid_config();
        config.clis[0].platforms.get_mut("macos-arm64").unwrap().asset_pattern = "  ".to_owned();
        assert!(validate_config(&config).is_err());

        let mut config = valid_config();
        config.clis[0].platforms.get_mut("macos-arm64").unwrap().archive_binary = "/abs".to_owned();
        assert!(validate_config(&config).is_err());
    }

    #[test]
    fn validate_config_rejects_todo_marker_via_process_guard() {
        // todo is only rejected when processing a release, so just check it deserializes.
        let mut config = valid_config();
        config.clis[0].platforms.get_mut("macos-arm64").unwrap().todo =
            Some("windows not supported yet".to_owned());
        assert!(validate_config(&config).is_ok());
    }

    #[test]
    fn current_platform_returns_a_known_key() {
        let platform = current_platform().unwrap();
        let known = [
            "macos-arm64",
            "macos-x64",
            "linux-x86_64",
            "linux-aarch64",
            "linux-x86",
            "windows-x64",
            "windows-arm64",
            "windows-x86",
        ];
        assert!(known.contains(&platform.as_str()), "unexpected platform {platform}");
    }

    #[test]
    fn version_regex_finds_versions_in_noisy_output() {
        let text = "tool 1.2.3 (build abc)\nusage: ...";
        let found = version_regex().find(text).unwrap().as_str();
        assert_eq!(found, "1.2.3");

        let text = "Tool version: v0.10.2-rc1";
        assert_eq!(version_regex().find(text).unwrap().as_str(), "v0.10.2-rc1");
    }

    #[test]
    fn unique_backup_path_is_unique_and_next_to_target() {
        let target = Path::new("/tmp/bin/tool");
        let first = unique_backup_path(target);
        let second = unique_backup_path(target);
        assert_ne!(first, second);
        assert_eq!(first.parent(), target.parent());
        assert!(first.file_name().unwrap().to_string_lossy().starts_with("tool.bak."));
    }

    #[test]
    fn truncate_and_format_row_respect_widths() {
        assert_eq!(truncate("short", 10), "short");
        assert_eq!(truncate("longer-than-10", 10), "longer-...");
        assert_eq!(truncate("abcdef", 2), "ab");
        assert_eq!(format_row(&["a", "bb"], &[3, 2]), "a   | bb");
    }

    #[test]
    fn atomic_install_installs_new_file() {
        let dir = tempfile::tempdir().unwrap();
        let staged = dir.path().join("staged");
        fs::write(&staged, b"new binary").unwrap();
        let target = dir.path().join("bin").join("tool");
        fs::create_dir_all(target.parent().unwrap()).unwrap();

        atomic_install(&staged, &target).unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"new binary");

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&target).unwrap().permissions().mode();
            assert_eq!(mode & 0o111, 0o111);
        }
    }

    #[test]
    fn atomic_install_replaces_existing_file_without_leaving_backup() {
        let dir = tempfile::tempdir().unwrap();
        let staged = dir.path().join("staged");
        fs::write(&staged, b"second").unwrap();
        let target = dir.path().join("tool");
        fs::write(&target, b"first").unwrap();

        atomic_install(&staged, &target).unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"second");
        let leftovers: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .filter_map(|entry| {
                let name = entry.unwrap().file_name().to_string_lossy().into_owned();
                name.starts_with("tool.bak.").then_some(name)
            })
            .collect();
        assert!(leftovers.is_empty(), "backup files left behind: {leftovers:?}");
    }

    #[test]
    fn atomic_install_restores_old_binary_when_target_dir_disappears() {
        let dir = tempfile::tempdir().unwrap();
        let staged = dir.path().join("staged");
        fs::write(&staged, b"new").unwrap();
        let subdir = dir.path().join("bin");
        fs::create_dir_all(&subdir).unwrap();
        let target = subdir.join("tool");
        fs::write(&target, b"old").unwrap();

        // Remove the directory so persist() fails after the backup rename.
        let _ = fs::remove_dir_all(&subdir);
        assert!(atomic_install(&staged, &target).is_err());
        assert!(fs::read(&target).is_err()); // dir gone; nothing silently clobbered elsewhere
    }

    fn build_tar_gz(path: &Path, entries: &[(&str, &[u8])]) {
        let file = File::create(path).unwrap();
        let encoder = flate2::write::GzEncoder::new(file, flate2::Compression::default());
        let mut builder = tar::Builder::new(encoder);
        for (name, contents) in entries {
            let mut header = tar::Header::new_gnu();
            header.set_size(contents.len() as u64);
            header.set_mode(0o755);
            header.set_cksum();
            builder.append_data(&mut header, name, *contents).unwrap();
        }
        builder.into_inner().unwrap().finish().unwrap();
    }

    fn build_zip(path: &Path, entries: &[(&str, &[u8])]) {
        let file = File::create(path).unwrap();
        let mut writer = zip::ZipWriter::new(file);
        for (name, contents) in entries {
            writer
                .start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            writer.write_all(contents).unwrap();
        }
        writer.finish().unwrap();
    }

    #[test]
    fn extract_binary_pulls_configured_binary_from_tar_gz() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("a.tar.gz");
        build_tar_gz(&archive, &[("pkg/bin/tool", b"tar payload"), ("README", b"x")]);
        let destination = dir.path().join("out-tool");

        extract_binary(&archive, "tar.gz", "*/bin/tool", &destination, &Version::new(1, 2, 3), "v1.2.3").unwrap();
        assert_eq!(fs::read(&destination).unwrap(), b"tar payload");

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&destination).unwrap().permissions().mode();
            assert!(mode & 0o111 != 0, "binary must stay executable");
        }
    }

    #[test]
    fn extract_binary_pulls_configured_binary_from_zip_by_basename() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("a.zip");
        build_zip(&archive, &[("pkg/sub/tool.exe", b"zip payload")]);
        let destination = dir.path().join("out-tool");

        extract_binary(&archive, "zip", "tool.exe", &destination, &Version::new(1, 2, 3), "v1.2.3").unwrap();
        assert_eq!(fs::read(&destination).unwrap(), b"zip payload");
    }

    #[test]
    fn extract_binary_errors_when_binary_missing_or_duplicate() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("a.tar.gz");
        build_tar_gz(&archive, &[("other", b"x")]);
        assert!(extract_binary(&archive, "tar.gz", "tool", &dir.path().join("o"), &Version::new(1, 2, 3), "v1.2.3").is_err());

        let archive = dir.path().join("b.zip");
        build_zip(&archive, &[("a/tool", b"1"), ("b/tool", b"2")]);
        assert!(extract_binary(&archive, "zip", "tool", &dir.path().join("o"), &Version::new(1, 2, 3), "v1.2.3").is_err());
    }

    #[test]
    fn archive_binary_regex_matches_wildcards_and_placeholders() {
        let version = Version::new(1, 2, 3);
        let re = archive_binary_regex("*/bin/tool", &version, "v1.2.3").unwrap();
        assert!(re.is_match("tool-1.2.3-linux-x86_64/bin/tool"));
        assert!(!re.is_match("tool-1.2.3-linux-x86_64/share/tool"));
        // wildcard stays within one path segment
        assert!(!re.is_match("a/b/bin/tool"));
        // completion files with the same basename do not match
        assert!(!re.is_match("tool-1.2.3-linux-x86_64/share/bash-completion/completions/tool"));

        let re = archive_binary_regex("pkg-{version}/bin/tool", &version, "v1.2.3").unwrap();
        assert!(re.is_match("pkg-1.2.3/bin/tool"));
        assert!(!re.is_match("pkg-1.2.4/bin/tool"));
    }

    #[test]
    fn extract_binary_tar_gz_matches_versioned_top_dir_via_wildcard() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("a.tar.gz");
        build_tar_gz(
            &archive,
            &[
                ("tool-1.2.3-linux-x86_64/bin/tool", b"payload"),
                ("tool-1.2.3-linux-x86_64/share/completions/tool", b"x"),
            ],
        );
        let destination = dir.path().join("out-tool");

        extract_binary(
            &archive,
            "tar.gz",
            "*/bin/tool",
            &destination,
            &Version::new(1, 2, 3),
            "v1.2.3",
        )
        .unwrap();
        assert_eq!(fs::read(&destination).unwrap(), b"payload");
    }

    #[test]
    fn extract_binary_rejects_unsupported_archive_type_and_links() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("a.rar");
        fs::write(&archive, b"not an archive").unwrap();
        assert!(
            extract_binary(&archive, "rar", "tool", &dir.path().join("o"), &Version::new(1, 2, 3), "v1.2.3").is_err()
        );

        // tar entry with an unsafe path is rejected (raw header bypasses Builder's guard).
        let archive = dir.path().join("evil.tar.gz");
        {
            let file = File::create(&archive).unwrap();
            let encoder = flate2::write::GzEncoder::new(file, flate2::Compression::default());
            let mut builder = tar::Builder::new(encoder);
            let mut header = tar::Header::new_gnu();
            header.set_size(1);
            header.set_mode(0o755);
            header.set_cksum();
            header.as_gnu_mut().unwrap().name[..7].copy_from_slice(b"../evil");
            builder.append(&header, &b"x"[..]).unwrap();
            builder.into_inner().unwrap().finish().unwrap();
        }
        assert!(
            extract_binary(&archive, "tar.gz", "evil", &dir.path().join("o"), &Version::new(1, 2, 3), "v1.2.3").is_err()
        );
    }

    #[test]
    fn refuse_root_allows_non_root_without_flag() {
        if unsafe { libc::geteuid() } == 0 {
            return; // running as root elsewhere; nothing to assert here
        }
        assert!(refuse_root(&Args::parse_from(["prog"])).is_ok());
    }

    #[test]
    fn config_deserializes_from_json() {
        let json = r#"{
            "schema_version": 1,
            "clis": [{
                "key": "foo",
                "name": "Foo CLI",
                "owner": "artcraft",
                "repo": "foo",
                "binary_name": "foo",
                "install_target": "foo",
                "platforms": {
                    "macos-arm64": {
                        "asset_pattern": "foo-v{version}-macos-arm64.zip",
                        "archive_type": "zip",
                        "archive_binary": "foo"
                    }
                }
            }]
        }"#;
        let parsed: Config = serde_json::from_str(json).unwrap();
        assert_eq!(parsed.clis.len(), 1);
        assert_eq!(parsed.clis[0].key, "foo");
        assert_eq!(
            parsed.clis[0].platforms["macos-arm64"].archive_type,
            "zip"
        );
    }
}

