mod config;
mod conflict_check;
mod creator;
mod parser;
mod path_builder;
mod transcription;

use config::Config;
use conflict_check::check;
use creator::create;
use parser::parse;
use path_builder::build;
use std::path::Path;
use transcription::{SystemCommandRunner, check_transcription_tools, transcribe_video};

fn main() {
    let args: Vec<String> = std::env::args().collect();

    let config = Config::new();
    let project_name = match parse(&args) {
        Ok(name) => name,
        Err(e) => {
            eprintln!("{}", e);
            std::process::exit(1);
        }
    };

    let path = build(&config, &project_name.project_name);

    let video = project_name.video.as_ref().map(Path::new);
    if let Some(video) = video {
        if !video.is_file() {
            eprintln!("Error: Video file does not exist: {}", video.display());
            std::process::exit(1);
        }
        if let Err(error) = check_transcription_tools(&mut SystemCommandRunner) {
            eprintln!("Error: {}", error);
            std::process::exit(1);
        }
    }

    if let Err(e) = check(&path) {
        eprintln!("{}", e);
        std::process::exit(1);
    }

    if let Err(e) = create(&config, &path) {
        eprintln!("{}", e);
        std::process::exit(1);
    }

    println!("✓ Created project: {}", path.display());
    println!();
    println!("Subdirectories:");
    for dir in &config.default_dirs {
        println!("  {}/{}", path.display(), dir);
    }

    if let Some(video) = video {
        println!("Transcribing locally; this can take a while...");
        let source_dir = path.join("02_source");
        match transcribe_video(video, &source_dir, &mut SystemCommandRunner) {
            Ok((transcript, subtitles)) => {
                println!();
                println!("Transcription files:");
                println!("  {}", transcript.display());
                println!("  {}", subtitles.display());
            }
            Err(error) => {
                eprintln!("Error: {}", error);
                std::process::exit(1);
            }
        }
    }
}
