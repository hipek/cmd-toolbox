mod cli;
mod project;
mod selector;
mod twitch;

use std::path::Path;
use std::process::Command;

fn main() {
    if let Err(error) = run() {
        eprintln!("Error: {error}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let options = cli::parse(std::env::args().skip(1).collect())?;
    let login = match options.login.or_else(|| std::env::var("TWITCH_LOGIN").ok()) {
        Some(login) if !login.trim().is_empty() => login.trim().to_owned(),
        _ => {
            eprint!("Twitch channel login: ");
            let mut login = String::new();
            std::io::stdin()
                .read_line(&mut login)
                .map_err(|e| format!("could not read Twitch login: {e}"))?;
            let login = login.trim().to_owned();
            if login.is_empty() {
                return Err("Twitch login cannot be empty".into());
            }
            login
        }
    };

    let videos = twitch::list_videos(
        &login,
        options.client_id.as_deref(),
        options.client_secret.as_deref(),
    )?;
    if videos.is_empty() {
        return Err(format!("no Twitch videos found for '{login}'"));
    }
    let selected = selector::select(&videos)?;
    let Some(video) = selected else {
        return Ok(());
    };

    check_dependencies()?;

    let project_path = project::create(&options.project_name)?;
    let filename = format!("{}.mp4", project::slug(&options.project_name));
    let output_path = project_path.join("02_source").join(filename);
    let status = Command::new("yt-dlp")
        .arg("--no-playlist")
        .arg("--merge-output-format")
        .arg("mp4")
        .arg("--output")
        .arg(&output_path)
        .arg(format!("https://www.twitch.tv/videos/{}", video.id))
        .status()
        .map_err(|e| {
            format!("could not run yt-dlp: {e}. Install yt-dlp and ensure it is on PATH")
        })?;
    if !status.success() {
        return Err(format!("yt-dlp exited with status {status}"));
    }

    let transcript_path = project_path.join("03_assets").join(format!(
        "{}-transcript.txt",
        project::slug(&options.project_name)
    ));
    let transcript = Command::new("wh")
        .arg("transcribe")
        .arg(&output_path)
        .arg("--raw")
        .output()
        .map_err(|e| {
            format!(
                "video downloaded to {}, but could not run wh: {e}",
                output_path.display()
            )
        })?;
    if !transcript.status.success() {
        return Err(format!(
            "video downloaded to {}, but wh transcribe failed: {}",
            output_path.display(),
            String::from_utf8_lossy(&transcript.stderr).trim()
        ));
    }
    std::fs::write(&transcript_path, transcript.stdout).map_err(|e| {
        format!(
            "video downloaded, but could not save transcript to {}: {e}",
            transcript_path.display()
        )
    })?;

    let subtitle_path = project_path.join("03_assets").join(format!(
        "{}-transcript.srt",
        project::slug(&options.project_name)
    ));
    generate_subtitles(&output_path, &subtitle_path, options.model.as_deref()).map_err(|error| {
        format!(
            "{error}; text transcript remains at {}",
            transcript_path.display()
        )
    })?;

    println!(
        "Downloaded '{}' into {}\nSaved transcript to {}\nSaved subtitles to {}",
        video.title,
        output_path.display(),
        transcript_path.display(),
        subtitle_path.display()
    );
    Ok(())
}

fn opensrt_dependency_hint(diagnostic: &str) -> Option<String> {
    if diagnostic.contains("soundfile") || diagnostic.contains("noisereduce") {
        Some(
            "opensrt is missing Python audio dependencies. Run `pipx inject opensrt soundfile noisereduce`."
                .to_owned(),
        )
    } else {
        None
    }
}

fn check_dependencies() -> Result<(), String> {
    let wh = Command::new("wh")
        .arg("--help")
        .output()
        .map_err(|e| format!("could not run wh: {e}. Install Local Whisper and ensure it is on PATH"))?;
    if !wh.status.success() {
        return Err(format!(
            "wh check failed: {}",
            String::from_utf8_lossy(&wh.stderr).trim()
        ));
    }

    let opensrt = Command::new("opensrt")
        .arg("--help")
        .output()
        .map_err(|e| {
            format!(
                "could not run opensrt: {e}. Install opensrt with pipx and ensure it is on PATH"
            )
        })?;
    if !opensrt.status.success() {
        let diagnostic = String::from_utf8_lossy(&opensrt.stderr);
        if let Some(hint) = opensrt_dependency_hint(&diagnostic) {
            return Err(format!("{hint} {}", diagnostic.trim()));
        }
        return Err(format!(
            "opensrt dependency check failed: {}",
            diagnostic.trim()
        ));
    }

    let ffmpeg = Command::new("ffmpeg")
        .arg("-version")
        .output()
        .map_err(|e| format!("could not run ffmpeg: {e}. Install with `brew install ffmpeg`"))?;
    if !ffmpeg.status.success() {
        return Err(format!(
            "ffmpeg check failed: {}",
            String::from_utf8_lossy(&ffmpeg.stderr).trim()
        ));
    }
    Ok(())
}

fn generate_subtitles(
    video_path: &Path,
    subtitle_path: &Path,
    model: Option<&str>,
) -> Result<(), String> {
    let mut command = Command::new("opensrt");
    command
        .arg("generate")
        .arg(video_path)
        .arg("--withdefaults");
    if let Some(model) = model {
        command.arg("--model").arg(model);
    }
    let status = command.status()
        .map_err(|e| {
            format!("video and text transcript created, but could not run opensrt: {e}")
        })?;
    let generated_path = video_path.with_extension("srt");
    if !status.success() {
        let _ = std::fs::remove_file(&generated_path);
        return Err(format!(
            "video and text transcript created, but opensrt exited with status {status}"
        ));
    }
    if !generated_path.is_file() {
        return Err(format!(
            "opensrt completed but did not create expected subtitle file {}",
            generated_path.display()
        ));
    }
    std::fs::rename(&generated_path, subtitle_path).map_err(|e| {
        format!(
            "opensrt created subtitles at {}, but could not move them to {}: {e}",
            generated_path.display(),
            subtitle_path.display()
        )
    })
}

#[cfg(test)]
mod tests {
    use super::opensrt_dependency_hint;

    #[test]
    fn hint_matches_missing_soundfile() {
        let diagnostic = "ModuleNotFoundError: No module named 'soundfile'";
        assert!(opensrt_dependency_hint(diagnostic).is_some());
    }

    #[test]
    fn hint_matches_missing_noisereduce() {
        let diagnostic = "ModuleNotFoundError: No module named 'noisereduce'";
        assert!(opensrt_dependency_hint(diagnostic).is_some());
    }

    #[test]
    fn hint_skips_unrelated_diagnostics() {
        let diagnostic = "Traceback: some other failure";
        assert!(opensrt_dependency_hint(diagnostic).is_none());
    }

    #[test]
    fn hint_skips_empty_diagnostics() {
        assert!(opensrt_dependency_hint("").is_none());
    }
}
