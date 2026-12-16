//! HomeKit service status for HOMEd / homed-web.
//!
//! The service publishes retained `{prefix}/service/{MQTT_SERVICE_NAME}` and
//! `{prefix}/status/{MQTT_SERVICE_NAME}`; the homed-web plugin in
//! `packaging/homed-web-plugin/` shows the pairing code from that status.

use std::collections::HashMap;

use serde_json::{json, Value};

use crate::domain::config::{DeviceConfig, DeviceKind};

/// MQTT service name: `{prefix}/service/homekit` and `{prefix}/status/homekit`.
/// Must match `serviceName` in `packaging/homed-web-plugin/js/homekit.js`.
pub const MQTT_SERVICE_NAME: &str = "homekit";

pub const SERVICE_ONLINE_PAYLOAD: &str = r#"{"status":"online"}"#;
pub const SERVICE_OFFLINE_PAYLOAD: &str = r#"{"status":"offline"}"#;

/// Pairing data of the running HAP identity (the stored identity wins over config).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairingInfo {
    pub name: String,
    pub code: String,
    pub setup_uri: String,
    pub host: String,
    pub port: u16,
    pub paired: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceStatus {
    pub name: String,
    /// Name before web-UI overrides (`device_names.json`), e.g. the HOMEd name.
    pub original_name: String,
    pub endpoint: String,
    pub kind: &'static str,
}

/// Retained status document consumed by the homed-web plugin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceStatus {
    pub version: &'static str,
    pub name: String,
    pub code: String,
    pub setup_uri: String,
    pub host: String,
    pub port: u16,
    pub paired: bool,
    pub logging: bool,
    pub devices: Vec<DeviceStatus>,
}

impl ServiceStatus {
    pub fn new(
        pairing: &PairingInfo,
        devices: &[DeviceConfig],
        original_names: &HashMap<String, String>,
        logging: bool,
    ) -> Self {
        let devices = devices
            .iter()
            .map(|device| {
                let endpoint = device.endpoint.to_string();
                DeviceStatus {
                    name: device.name.clone(),
                    original_name: original_names
                        .get(&endpoint)
                        .cloned()
                        .unwrap_or_else(|| device.name.clone()),
                    endpoint,
                    kind: match device.kind {
                        DeviceKind::Light => "light",
                        DeviceKind::Switch => "switch",
                        DeviceKind::Sensor => "sensor",
                        DeviceKind::Thermostat => "thermostat",
                        DeviceKind::Cover => "cover",
                        DeviceKind::Button => "button",
                        DeviceKind::IrButton => "ir_button",
                    },
                }
            })
            .collect();
        Self {
            version: env!("CARGO_PKG_VERSION"),
            name: pairing.name.clone(),
            code: pairing.code.clone(),
            setup_uri: pairing.setup_uri.clone(),
            host: pairing.host.clone(),
            port: pairing.port,
            paired: pairing.paired,
            logging,
            devices,
        }
    }

    pub fn payload(&self) -> Value {
        json!({
            "version": self.version,
            "name": self.name,
            "code": self.code,
            "setup_uri": self.setup_uri,
            "host": self.host,
            "port": self.port,
            "paired": self.paired,
            "logging": self.logging,
            "devices": self.devices.iter().map(|device| json!({
                "name": device.name,
                "original_name": device.original_name,
                "endpoint": device.endpoint,
                "kind": device.kind,
            })).collect::<Vec<_>>(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::config::Config;
    use serde_json::json;

    fn config() -> Config {
        let config: Config =
            toml::from_str(include_str!("../../config.example.toml")).expect("example config");
        config.validate().expect("example config is valid");
        config
    }

    #[test]
    fn payload_contains_pairing_code_address_and_devices() {
        let config = config();
        let pairing = PairingInfo {
            name: "HOMEd Bridge".to_string(),
            code: "111-22-333".to_string(),
            setup_uri: "X-HM://0023NJY59ABCD".to_string(),
            host: "192.168.1.1".to_string(),
            port: 51826,
            paired: true,
        };
        let original_names: HashMap<String, String> = config
            .devices
            .iter()
            .map(|device| (device.endpoint.to_string(), device.name.clone()))
            .collect();
        let status = ServiceStatus::new(&pairing, &config.devices, &original_names, true);
        assert_eq!(
            status.payload(),
            json!({
                "version": env!("CARGO_PKG_VERSION"),
                "name": "HOMEd Bridge",
                "code": "111-22-333",
                "setup_uri": "X-HM://0023NJY59ABCD",
                "host": "192.168.1.1",
                "port": 51826,
                "paired": true,
                "logging": true,
                "devices": [
                    {
                        "name": "Бра лоджия",
                        "original_name": "Бра лоджия",
                        "endpoint": "custom/yeelight-device-1",
                        "kind": "light",
                    },
                    {
                        "name": "Выключатель Aqara",
                        "original_name": "Выключатель Aqara",
                        "endpoint": "zigbee/54:ef:44:10:01:6e:d5:d6",
                        "kind": "switch",
                    },
                ],
            })
        );
    }

    #[test]
    fn payload_keeps_original_name_after_web_rename() {
        let config = config();
        let pairing = PairingInfo {
            name: "HOMEd Bridge".to_string(),
            code: "111-22-333".to_string(),
            setup_uri: "X-HM://0023NJY59ABCD".to_string(),
            host: "192.168.1.1".to_string(),
            port: 51826,
            paired: true,
        };
        let original_names: HashMap<String, String> = config
            .devices
            .iter()
            .map(|device| (device.endpoint.to_string(), device.name.clone()))
            .collect();
        let mut renamed = config.devices.clone();
        renamed[0].name = "Новое имя".to_string();
        let status = ServiceStatus::new(&pairing, &renamed, &original_names, false);
        let devices = status
            .payload()
            .get("devices")
            .and_then(Value::as_array)
            .cloned()
            .expect("devices");
        assert_eq!(devices[0]["name"], "Новое имя");
        assert_eq!(devices[0]["original_name"], "Бра лоджия");
        assert_eq!(devices[1]["name"], devices[1]["original_name"]);
    }
}
