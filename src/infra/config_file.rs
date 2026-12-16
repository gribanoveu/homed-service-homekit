use std::fs;
use std::path::Path;

use anyhow::{Context, Result};

use crate::domain::config::Config;

/// Reads, parses and validates the TOML config file.
pub fn load(path: &Path) -> Result<Config> {
    let text =
        fs::read_to_string(path).with_context(|| format!("reading config {}", path.display()))?;
    let config: Config =
        toml::from_str(&text).with_context(|| format!("parsing config {}", path.display()))?;
    config
        .validate()
        .with_context(|| format!("validating config {}", path.display()))?;
    Ok(config)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_config_path(label: &str) -> std::path::PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        std::env::temp_dir().join(format!(
            "homed-homekit-{label}-{}-{nanos}.toml",
            std::process::id()
        ))
    }

    #[test]
    fn loads_and_validates_example_config() {
        let path = temp_config_path("example");
        fs::write(&path, include_str!("../../config.example.toml")).expect("write temp config");
        let loaded = load(&path);
        let _ = fs::remove_file(&path);
        let config = loaded.expect("example config loads");
        assert_eq!(config.devices.len(), 2);
    }

    #[test]
    fn reports_missing_and_invalid_files() {
        let missing = load(Path::new("/nonexistent/homed-homekit/config.toml"))
            .expect_err("missing file must fail");
        assert!(missing.to_string().contains("reading config"), "{missing}");

        let path = temp_config_path("invalid");
        fs::write(
            &path,
            "[hap]\nname = \"\"\npin = \"1\"\nstorage_dir = \"\"\n",
        )
        .expect("write temp config");
        let loaded = load(&path);
        let _ = fs::remove_file(&path);
        let error = loaded.expect_err("invalid config must fail");
        let text = format!("{error:#}");
        assert!(text.contains("validating config"), "{text}");
    }
}
