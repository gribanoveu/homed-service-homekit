//! Persistent per-endpoint HomeKit name overrides edited in homed-web.
//!
//! Stored in `<storage_dir>/device_names.json` as a flat `{"endpoint": "Name"}`
//! map; applied over the resolved device list before HAP accessories are built.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use anyhow::{Context, Result};

use crate::domain::config::DeviceConfig;
use crate::domain::endpoint::Endpoint;
use crate::domain::name::normalize_homekit_name;

const FILE_NAME: &str = "device_names.json";

/// Loads stored names, skipping malformed entries with a warning so a bad
/// cosmetic override never prevents the service from starting.
pub fn load(storage_dir: &Path) -> Result<HashMap<Endpoint, String>> {
    let path = storage_dir.join(FILE_NAME);
    if !path.exists() {
        return Ok(HashMap::new());
    }
    let raw = std::fs::read_to_string(&path)
        .with_context(|| format!("reading device names {}", path.display()))?;
    let stored: BTreeMap<String, String> = match serde_json::from_str(&raw) {
        Ok(stored) => stored,
        Err(error) => {
            log::warn!("ignoring invalid device names {}: {error}", path.display());
            return Ok(HashMap::new());
        }
    };
    let mut names = HashMap::new();
    for (raw_endpoint, raw_name) in stored {
        let endpoint = match Endpoint::parse(&raw_endpoint) {
            Ok(endpoint) => endpoint,
            Err(error) => {
                log::warn!(
                    "ignoring invalid endpoint '{raw_endpoint}' in {}: {error}",
                    path.display()
                );
                continue;
            }
        };
        match normalize_homekit_name(&raw_name) {
            Ok(name) => {
                names.insert(endpoint, name);
            }
            Err(error) => {
                log::warn!(
                    "ignoring invalid stored name for {raw_endpoint} in {}: {error}",
                    path.display()
                );
            }
        }
    }
    Ok(names)
}

/// Applies stored names over the resolved device list (web rename wins over
/// config/discovery names for the same endpoint).
pub fn apply(devices: &mut [DeviceConfig], names: &HashMap<Endpoint, String>) {
    for device in devices {
        if let Some(name) = names.get(&device.endpoint) {
            device.name = name.clone();
        }
    }
}

/// Validates and persists a new name for one endpoint, preserving other entries.
pub fn save_name(storage_dir: &Path, endpoint: &Endpoint, raw_name: &str) -> Result<String> {
    let name = normalize_homekit_name(raw_name)?;
    let path = storage_dir.join(FILE_NAME);
    let mut stored: BTreeMap<String, String> = if path.exists() {
        let raw = std::fs::read_to_string(&path)
            .with_context(|| format!("reading device names {}", path.display()))?;
        serde_json::from_str(&raw)
            .with_context(|| format!("parsing device names {}", path.display()))?
    } else {
        BTreeMap::new()
    };
    stored.insert(endpoint.to_string(), name.clone());
    let temporary = path.with_extension("json.tmp");
    let raw = serde_json::to_vec_pretty(&stored).context("serializing device names")?;
    std::fs::write(&temporary, raw)
        .with_context(|| format!("writing device names {}", temporary.display()))?;
    std::fs::rename(&temporary, &path)
        .with_context(|| format!("saving device names {}", path.display()))?;
    Ok(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::config::DeviceKind;

    fn device(endpoint: &str, name: &str) -> DeviceConfig {
        DeviceConfig {
            name: name.to_string(),
            endpoint: Endpoint::parse(endpoint).expect("valid endpoint"),
            kind: DeviceKind::Switch,
            brightness: None,
            color: None,
            color_temperature: None,
            switch_kind: None,
            sensors: Vec::new(),
            battery: None,
            ir_code: None,
            buttons: Vec::new(),
            thermostat: None,
            cover: None,
        }
    }

    #[test]
    fn saves_loads_and_applies_names_by_endpoint() {
        let dir =
            std::env::temp_dir().join(format!("homed-homekit-names-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let endpoint = Endpoint::parse("zigbee/aa/1").expect("valid endpoint");
        let saved = save_name(&dir, &endpoint, "  Кухня левая  ").expect("save name");
        assert_eq!(saved, "Кухня левая");

        let names = load(&dir).expect("load names");
        let mut devices = vec![
            device("zigbee/aa/1", "Кухня Left"),
            device("zigbee/bb", "Зал"),
        ];
        apply(&mut devices, &names);
        assert_eq!(devices[0].name, "Кухня левая");
        assert_eq!(devices[1].name, "Зал");

        assert!(save_name(&dir, &endpoint, "Lamp (Left)").is_err());
        // Invalid save leaves the previously stored name intact.
        let names = load(&dir).expect("load names after rejected save");
        assert_eq!(
            names.get(&endpoint).map(String::as_str),
            Some("Кухня левая")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
