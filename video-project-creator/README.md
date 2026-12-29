# video-project-creator (cvp)

Creates timestamped project directories under `~/MyVideos` with a standard set of subdirectories.

## Install

```sh
make install    # builds and installs ~/bin/cvp
```

## Usage

```sh
cvp "my project name"
```

The project name is sanitized: spaces become hyphens, only ASCII alphanumerics/hyphens/underscores are kept, leading/trailing hyphens are trimmed, and the result is lowercased.

### Directory structure

Each new project is placed at `~/MyVideos/<YYYY-MM>-<sanitized-name>/` and contains:

```
2026-10-my-cool-project/
├── 01_project/
├── 02_source/
├── 03_assets/
├── 04_music_sfx/
└── 05_export/
```

## Output

Prints the created project path (used by `tvd`, which reads the `✓ Created project: <path>` line) followed by the list of subdirectories.

## Notes

The base directory is `$HOME/MyVideos`; `HOME` is the only knob — unset `HOME` resolves to `/MyVideos`.
