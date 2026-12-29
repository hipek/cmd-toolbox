# ArtCraft CLI Updater

Rust tool to update configured ArtCraft CLI binaries from GitHub Releases.

## Install

```sh
make install    # builds and installs ~/bin/artcraft-cli-updater
```

The repo-level `make install` installs this tool too.

## Usage

Copy `artcraft-clis.example.json` to `~/.artcraft-clis.json`, then run:

```sh
artcraft-cli-updater --list
artcraft-cli-updater --dry-run
artcraft-cli-updater
```

On Windows, the default config is `%USERPROFILE%\.artcraft-clis.json`.

## Install directory

By default, binaries go to `~/.local/bin` on Unix and `%USERPROFILE%\.local\bin` on Windows. Set `ARTCRAFT_HOME` to use `$ARTCRAFT_HOME/bin` instead. Each command is installed directly in that shared bin directory; Windows `.exe` suffix is added automatically.

Add the install directory to `PATH` if it is not already there.

## Config

Config is JSON with `schema_version: 1` and a `clis` array. Each CLI has a unique `key`, display `name`, GitHub `owner` and `repo`, `binary_name`, `install_target`, optional checksum asset pattern, and a `platforms` map.

Each platform entry sets an `asset_pattern`, `archive_type` (`zip` or `tar.gz`), and `archive_binary` path or basename. Patterns support `{version}` (semver without the leading `v`), `{tag}` (release tag as published), and `*` wildcard. Pattern must match exactly one release asset. A basename for `archive_binary` matches that filename wherever it occurs in the archive; duplicate matches fail safely.

To add a CLI, add an entry copied from an existing one, set its GitHub repo, command/install names, and add patterns for each supported host key (`macos-arm64`, `macos-x64`, `linux-x86_64`, `linux-aarch64`, `linux-x86`, `windows-x64`, `windows-arm64`, `windows-x86`). Only configure release assets whose names and archive contents you have confirmed.

Use `--config /path/to/config.json` to choose a different file. The updater never creates or overwrites the user config.

## GitHub token

Set `GITHUB_TOKEN` to a GitHub token to raise API rate limits:

```sh
export GITHUB_TOKEN="..."
```

PowerShell:

```powershell
$env:GITHUB_TOKEN = "..."
```

Token is sent as a bearer token to GitHub API requests and is never printed.

## Options

- `--dry-run`: check releases and assets, show intended changes, write nothing.
- `--force`: reinstall even when installed version equals latest.
- `--only <name>`: process one config key or display name.
- `--list`: show installed and latest versions without installing.
- `--verbose`: print request, asset, checksum, and retry details to stderr.
- `--allow-root`: permit root execution on Unix.
- `--config <path>`: use alternate JSON config.

Progress is written to stderr. A summary table is written to stdout. Any CLI failure makes process exit nonzero after remaining CLIs are processed.
