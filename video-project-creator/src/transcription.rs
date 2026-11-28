use std::{
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
    process::Command,
};

pub struct CommandOutput {
    pub success: bool,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

pub trait CommandRunner {
    fn run(&mut self, program: &str, args: &[OsString]) -> Result<CommandOutput, String>;
}

pub struct SystemCommandRunner;

struct TemporaryAudio(PathBuf);

impl Drop for TemporaryAudio {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

impl CommandRunner for SystemCommandRunner {
    fn run(&mut self, program: &str, args: &[OsString]) -> Result<CommandOutput, String> {
        let output = Command::new(program)
            .args(args)
            .output()
            .map_err(|error| format!("Could not run '{}': {}", program, error))?;

        Ok(CommandOutput {
            success: output.status.success(),
            stdout: output.stdout,
            stderr: output.stderr,
        })
    }
}

pub fn check_transcription_tools(runner: &mut impl CommandRunner) -> Result<(), String> {
    require_success(runner, "opensrt", &["--help"], "opensrt check")?;
    require_success(runner, "ffmpeg", &["-version"], "ffmpeg check")?;
    let status = runner
        .run("wh", &[OsString::from("status")])
        .map_err(|error| format!("Local Whisper check failed: {}", error))?;
    if !status.success {
        return Err(command_error("Local Whisper status", &status.stderr));
    }
    if !String::from_utf8_lossy(&status.stdout).contains("Running") {
        return Err("Local Whisper service is stopped. Start it with: wh start".into());
    }
    Ok(())
}

pub fn transcribe_video(
    input_video: &Path,
    source_dir: &Path,
    runner: &mut impl CommandRunner,
) -> Result<(PathBuf, PathBuf), String> {
    if !input_video.is_file() {
        return Err(format!(
            "Video file does not exist: {}",
            input_video.display()
        ));
    }

    let filename = input_video
        .file_name()
        .ok_or_else(|| format!("Video path has no filename: {}", input_video.display()))?;
    let destination_video = source_dir.join(filename);
    let transcript_path = destination_video.with_extension("txt");
    let subtitle_path = destination_video.with_extension("srt");

    fs::copy(input_video, &destination_video).map_err(|error| {
        format!(
            "Could not copy video to '{}': {}",
            destination_video.display(),
            error
        )
    })?;

    let audio_path = destination_video.with_file_name(format!(
        ".{}.whisper.wav",
        destination_video
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or("source")
    ));
    let _temporary_audio = TemporaryAudio(audio_path.clone());
    let audio_output = runner
        .run(
            "ffmpeg",
            &[
                OsString::from("-y"),
                OsString::from("-i"),
                destination_video.as_os_str().to_owned(),
                OsString::from("-vn"),
                OsString::from("-ac"),
                OsString::from("1"),
                OsString::from("-ar"),
                OsString::from("16000"),
                OsString::from("-c:a"),
                OsString::from("pcm_s16le"),
                audio_path.as_os_str().to_owned(),
            ],
        )
        .map_err(|error| format!("Could not extract audio for Local Whisper: {}", error))?;
    if !audio_output.success {
        return Err(command_error(
            "Audio extraction for Local Whisper",
            &audio_output.stderr,
        ));
    }

    let text_output = runner
        .run(
            "wh",
            &[
                OsString::from("transcribe"),
                audio_path.as_os_str().to_owned(),
                OsString::from("--raw"),
            ],
        )
        .map_err(|error| format!("Local Whisper failed: {}", error))?;
    if !text_output.success {
        return Err(command_error(
            "Local Whisper transcription",
            &text_output.stderr,
        ));
    }

    let subtitle_output = runner
        .run(
            "opensrt",
            &[
                OsString::from("generate"),
                destination_video.as_os_str().to_owned(),
                OsString::from("--withdefaults"),
            ],
        )
        .map_err(|error| format!("opensrt failed: {}", error))?;
    if !subtitle_output.success {
        let _ = fs::remove_file(&subtitle_path);
        return Err(command_error(
            "opensrt subtitle generation",
            &subtitle_output.stderr,
        ));
    }
    if !subtitle_path.is_file() {
        return Err(format!(
            "opensrt completed but did not create expected subtitle file: {}",
            subtitle_path.display()
        ));
    }

    let transcript = String::from_utf8_lossy(&text_output.stdout);
    let transcript = transcript.trim();
    if transcript.is_empty() {
        let _ = fs::remove_file(&subtitle_path);
        return Err("Local Whisper returned an empty transcript; no text file written.".into());
    }
    fs::write(&transcript_path, format!("{transcript}\n")).map_err(|error| {
        let _ = fs::remove_file(&subtitle_path);
        format!(
            "Could not write transcript '{}': {}",
            transcript_path.display(),
            error
        )
    })?;

    Ok((transcript_path, subtitle_path))
}

fn require_success(
    runner: &mut impl CommandRunner,
    program: &str,
    args: &[&str],
    label: &str,
) -> Result<(), String> {
    let args = args.iter().map(OsString::from).collect::<Vec<_>>();
    let output = runner
        .run(program, &args)
        .map_err(|error| format!("{} failed: {}", label, error))?;
    if output.success {
        return Ok(());
    }

    let diagnostic = String::from_utf8_lossy(&output.stderr).trim().to_owned();
    if program == "opensrt"
        && (diagnostic.contains("soundfile") || diagnostic.contains("noisereduce"))
    {
        return Err(format!(
            "opensrt is missing Python audio dependencies. Repair its pipx environment with: pipx inject opensrt soundfile noisereduce. {}",
            diagnostic
        ));
    }
    Err(command_error(label, &output.stderr))
}

fn command_error(label: &str, stderr: &[u8]) -> String {
    let diagnostic = String::from_utf8_lossy(stderr).trim().to_owned();
    if diagnostic.is_empty() {
        format!("{} failed.", label)
    } else {
        format!("{} failed: {}", label, diagnostic)
    }
}

#[cfg(test)]
mod tests {
    use super::{CommandOutput, CommandRunner, check_transcription_tools, transcribe_video};
    use std::{
        ffi::OsString,
        fs,
        path::{Path, PathBuf},
        time::{SystemTime, UNIX_EPOCH},
    };

    #[derive(Default)]
    struct MockRunner {
        calls: Vec<(String, Vec<OsString>)>,
        fail_program: Option<String>,
        create_srt: bool,
        whisper_stopped: bool,
    }

    impl CommandRunner for MockRunner {
        fn run(&mut self, program: &str, args: &[OsString]) -> Result<CommandOutput, String> {
            self.calls.push((program.to_owned(), args.to_vec()));
            if self.fail_program.as_deref() == Some(program) {
                if program == "opensrt"
                    && args.first().is_some_and(|arg| arg == "generate")
                    && self.create_srt
                {
                    let video = PathBuf::from(&args[1]);
                    fs::write(video.with_extension("srt"), "incomplete").unwrap();
                }
                return Ok(CommandOutput {
                    success: false,
                    stdout: Vec::new(),
                    stderr: if program == "opensrt"
                        && args.first().is_some_and(|arg| arg == "--help")
                    {
                        b"ModuleNotFoundError: No module named 'soundfile'".to_vec()
                    } else {
                        b"mock command error".to_vec()
                    },
                });
            }
            if program == "ffmpeg" && args.first().is_some_and(|arg| arg == "-y") {
                fs::write(PathBuf::from(&args[args.len() - 1]), b"mock audio").unwrap();
            }
            if program == "opensrt"
                && args.first().is_some_and(|arg| arg == "generate")
                && self.create_srt
            {
                let video = PathBuf::from(&args[1]);
                fs::write(
                    video.with_extension("srt"),
                    "1\n00:00:00,000 --> 00:00:01,000\nHello\n",
                )
                .unwrap();
            }
            Ok(CommandOutput {
                success: true,
                stdout: if program == "wh" && args.first().is_some_and(|arg| arg == "status") {
                    if self.whisper_stopped {
                        b"Stopped".to_vec()
                    } else {
                        b"Running pid 42".to_vec()
                    }
                } else if program == "wh" {
                    b"Hello world".to_vec()
                } else {
                    Vec::new()
                },
                stderr: Vec::new(),
            })
        }
    }

    fn test_dir() -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("cvp-transcribe-{}-{nonce}", std::process::id()))
    }

    fn setup() -> (PathBuf, PathBuf, PathBuf) {
        let root = test_dir();
        let input = root.join("input video.mp4");
        let source_dir = root.join("02_source");
        fs::create_dir_all(&source_dir).unwrap();
        fs::write(&input, b"mock video").unwrap();
        (root, input, source_dir)
    }

    #[test]
    fn writes_plain_transcript_and_timestamped_srt() {
        let (root, input, source_dir) = setup();
        let mut runner = MockRunner {
            create_srt: true,
            ..Default::default()
        };
        check_transcription_tools(&mut runner).unwrap();

        let (txt, srt) = transcribe_video(&input, &source_dir, &mut runner).unwrap();

        assert_eq!(txt.file_name().unwrap(), "input video.txt");
        assert_eq!(srt.file_name().unwrap(), "input video.srt");
        assert_eq!(fs::read_to_string(txt).unwrap(), "Hello world\n");
        assert!(
            fs::read_to_string(srt)
                .unwrap()
                .contains("00:00:00,000 -->")
        );
        assert!(source_dir.join("input video.mp4").is_file());
        assert_eq!(runner.calls[4].0, "wh");
        assert_eq!(runner.calls[4].1[2], "--raw");
        assert!(
            runner.calls[4].1[1]
                .to_string_lossy()
                .ends_with(".whisper.wav")
        );
        assert_eq!(runner.calls[5].0, "opensrt");
        assert_eq!(runner.calls[5].1[2], "--withdefaults");
        assert!(!source_dir.join(".input video.whisper.wav").exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn reports_missing_soundfile_and_noisereduce_fix() {
        let (root, _, _) = setup();
        let mut runner = MockRunner {
            fail_program: Some("opensrt".into()),
            ..Default::default()
        };
        let error = check_transcription_tools(&mut runner).unwrap_err();
        assert!(error.contains("pipx inject opensrt soundfile noisereduce"));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn reports_when_local_whisper_service_is_stopped() {
        let mut runner = MockRunner {
            whisper_stopped: true,
            ..Default::default()
        };
        let error = check_transcription_tools(&mut runner).unwrap_err();
        assert!(error.contains("Start it with: wh start"));
    }

    #[test]
    fn does_not_write_text_when_whisper_fails() {
        let (root, input, source_dir) = setup();
        let mut runner = MockRunner {
            fail_program: Some("wh".into()),
            ..Default::default()
        };
        let error = transcribe_video(&input, &source_dir, &mut runner).unwrap_err();
        assert!(error.contains("Local Whisper transcription failed"));
        assert!(!source_dir.join("input video.txt").exists());
        assert!(!source_dir.join("input video.srt").exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn removes_partial_subtitles_when_opensrt_fails() {
        let (root, input, source_dir) = setup();
        let mut runner = MockRunner {
            fail_program: Some("opensrt".into()),
            create_srt: true,
            ..Default::default()
        };
        let error = transcribe_video(&input, &source_dir, &mut runner).unwrap_err();
        assert!(error.contains("opensrt subtitle generation failed"));
        assert!(!source_dir.join("input video.txt").exists());
        assert!(!source_dir.join("input video.srt").exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn rejects_nonexistent_video() {
        let root = test_dir();
        let mut runner = MockRunner::default();
        let error =
            transcribe_video(Path::new("/missing/video.mp4"), &root, &mut runner).unwrap_err();
        assert!(error.contains("Video file does not exist"));
        assert!(runner.calls.is_empty());
    }
}
