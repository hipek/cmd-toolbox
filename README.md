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

# not implemented yet

```bash
pipx install youtube-cli-uploader
```
