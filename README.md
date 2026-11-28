# cmd-toolbox

Collection of command-line utilities.

## Projects

- **video-project-creator** — Creates standardized video editing project folders with consistent structure, date tagging, and conflict prevention.
- **tvd** — Selects a Twitch VOD and downloads it into a new `cvp` video project.

## Transcription dependencies (macOS)

`cvp` can use Local Whisper (`wh`) for a plain `.txt` transcript and `opensrt` for timestamped `.srt` subtitles. Install tools in a fresh macOS environment:

```bash
brew install ffmpeg pipx
pipx ensurepath
brew tap gabrimatic/local-whisper
brew install gabrimatic/local-whisper/local-whisper
wh setup
pipx install opensrt
pipx inject opensrt soundfile noisereduce
```

Open a new terminal after `pipx ensurepath` if needed. Start Local Whisper before transcription with `wh start`. `opensrt` depends on `ffmpeg`; its audio-processing module also imports `soundfile` and `noisereduce`, which are not declared in the published package dependencies, so inject them into its isolated pipx environment as shown above.

Create a project and generate both transcripts with:

```bash
cvp "Project name" --video /path/to/video.mp4 --transcribe
```

The source video and matching `.txt` / `.srt` files go into the project's `02_source` folder. Folder-only creation remains `cvp "Project name"`.

Check installation with:

```bash
wh version
opensrt --help
ffmpeg -version
```

References: [Local Whisper installation](https://github.com/gabrimatic/local-whisper), [opensrt](https://pypi.org/project/opensrt/), [SoundFile](https://pypi.org/project/soundfile/).
