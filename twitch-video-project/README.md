# twitch-video-project (tvd)

Selects a Twitch VOD, downloads it into a new `cvp` video project, and creates `.txt` and `.srt` transcripts.

## Install

```sh
make install    # builds and installs ~/bin/tvd
```

## Usage

```sh
tvd <project-name> [options]
```

### Options

| Option | Description |
|--------|-------------|
| `--login <name>` | Twitch channel login (or `TWITCH_LOGIN` env var; prompted if unset) |
| `--client-id <id>` | Twitch client ID (or `TWITCH_CLIENT_ID`) |
| `--client-secret <secret>` | Twitch client secret (or `TWITCH_CLIENT_SECRET`) |
| `--model <size>` | Whisper model for subtitles: `tiny`, `base`, `small`, `medium`, `large` (default: `base`) |

### Example

```sh
tvd "stream edit" --login themidpackstruggle
tvd "stream edit" --client-id ID --client-secret SECRET
```

## Requirements

Uses `cvp` to create the project directory (it reads the `✓ Created project: <path>` line from its output), and requires `yt-dlp`, `wh` (Local Whisper), `opensrt`, and `ffmpeg` on PATH.

Install the external tools on macOS:

```bash
brew install ffmpeg pipx yt-dlp
pipx ensurepath
brew tap gabrimatic/local-whisper
brew install gabrimatic/local-whisper/local-whisper
wh setup
pipx install opensrt
pipx inject opensrt soundfile noisereduce
```

`opensrt` imports `soundfile` and `noisereduce`, which are not declared as package dependencies, so the inject step is required. Start Local Whisper before running `tvd` with `wh start`.

## Output

- Video saved as `02_source/<project-name>.mp4`
- Plain transcript saved as `03_assets/<project-name>-transcript.txt`
- Subtitles saved as `03_assets/<project-name>-transcript.srt`

`<project-name>` is the sanitized name, which may differ from the argument you passed.
