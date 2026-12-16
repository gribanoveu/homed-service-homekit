//! Persistent logging switch and log file cleanup for the web UI.
//!
//! The init script redirects daemon output to the log file unless the
//! `logging_off` marker exists in the HAP storage directory; the service checks
//! the same marker on startup so the logger and the shell redirection agree.

use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

const LOGGING_OFF_FILE: &str = "logging_off";

pub fn logging_off_path(storage_dir: &Path) -> PathBuf {
    storage_dir.join(LOGGING_OFF_FILE)
}

/// Logging is on unless the persistent off marker exists.
pub fn logging_enabled(storage_dir: &Path) -> bool {
    !logging_off_path(storage_dir).exists()
}

/// Persists the logging switch; enabling removes the marker, disabling creates
/// it with an `off` line (restarting the daemon applies the new redirect).
pub fn set_logging_enabled(storage_dir: &Path, enabled: bool) -> Result<()> {
    let marker = logging_off_path(storage_dir);
    if enabled {
        match fs::remove_file(&marker) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error).with_context(|| format!("removing {}", marker.display())),
        }
    } else {
        fs::create_dir_all(storage_dir)
            .with_context(|| format!("creating {}", storage_dir.display()))?;
        let mut file = OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .open(&marker)
            .with_context(|| format!("creating {}", marker.display()))?;
        file.write_all(b"off\n")
            .with_context(|| format!("writing {}", marker.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&marker, fs::Permissions::from_mode(0o600))
                .with_context(|| format!("chmod 600 {}", marker.display()))?;
        }
        Ok(())
    }
}

/// Truncates the active log file (the daemon keeps writing to the same inode
/// with O_APPEND) and removes rotated siblings named `<logfile>.*`. Returns the
/// number of files truncated/removed.
pub fn clear_logs(log_file: &Path) -> Result<usize> {
    let mut cleared = 0;
    match OpenOptions::new().write(true).truncate(true).open(log_file) {
        Ok(_) => cleared += 1,
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => {
            return Err(error).with_context(|| format!("truncating {}", log_file.display()))
        }
    }
    let Some(directory) = log_file.parent() else {
        return Ok(cleared);
    };
    let Some(file_name) = log_file.file_name().and_then(|name| name.to_str()) else {
        return Ok(cleared);
    };
    let prefix = format!("{file_name}.");
    let entries = match fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(cleared),
        Err(error) => {
            return Err(error).with_context(|| format!("reading {}", directory.display()))
        }
    };
    for entry in entries {
        let entry = entry.with_context(|| format!("reading {}", directory.display()))?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if name.starts_with(&prefix) && entry.path().is_file() {
            fs::remove_file(entry.path())
                .with_context(|| format!("removing {}", entry.path().display()))?;
            cleared += 1;
        }
    }
    Ok(cleared)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "homed-homekit-logging-{}-{name}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    #[test]
    fn logging_marker_toggles_enabled_state() {
        let storage = temp_path("marker");
        assert!(logging_enabled(&storage));
        set_logging_enabled(&storage, false).expect("disable");
        assert!(!logging_enabled(&storage));
        let marker = logging_off_path(&storage);
        assert_eq!(fs::read_to_string(&marker).expect("marker"), "off\n");
        set_logging_enabled(&storage, false).expect("disable again");
        assert!(!logging_enabled(&storage));
        set_logging_enabled(&storage, true).expect("enable");
        assert!(logging_enabled(&storage));
        assert!(!marker.exists());
        set_logging_enabled(&storage, true).expect("enable again");
        let _ = fs::remove_dir_all(&storage);
    }

    #[test]
    fn clear_logs_truncates_current_and_removes_rotated_files() {
        let dir = temp_path("clear");
        let log = dir.join("homed-homekit.log");
        fs::write(&log, "current log\n").expect("log");
        fs::write(dir.join("homed-homekit.log.1"), "rotated\n").expect("rotated");
        fs::write(dir.join("homed-homekit.log.before-liveness"), "old\n").expect("old");
        fs::write(dir.join("other.log.1"), "keep\n").expect("other");

        let cleared = clear_logs(&log).expect("clear");
        assert_eq!(cleared, 3);
        assert_eq!(fs::metadata(&log).expect("log exists").len(), 0);
        assert!(!dir.join("homed-homekit.log.1").exists());
        assert!(!dir.join("homed-homekit.log.before-liveness").exists());
        assert!(dir.join("other.log.1").exists());
        let _ = fs::remove_dir_all(&dir);
    }
}
