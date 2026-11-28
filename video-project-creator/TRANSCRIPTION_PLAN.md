# Transcription Plan

## Goal

Add optional transcription to `cvp` project creation, producing two artifacts from one source video:

- Plain transcript from Local Whisper (`wh`), saved as `.txt`.
- Timestamped subtitles from `opensrt`, saved as `.srt`.

## Installed tool behavior checked

- `wh` is Local Whisper 1.11.2. `wh transcribe <file> [--raw]` sends the file to its running local service and prints recognized text to stdout. It does not produce subtitle timestamps. This requires the Local Whisper service to be running.
- `opensrt generate <video_path>` extracts audio, runs Whisper, and writes a sibling `.srt` with timestamped cues. Defaults prompt for subtitle font and color; `--withdefaults` avoids prompts. Supports model, language, VAD, denoise, and gap options.
- The installed `opensrt` was missing `soundfile` and `noisereduce`; startup now checks dependencies and prints the pipx repair command if either import is missing.

## Implemented user flow

`cvp <project-name>` remains folder-only. Add both `--video <path>` and `--transcribe` to request transcription:

```text
cvp <project-name> --video <path> --transcribe
```

1. Validate input video, `opensrt`, and `ffmpeg` before creating the project.
2. Create the usual project folders and copy source video into `02_source`.
3. Use `ffmpeg` to extract a temporary mono 16 kHz WAV from the video, run `wh transcribe <temporary-wav> --raw`, then capture stdout as `<video-basename>.txt` and remove the temporary audio.
4. Run `opensrt generate <project>/02_source/<video> --withdefaults` to create `<video-basename>.srt` beside the media.
5. Report both generated file paths. Pass arguments without a shell and show command errors to the user.

## Implementation steps

1. Added optional `--video <path> --transcribe` CLI flags; retained folder-only mode.
2. Added safe subprocess calls for Local Whisper and `opensrt`, with dependency checks and actionable errors.
3. Copy input video into `02_source`; write `.txt` and `.srt` beside it using matching basenames.
4. Added mocked tests for command arguments, generated outputs, missing dependencies, failures, and invalid paths.
5. Documented install steps, Local Whisper startup, and dependency repair in the root README.

## Decisions made

- Transcription is opt-in with `--video <path> --transcribe`.
- `cvp` copies provided media into `02_source`.
- Text and subtitle files are placed next to copied media in `02_source`.
- Fresh macOS installs inject missing `soundfile` and `noisereduce` dependencies into the pipx environment.
