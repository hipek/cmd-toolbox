#[derive(Debug)]
pub struct ProjectName {
    #[allow(dead_code)]
    pub raw: String,
    pub sanitized: String,
}

#[derive(Debug)]
pub struct CliOptions {
    pub project_name: ProjectName,
    pub video: Option<String>,
    pub transcribe: bool,
}

pub fn parse(args: &[String]) -> Result<CliOptions, String> {
    let mut args = args.iter().skip(1);

    if args
        .clone()
        .next()
        .is_some_and(|a| a == "-h" || a == "--help")
    {
        print_help();
        std::process::exit(0);
    }

    let mut name = None;
    let mut video = None;
    let mut transcribe = false;

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--video" => {
                let path = args.next().ok_or("Error: --video requires a file path.")?;
                if path.starts_with('-') {
                    return Err("Error: --video requires a file path.".into());
                }
                video = Some(path.clone());
            }
            "--transcribe" => transcribe = true,
            _ if arg.starts_with('-') => {
                return Err(format!("Error: Unknown option '{}'.", arg));
            }
            _ if name.is_none() => name = Some(arg),
            _ => return Err(format!("Error: Unexpected argument '{}'.", arg)),
        }
    }

    let name = name.ok_or("Error: Missing project name.\n\nUsage: cvp <project-name>")?;

    let sanitized = sanitize(&name);
    if sanitized.is_empty() {
        return Err("Error: Project name is empty after sanitization.".into());
    }

    if transcribe && video.is_none() {
        return Err("Error: --transcribe requires --video <path>.".into());
    }
    if video.is_some() && !transcribe {
        return Err("Error: --video requires --transcribe.".into());
    }

    Ok(CliOptions {
        project_name: ProjectName {
            raw: name.clone(),
            sanitized,
        },
        video,
        transcribe,
    })
}

fn sanitize(input: &str) -> String {
    input
        .replace(' ', "-")
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect::<String>()
        .to_lowercase()
        .trim_matches(|c| c == '-')
        .to_string()
}

fn print_help() {
    println!("Usage: cvp <project-name> [--video <path> --transcribe]");
    println!();
    println!("Creates a new timestamped project directory under ~/MyVideos.");
    println!("e.g. ~/MyVideos/2026-10-my-cool-project/");
    println!();
    println!("Subdirectories created:");
    println!("  01_project");
    println!("  02_source");
    println!("  03_assets");
    println!("  04_music_sfx");
    println!("  05_export");
    println!();
    println!(
        "With --video and --transcribe, copies video to 02_source and generates .txt and .srt transcripts."
    );
}

#[cfg(test)]
mod tests {
    use super::parse;

    fn args(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_owned()).collect()
    }

    #[test]
    fn parses_and_sanitizes_project_name() {
        let parsed = parse(&args(&["cvp", "My Stream: Day 1!"])).unwrap();
        assert_eq!(parsed.project_name.raw, "My Stream: Day 1!");
        assert_eq!(parsed.project_name.sanitized, "my-stream-day-1");
        assert!(!parsed.transcribe);
        assert!(parsed.video.is_none());
    }

    #[test]
    fn parses_transcription_options() {
        let parsed = parse(&args(&[
            "cvp",
            "My Stream",
            "--video",
            "stream.mp4",
            "--transcribe",
        ]))
        .unwrap();
        assert_eq!(parsed.video.as_deref(), Some("stream.mp4"));
        assert!(parsed.transcribe);
    }

    #[test]
    fn rejects_missing_project_name() {
        assert!(
            parse(&args(&["cvp"]))
                .unwrap_err()
                .contains("Missing project name")
        );
    }

    #[test]
    fn rejects_name_empty_after_sanitization() {
        assert!(
            parse(&args(&["cvp", "!!!"]))
                .unwrap_err()
                .contains("empty after sanitization")
        );
    }

    #[test]
    fn requires_video_when_transcription_requested() {
        assert!(
            parse(&args(&["cvp", "stream", "--transcribe"]))
                .unwrap_err()
                .contains("requires --video")
        );
    }

    #[test]
    fn requires_transcription_when_video_provided() {
        assert!(
            parse(&args(&["cvp", "stream", "--video", "stream.mp4"]))
                .unwrap_err()
                .contains("requires --transcribe")
        );
    }
}
