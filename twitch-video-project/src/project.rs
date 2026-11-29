use std::path::{Path, PathBuf};
use std::process::Command;

pub fn create(name: &str) -> Result<PathBuf, String> {
    let output = Command::new("cvp")
        .arg(name)
        .output()
        .map_err(|e| format!("could not run cvp: {e}. Install cvp and ensure it is on PATH"))?;
    if !output.status.success() {
        return Err(format!(
            "cvp failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let path = stdout
        .lines()
        .find_map(|line| line.strip_prefix("✓ Created project: "))
        .ok_or_else(|| format!("could not read project path from cvp output:\n{stdout}"))?;
    let path = PathBuf::from(path.trim());
    validate_project_path(&path)?;
    Ok(path)
}

pub fn validate_project_path(path: &Path) -> Result<(), String> {
    for dir in ["02_source", "03_assets"] {
        if !path.join(dir).is_dir() {
            return Err(format!(
                "cvp created project without expected {dir} directory: {}",
                path.display()
            ));
        }
    }
    Ok(())
}

pub fn slug(input: &str) -> String {
    let mut result = String::new();
    let mut dash = false;
    for ch in input.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            result.push(ch.to_ascii_lowercase());
            dash = false;
        } else if !result.is_empty() && !dash {
            result.push('-');
            dash = true;
        }
    }
    result.trim_matches('-').to_owned()
}

#[cfg(test)]
mod tests {
    use super::{slug, temp_dir, validate_project_path};

    #[test]
    fn slug_lowercases_and_replaces_separators() {
        assert_eq!(slug("My Stream: Day 1!"), "my-stream-day-1");
    }

    #[test]
    fn slug_preserves_underscores() {
        assert_eq!(slug("Project_Name"), "project_name");
    }

    #[test]
    fn slug_discards_non_ascii_characters() {
        assert_eq!(slug("Tęst video"), "t-st-video");
    }

    #[test]
    fn slug_returns_empty_for_non_slug_characters() {
        assert_eq!(slug("!!!"), "");
    }

    #[test]
    fn validate_accepts_project_with_all_directories() {
        let dir = temp_dir("valid");
        std::fs::create_dir_all(dir.join("02_source")).unwrap();
        std::fs::create_dir_all(dir.join("03_assets")).unwrap();

        assert!(validate_project_path(&dir).is_ok());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn validate_rejects_project_missing_assets_directory() {
        let dir = temp_dir("no-assets");
        std::fs::create_dir_all(dir.join("02_source")).unwrap();

        let error = validate_project_path(&dir).unwrap_err();
        assert!(error.contains("03_assets"), "unexpected error: {error}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn validate_rejects_project_missing_source_directory() {
        let dir = temp_dir("no-source");
        std::fs::create_dir_all(dir.join("03_assets")).unwrap();

        let error = validate_project_path(&dir).unwrap_err();
        assert!(error.contains("02_source"), "unexpected error: {error}");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

#[cfg(test)]
fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("tvd-test-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}
