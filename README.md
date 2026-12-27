# cmd-toolbox

Collection of command-line utilities.

## Projects

- **video-project-creator** — Creates standardized video editing project folders with consistent structure, date tagging, and conflict prevention.
- **tvd** — Selects a Twitch VOD and downloads it into a new `cvp` video project.
- **artcraft-cli-updater** — Updates configured ArtCraft CLI binaries from GitHub Releases. See [artcraft-cli-updater/README.md](artcraft-cli-updater/README.md).

## Twitch VOD transcripts (macOS)

`tvd` saves a plain `.txt` transcript with Local Whisper (`wh`) and timestamped `.srt` subtitles with `opensrt`. Pass `--model tiny|base|small|medium|large` to choose the Whisper model used for subtitles (default `base`). Install the required tools in a fresh environment:

```bash
brew install ffmpeg pipx yt-dlp
pipx ensurepath
brew tap gabrimatic/local-whisper
brew install gabrimatic/local-whisper/local-whisper
wh setup
pipx install opensrt
pipx inject opensrt soundfile noisereduce
```

Start Local Whisper before running `tvd` with `wh start`. `opensrt` imports `soundfile` and `noisereduce`, which are not declared as package dependencies, so install them into its pipx environment with the inject command above. `tvd` writes both transcript files to the project's `03_assets` folder.

## Youtube uploading functionality (macOS)

Uses the `youtube-cli-uploader` pipx package (`youtube-upload`, `youtube-authorize`, `youtube-delete`). Configuration is file-based — no env vars needed.

Install:

```bash
pipx install youtube-cli-uploader
```

One-time setup (Google Cloud Console):

1. Enable **YouTube Data API v3**.
2. Create an OAuth consent screen (External is fine, add yourself as test user).
3. Create an **OAuth Client ID** of type **Desktop app** and download it as `client_secret.json`.
4. Save it to `~/.config/youtube-api-uploader/client_secret.json`, then authorize (opens a browser on `localhost:8765`):

```bash
youtube-authorize
```

This creates `~/.config/youtube-api-uploader/token.json` (chmod 600) and prints your channel ID. Scopes: `youtube.upload` + `youtube.force-ssl`. If the refresh token is ever revoked, just re-run `youtube-authorize`.

Upload (token auto-refreshes on each run):

```bash
youtube-upload VIDEO.mp4 \
  --title "My title" \
  --description-file desc.txt \
  --tag "tag1" --tag "tag2" \
  --thumbnail thumb.jpg \
  --captions subs.srt \
  --privacy private
```

Defaults: `--category 28` (Science & Tech), `--language en`, `--privacy private`. Uploads are resumable — state is kept in `<video>.youtube-upload.json`, so re-running continues an interrupted upload.

## Linux / mint / debian compilation / run error

if you see error:

`error while loading shared libraries: libssl.so.4: cannot open shared object file: No such file or directory`

export openssl vars and build it again


```bash
export OPENSSL_NO_VENDOR=1
export OPENSSL_LIB_DIR=/usr/lib/x86_64-linux-gnu
export OPENSSL_INCLUDE_DIR=/usr/include

```
