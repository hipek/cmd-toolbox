# cmd-toolbox

Collection of command-line utilities.

## Projects

- [**video-project-creator** (`cvp`)](video-project-creator/README.md) — Creates standardized video editing project folders with consistent structure, date tagging, and conflict prevention.
- [**twitch-video-project** (`tvd`)](twitch-video-project/README.md) — Selects a Twitch VOD and downloads it into a new `cvp` video project, with `.txt` and `.srt` transcripts.
- [**artcraft-cli-updater**](artcraft-cli-updater/README.md) — Updates configured ArtCraft CLI binaries from GitHub Releases.

## Install

All three projects build with Cargo and install into `~/bin`:

```sh
make build     # build every project
make install   # build, then install cvp, tvd, artcraft-cli-updater into ~/bin
make test
make clean
```

Make sure `~/bin` is on your `PATH`.

## macOS prerequisites

`tvd` depends on external tools (Local Whisper, `opensrt`, `yt-dlp`, `ffmpeg`). See the setup block in [twitch-video-project/README.md](twitch-video-project/README.md).

## Linux / mint / debian compilation / run error

if you see error:

`error while loading shared libraries: libssl.so.4: cannot open shared object file: No such file or directory`

export openssl vars and build it again


```bash
export OPENSSL_NO_VENDOR=1
export OPENSSL_LIB_DIR=/usr/lib/x86_64-linux-gnu
export OPENSSL_INCLUDE_DIR=/usr/include

```
