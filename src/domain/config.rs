//! Service configuration schema and validation (no I/O here; `infra::config_file` reads TOML).

use serde::Deserialize;
use std::fmt;
use std::net::IpAddr;
use std::path::PathBuf;

use crate::domain::cover::CoverOptions;
use crate::domain::endpoint::Endpoint;
use crate::domain::thermostat::ThermostatOptions;

/// HAP allows 150 accessories per bridge; the bridge itself takes aid 1.
pub const MAX_DEVICES: usize = 149;

const FORBIDDEN_PINS: [&str; 2] = ["12345678", "87654321"];

fn default_mqtt_host() -> String {
    "127.0.0.1".to_string()
}

fn default_mqtt_port() -> u16 {
    1883
}

fn default_client_id() -> String {
    "homed-homekit".to_string()
}

fn default_prefix() -> String {
    "homed".to_string()
}

fn default_hap_port() -> u16 {
    51826
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    #[serde(default)]
    pub mqtt: MqttConfig,
    pub hap: HapConfig,
    #[serde(rename = "device", default)]
    pub devices: Vec<DeviceConfig>,
    #[serde(rename = "devices", default)]
    pub device_source: DevicesConfig,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct MqttConfig {
    pub host: String,
    pub port: u16,
    pub client_id: String,
    pub prefix: String,
    pub username: Option<String>,
    pub password: Option<String>,
}

impl Default for MqttConfig {
    fn default() -> Self {
        Self {
            host: default_mqtt_host(),
            port: default_mqtt_port(),
            client_id: default_client_id(),
            prefix: default_prefix(),
            username: None,
            password: None,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HapConfig {
    pub name: String,
    pub pin: String,
    #[serde(default = "default_hap_port")]
    pub port: u16,
    #[serde(default)]
    pub host: Option<IpAddr>,
    pub storage_dir: PathBuf,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SensorKind {
    Temperature,
    Humidity,
    Illuminance,
    Motion,
    Occupancy,
    Contact,
    Leak,
    Smoke,
    CarbonMonoxide,
    CarbonDioxide,
    AirQuality,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeviceKind {
    Light,
    Switch,
    Sensor,
    Thermostat,
    Cover,
    Button,
    IrButton,
}

/// Where the exposed device list comes from: explicit `[[device]]` entries, or
/// HOMEd devices with `discovery = true`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DeviceSource {
    #[default]
    Config,
    Discovery,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct DevicesConfig {
    pub source: DeviceSource,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SwitchKind {
    Switch,
    Outlet,
}

/// One button of a multi-button HAP accessory: the HOMEd fd source endpoint
/// and its 1-based HAP Service Label Index (1..=255).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ButtonMember {
    pub source: Endpoint,
    pub index: u8,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeviceConfig {
    pub name: String,
    pub endpoint: Endpoint,
    pub kind: DeviceKind,
    #[serde(default)]
    pub brightness: Option<bool>,
    #[serde(default)]
    pub color: Option<bool>,
    #[serde(default)]
    pub color_temperature: Option<bool>,
    #[serde(default)]
    pub switch_kind: Option<SwitchKind>,
    #[serde(default)]
    pub sensors: Vec<SensorKind>,
    #[serde(default)]
    pub battery: Option<bool>,
    /// Base64 IR code sent to HOMEd `td` as `{"irCode": ...}` for
    /// `kind = "ir_button"`; the HAP switch resets to off after sending.
    #[serde(default)]
    pub ir_code: Option<String>,
    /// Buttons of a grouped multi-button accessory (discovery only; a single
    /// button leaves this empty and uses the device endpoint itself).
    #[serde(skip)]
    pub buttons: Vec<ButtonMember>,
    /// Range/system modes of a thermostat (discovery only; defaults apply for
    /// explicit `kind = "thermostat"` entries).
    #[serde(skip)]
    pub thermostat: Option<ThermostatOptions>,
    /// Cover service type and invert option (discovery only; defaults apply
    /// for explicit `kind = "cover"` entries).
    #[serde(skip)]
    pub cover: Option<CoverOptions>,
}

impl DeviceConfig {
    /// A light exposes Brightness unless `brightness = false`; switches never do.
    pub fn brightness_enabled(&self) -> bool {
        self.kind == DeviceKind::Light && self.brightness.unwrap_or(true)
    }

    /// A light exposes Hue/Saturation only when `color = true` (discovery sets
    /// it from the `color` light option).
    pub fn color_enabled(&self) -> bool {
        self.kind == DeviceKind::Light && self.color.unwrap_or(false)
    }

    /// A light exposes ColorTemperature only when `color_temperature = true`
    /// (discovery sets it from the `colorTemperature` light option).
    pub fn color_temperature_enabled(&self) -> bool {
        self.kind == DeviceKind::Light && self.color_temperature.unwrap_or(false)
    }

    /// The HAP accessory type for a `switch` device; `None` for other kinds.
    pub fn effective_switch_kind(&self) -> Option<SwitchKind> {
        match self.kind {
            DeviceKind::Switch => Some(self.switch_kind.unwrap_or(SwitchKind::Switch)),
            DeviceKind::Light
            | DeviceKind::Sensor
            | DeviceKind::Thermostat
            | DeviceKind::Cover
            | DeviceKind::Button
            | DeviceKind::IrButton => None,
        }
    }

    /// Non-empty IR code for an `ir_button` device.
    pub fn ir_code(&self) -> Option<&str> {
        if self.kind != DeviceKind::IrButton {
            return None;
        }
        self.ir_code
            .as_deref()
            .map(str::trim)
            .filter(|code| !code.is_empty())
    }

    /// Primary sensor services of a sensor device (empty for lights/switches).
    pub fn sensors(&self) -> &[SensorKind] {
        if self.kind == DeviceKind::Sensor {
            &self.sensors
        } else {
            &[]
        }
    }

    /// Whether a sensor or thermostat device exposes the HAP Battery service.
    pub fn battery_enabled(&self) -> bool {
        matches!(self.kind, DeviceKind::Sensor | DeviceKind::Thermostat)
            && self.battery.unwrap_or(false)
    }

    pub fn thermostat_options(&self) -> ThermostatOptions {
        self.thermostat.clone().unwrap_or_default()
    }

    pub fn cover_options(&self) -> CoverOptions {
        self.cover.clone().unwrap_or_default()
    }

    /// Whether a sensor device exposes the given primary sensor service.
    pub fn sensor_enabled(&self, kind: SensorKind) -> bool {
        self.kind == DeviceKind::Sensor && self.sensors.contains(&kind)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigError {
    NoDevices,
    TooManyDevices { count: usize, max: usize },
    EmptyDeviceName { index: usize },
    DuplicateDeviceName { name: String },
    DuplicateEndpoint { endpoint: String },
    BrightnessOnSwitch { name: String },
    ColorOnSwitch { name: String },
    SwitchKindOnLight { name: String },
    SensorsOnNonSensor { name: String },
    SensorWithoutSensors { name: String },
    DeviceOptionsOnSensor { name: String },
    DeviceOptionsOnButton { name: String },
    DeviceOptionsOnThermostat { name: String },
    DeviceOptionsOnCover { name: String },
    DeviceOptionsOnIrButton { name: String },
    MissingIrCode { name: String },
    IrCodeOnNonIrButton { name: String },
    EmptyHapName,
    PinMustBeEightDigits,
    PinTooEasy,
    InvalidHapPort,
    EmptyStorageDir,
    EmptyMqttHost,
    InvalidMqttPort,
    EmptyClientId,
    InvalidMqttPrefix { prefix: String },
    EmptyUsername,
    EmptyPassword,
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ConfigError::NoDevices => write!(f, "no [[device]] entries configured"),
            ConfigError::TooManyDevices { count, max } => {
                write!(f, "{count} devices configured, at most {max} are supported by one bridge")
            }
            ConfigError::EmptyDeviceName { index } => {
                write!(f, "device #{index} has an empty name")
            }
            ConfigError::DuplicateDeviceName { name } => {
                write!(f, "duplicate device name '{name}'")
            }
            ConfigError::DuplicateEndpoint { endpoint } => {
                write!(f, "duplicate device endpoint '{endpoint}'")
            }
            ConfigError::BrightnessOnSwitch { name } => {
                write!(f, "device '{name}' is a switch and must not set brightness")
            }
            ConfigError::ColorOnSwitch { name } => write!(
                f,
                "device '{name}' is a switch and must not set color or color_temperature"
            ),
            ConfigError::SwitchKindOnLight { name } => {
                write!(f, "device '{name}' is a light and must not set switch_kind")
            }
            ConfigError::SensorsOnNonSensor { name } => write!(
                f,
                "device '{name}' is not a sensor and must not set sensors or battery"
            ),
            ConfigError::SensorWithoutSensors { name } => {
                write!(f, "sensor device '{name}' must list at least one sensor")
            }
            ConfigError::DeviceOptionsOnSensor { name } => write!(
                f,
                "sensor device '{name}' must not set brightness, color, color_temperature or switch_kind"
            ),
            ConfigError::DeviceOptionsOnButton { name } => write!(
                f,
                "button device '{name}' must not set brightness, color, color_temperature, switch_kind, sensors or battery"
            ),
            ConfigError::DeviceOptionsOnThermostat { name } => write!(
                f,
                "thermostat device '{name}' must not set brightness, color, color_temperature, switch_kind or sensors"
            ),
            ConfigError::DeviceOptionsOnCover { name } => write!(
                f,
                "cover device '{name}' must not set brightness, color, color_temperature, switch_kind, sensors or battery"
            ),
            ConfigError::DeviceOptionsOnIrButton { name } => write!(
                f,
                "ir_button device '{name}' must not set brightness, color, color_temperature, switch_kind, sensors or battery"
            ),
            ConfigError::MissingIrCode { name } => {
                write!(f, "ir_button device '{name}' must set a non-empty ir_code")
            }
            ConfigError::IrCodeOnNonIrButton { name } => write!(
                f,
                "device '{name}' is not an ir_button and must not set ir_code"
            ),
            ConfigError::EmptyHapName => write!(f, "[hap].name must not be empty"),
            ConfigError::PinMustBeEightDigits => write!(f, "[hap].pin must be exactly 8 digits"),
            ConfigError::PinTooEasy => write!(
                f,
                "[hap].pin is too easy (12345678, 87654321 and all-equal digits are rejected)"
            ),
            ConfigError::InvalidHapPort => write!(f, "[hap].port must not be 0"),
            ConfigError::EmptyStorageDir => write!(f, "[hap].storage_dir must not be empty"),
            ConfigError::EmptyMqttHost => write!(f, "[mqtt].host must not be empty"),
            ConfigError::InvalidMqttPort => write!(f, "[mqtt].port must not be 0"),
            ConfigError::EmptyClientId => write!(f, "[mqtt].client_id must not be empty"),
            ConfigError::InvalidMqttPrefix { prefix } => write!(
                f,
                "[mqtt].prefix '{prefix}' must be one topic segment (no '/', '+', '#' or whitespace)"
            ),
            ConfigError::EmptyUsername => write!(f, "[mqtt].username must not be empty when set"),
            ConfigError::EmptyPassword => write!(f, "[mqtt].password must not be empty when set"),
        }
    }
}

impl std::error::Error for ConfigError {}

fn validate_pin(pin: &str) -> Result<(), ConfigError> {
    if pin.len() != 8 || !pin.bytes().all(|b| b.is_ascii_digit()) {
        return Err(ConfigError::PinMustBeEightDigits);
    }
    let all_equal = pin.bytes().all(|b| b == pin.as_bytes()[0]);
    if FORBIDDEN_PINS.contains(&pin) || all_equal {
        return Err(ConfigError::PinTooEasy);
    }
    Ok(())
}

impl MqttConfig {
    fn validate(&self) -> Result<(), ConfigError> {
        if self.host.trim().is_empty() {
            return Err(ConfigError::EmptyMqttHost);
        }
        if self.port == 0 {
            return Err(ConfigError::InvalidMqttPort);
        }
        if self.client_id.trim().is_empty() {
            return Err(ConfigError::EmptyClientId);
        }
        let bad_prefix = self.prefix.is_empty()
            || self
                .prefix
                .chars()
                .any(|c| c == '/' || c == '#' || c == '+' || c.is_whitespace() || c.is_control());
        if bad_prefix {
            return Err(ConfigError::InvalidMqttPrefix {
                prefix: self.prefix.clone(),
            });
        }
        if self
            .username
            .as_deref()
            .is_some_and(|u| u.trim().is_empty())
        {
            return Err(ConfigError::EmptyUsername);
        }
        if self.password.as_deref().is_some_and(str::is_empty) {
            return Err(ConfigError::EmptyPassword);
        }
        Ok(())
    }
}

impl HapConfig {
    /// The validated PIN as the eight digits hap-rs expects.
    pub fn pin_digits(&self) -> Option<[u8; 8]> {
        validate_pin(&self.pin).ok()?;
        let mut digits = [0u8; 8];
        for (slot, byte) in digits.iter_mut().zip(self.pin.bytes()) {
            *slot = byte - b'0';
        }
        Some(digits)
    }

    fn validate(&self) -> Result<(), ConfigError> {
        if self.name.trim().is_empty() {
            return Err(ConfigError::EmptyHapName);
        }
        validate_pin(&self.pin)?;
        if self.port == 0 {
            return Err(ConfigError::InvalidHapPort);
        }
        if self.storage_dir.as_os_str().is_empty() {
            return Err(ConfigError::EmptyStorageDir);
        }
        Ok(())
    }
}

impl Config {
    pub fn validate(&self) -> Result<(), ConfigError> {
        self.mqtt.validate()?;
        self.hap.validate()?;
        if self.device_source.source == DeviceSource::Config && self.devices.is_empty() {
            return Err(ConfigError::NoDevices);
        }
        if self.devices.len() > MAX_DEVICES {
            return Err(ConfigError::TooManyDevices {
                count: self.devices.len(),
                max: MAX_DEVICES,
            });
        }
        let mut names = std::collections::HashSet::new();
        let mut endpoints = std::collections::HashSet::new();
        for (index, device) in self.devices.iter().enumerate() {
            if device.name.trim().is_empty() {
                return Err(ConfigError::EmptyDeviceName { index });
            }
            if device.kind == DeviceKind::Button
                && (device.brightness.is_some()
                    || device.color.is_some()
                    || device.color_temperature.is_some()
                    || device.switch_kind.is_some()
                    || !device.sensors.is_empty()
                    || device.battery.is_some())
            {
                return Err(ConfigError::DeviceOptionsOnButton {
                    name: device.name.clone(),
                });
            }
            if device.kind == DeviceKind::Light && device.switch_kind.is_some() {
                return Err(ConfigError::SwitchKindOnLight {
                    name: device.name.clone(),
                });
            }
            if device.kind == DeviceKind::Switch && device.brightness.is_some() {
                return Err(ConfigError::BrightnessOnSwitch {
                    name: device.name.clone(),
                });
            }
            if device.kind == DeviceKind::Switch
                && (device.color.is_some() || device.color_temperature.is_some())
            {
                return Err(ConfigError::ColorOnSwitch {
                    name: device.name.clone(),
                });
            }
            if device.kind == DeviceKind::Thermostat
                && (device.brightness.is_some()
                    || device.color.is_some()
                    || device.color_temperature.is_some()
                    || device.switch_kind.is_some()
                    || !device.sensors.is_empty())
            {
                return Err(ConfigError::DeviceOptionsOnThermostat {
                    name: device.name.clone(),
                });
            }
            if device.kind == DeviceKind::Cover
                && (device.brightness.is_some()
                    || device.color.is_some()
                    || device.color_temperature.is_some()
                    || device.switch_kind.is_some()
                    || !device.sensors.is_empty()
                    || device.battery.is_some())
            {
                return Err(ConfigError::DeviceOptionsOnCover {
                    name: device.name.clone(),
                });
            }
            if device.kind == DeviceKind::IrButton {
                if device.brightness.is_some()
                    || device.color.is_some()
                    || device.color_temperature.is_some()
                    || device.switch_kind.is_some()
                    || !device.sensors.is_empty()
                    || device.battery.is_some()
                {
                    return Err(ConfigError::DeviceOptionsOnIrButton {
                        name: device.name.clone(),
                    });
                }
                if device.ir_code().is_none() {
                    return Err(ConfigError::MissingIrCode {
                        name: device.name.clone(),
                    });
                }
            } else if device.ir_code.is_some() {
                return Err(ConfigError::IrCodeOnNonIrButton {
                    name: device.name.clone(),
                });
            }
            if device.kind != DeviceKind::Sensor
                && device.kind != DeviceKind::Thermostat
                && (!device.sensors.is_empty() || device.battery.is_some())
            {
                return Err(ConfigError::SensorsOnNonSensor {
                    name: device.name.clone(),
                });
            }
            if device.kind == DeviceKind::Sensor {
                if device.brightness.is_some()
                    || device.color.is_some()
                    || device.color_temperature.is_some()
                    || device.switch_kind.is_some()
                {
                    return Err(ConfigError::DeviceOptionsOnSensor {
                        name: device.name.clone(),
                    });
                }
                if self.device_source.source == DeviceSource::Config && device.sensors.is_empty() {
                    return Err(ConfigError::SensorWithoutSensors {
                        name: device.name.clone(),
                    });
                }
            }
            if !names.insert(device.name.as_str()) {
                return Err(ConfigError::DuplicateDeviceName {
                    name: device.name.clone(),
                });
            }
            if !endpoints.insert(device.endpoint.clone()) {
                return Err(ConfigError::DuplicateEndpoint {
                    endpoint: device.endpoint.to_string(),
                });
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXAMPLE: &str = include_str!("../../config.example.toml");

    fn endpoint(raw: &str) -> Endpoint {
        Endpoint::parse(raw).expect("valid test endpoint")
    }

    fn base_config() -> Config {
        Config {
            mqtt: MqttConfig::default(),
            hap: HapConfig {
                name: "HOMEd Bridge".to_string(),
                pin: "11122333".to_string(),
                port: default_hap_port(),
                host: None,
                storage_dir: PathBuf::from("/tmp/homed-homekit-test"),
            },
            devices: vec![DeviceConfig {
                name: "Бра лоджия".to_string(),
                endpoint: endpoint("custom/yeelight-device-1"),
                kind: DeviceKind::Light,
                brightness: Some(true),
                color: None,
                color_temperature: None,
                switch_kind: None,
                sensors: Vec::new(),
                battery: None,
                ir_code: None,
                buttons: Vec::new(),
                thermostat: None,
                cover: None,
            }],
            device_source: DevicesConfig::default(),
        }
    }

    #[test]
    fn example_config_parses_and_validates() {
        let config: Config = toml::from_str(EXAMPLE).expect("example config parses");
        config.validate().expect("example config is valid");
        assert_eq!(config.devices.len(), 2);
        assert_eq!(config.mqtt.host, "127.0.0.1");
        assert_eq!(config.mqtt.port, 1883);
        assert_eq!(config.mqtt.prefix, "homed");
        assert_eq!(config.hap.port, 51826);
        assert_eq!(config.hap.pin_digits(), Some([1, 1, 1, 2, 2, 3, 3, 3]));
    }

    #[test]
    fn mqtt_section_defaults_when_omitted() {
        let config: Config = toml::from_str(
            r#"
            [hap]
            name = "Bridge"
            pin = "11122333"
            storage_dir = "/tmp/x"

            [[device]]
            name = "Relay"
            endpoint = "zigbee/aa"
            kind = "switch"
            "#,
        )
        .expect("config parses");
        config.validate().expect("valid");
        assert_eq!(config.mqtt.host, "127.0.0.1");
        assert_eq!(config.mqtt.port, 1883);
        assert_eq!(config.mqtt.client_id, "homed-homekit");
        assert_eq!(config.mqtt.prefix, "homed");
        assert_eq!(config.mqtt.username, None);
        assert_eq!(config.hap.host, None);
    }

    #[test]
    fn example_switch_defaults_to_switch_kind() {
        let config: Config = toml::from_str(EXAMPLE).expect("example parses");
        let switch = &config.devices[1];
        assert_eq!(switch.kind, DeviceKind::Switch);
        assert_eq!(switch.effective_switch_kind(), Some(SwitchKind::Switch));
        assert!(!switch.brightness_enabled());
        let light = &config.devices[0];
        assert_eq!(light.effective_switch_kind(), None);
        assert!(light.brightness_enabled());
    }

    #[test]
    fn light_brightness_can_be_disabled() {
        let mut config = base_config();
        config.devices[0].brightness = Some(false);
        config.validate().expect("valid");
        assert!(!config.devices[0].brightness_enabled());
    }

    #[test]
    fn light_color_options_parse_and_switches_reject_them() {
        let mut config = base_config();
        config.devices[0].color = Some(true);
        config.devices[0].color_temperature = Some(true);
        config.validate().expect("valid");
        assert!(config.devices[0].color_enabled());
        assert!(config.devices[0].color_temperature_enabled());
        config.devices[0].color = Some(false);
        assert!(!config.devices[0].color_enabled());

        let mut switch = base_config();
        switch.devices[0].kind = DeviceKind::Switch;
        switch.devices[0].brightness = None;
        switch.devices[0].color = Some(true);
        assert_eq!(
            switch.validate(),
            Err(ConfigError::ColorOnSwitch {
                name: "Бра лоджия".to_string(),
            })
        );
    }

    #[test]
    fn rejects_empty_and_oversized_device_lists() {
        let mut config = base_config();
        config.devices.clear();
        assert_eq!(config.validate(), Err(ConfigError::NoDevices));

        let mut config = base_config();
        config.devices = (0..=MAX_DEVICES)
            .map(|index| DeviceConfig {
                name: format!("device {index}"),
                endpoint: endpoint(&format!("zigbee/dev{index}")),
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
            })
            .collect();
        assert_eq!(
            config.validate(),
            Err(ConfigError::TooManyDevices {
                count: MAX_DEVICES + 1,
                max: MAX_DEVICES,
            })
        );
        config.devices.pop();
        config.validate().expect("149 devices fit");
    }

    #[test]
    fn rejects_duplicate_names_and_endpoints() {
        let mut config = base_config();
        let duplicate_name = config.devices[0].clone();
        config.devices.push(duplicate_name);
        assert_eq!(
            config.validate(),
            Err(ConfigError::DuplicateDeviceName {
                name: "Бра лоджия".to_string(),
            })
        );

        let mut config = base_config();
        let mut duplicate_endpoint = config.devices[0].clone();
        duplicate_endpoint.name = "Другое имя".to_string();
        duplicate_endpoint.kind = DeviceKind::Switch;
        duplicate_endpoint.brightness = None;
        config.devices.push(duplicate_endpoint);
        assert_eq!(
            config.validate(),
            Err(ConfigError::DuplicateEndpoint {
                endpoint: "custom/yeelight-device-1".to_string(),
            })
        );
    }

    #[test]
    fn rejects_empty_device_name() {
        let mut config = base_config();
        config.devices[0].name = "   ".to_string();
        assert_eq!(
            config.validate(),
            Err(ConfigError::EmptyDeviceName { index: 0 })
        );
    }

    #[test]
    fn rejects_mismatched_kind_options() {
        let mut config = base_config();
        config.devices[0].switch_kind = Some(SwitchKind::Outlet);
        assert_eq!(
            config.validate(),
            Err(ConfigError::SwitchKindOnLight {
                name: "Бра лоджия".to_string(),
            })
        );

        let mut config = base_config();
        config.devices[0].kind = DeviceKind::Switch;
        config.devices[0].brightness = Some(true);
        assert_eq!(
            config.validate(),
            Err(ConfigError::BrightnessOnSwitch {
                name: "Бра лоджия".to_string(),
            })
        );
    }

    #[test]
    fn accepts_outlet_switch_kind() {
        let mut config = base_config();
        config.devices[0].kind = DeviceKind::Switch;
        config.devices[0].brightness = None;
        config.devices[0].switch_kind = Some(SwitchKind::Outlet);
        config.validate().expect("valid");
        assert_eq!(
            config.devices[0].effective_switch_kind(),
            Some(SwitchKind::Outlet)
        );
    }

    #[test]
    fn validates_pin() {
        for bad in ["1234567", "123456789", "1234567a", "", "１２３４５６７８"] {
            let mut config = base_config();
            config.hap.pin = bad.to_string();
            assert_eq!(
                config.validate(),
                Err(ConfigError::PinMustBeEightDigits),
                "pin {bad:?}"
            );
            assert_eq!(config.hap.pin_digits(), None);
        }
        for easy in ["12345678", "87654321", "00000000", "11111111", "99999999"] {
            let mut config = base_config();
            config.hap.pin = easy.to_string();
            assert_eq!(
                config.validate(),
                Err(ConfigError::PinTooEasy),
                "pin {easy}"
            );
            assert_eq!(config.hap.pin_digits(), None);
        }
        let mut config = base_config();
        config.hap.pin = "12345679".to_string();
        assert_eq!(config.hap.pin_digits(), Some([1, 2, 3, 4, 5, 6, 7, 9]));
        config.validate().expect("valid");
    }

    #[test]
    fn validates_hap_fields() {
        let mut config = base_config();
        config.hap.name = " ".to_string();
        assert_eq!(config.validate(), Err(ConfigError::EmptyHapName));

        let mut config = base_config();
        config.hap.port = 0;
        assert_eq!(config.validate(), Err(ConfigError::InvalidHapPort));

        let mut config = base_config();
        config.hap.storage_dir = PathBuf::new();
        assert_eq!(config.validate(), Err(ConfigError::EmptyStorageDir));
    }

    #[test]
    fn validates_mqtt_fields() {
        let mut config = base_config();
        config.mqtt.host = " ".to_string();
        assert_eq!(config.validate(), Err(ConfigError::EmptyMqttHost));

        let mut config = base_config();
        config.mqtt.port = 0;
        assert_eq!(config.validate(), Err(ConfigError::InvalidMqttPort));

        let mut config = base_config();
        config.mqtt.client_id = " ".to_string();
        assert_eq!(config.validate(), Err(ConfigError::EmptyClientId));

        for bad_prefix in ["", "homed/homekit", "homed+", "ho med", "ho#med"] {
            let mut config = base_config();
            config.mqtt.prefix = bad_prefix.to_string();
            assert_eq!(
                config.validate(),
                Err(ConfigError::InvalidMqttPrefix {
                    prefix: bad_prefix.to_string(),
                }),
                "prefix {bad_prefix:?}"
            );
        }

        let mut config = base_config();
        config.mqtt.username = Some(" ".to_string());
        assert_eq!(config.validate(), Err(ConfigError::EmptyUsername));

        let mut config = base_config();
        config.mqtt.password = Some(String::new());
        assert_eq!(config.validate(), Err(ConfigError::EmptyPassword));

        let mut config = base_config();
        config.mqtt.username = Some("homed".to_string());
        config.mqtt.password = Some("secret".to_string());
        config.validate().expect("valid credentials");
    }

    #[test]
    fn rejects_unknown_fields_and_bad_endpoints_when_parsing() {
        let unknown_field = r#"
            [hap]
            name = "Bridge"
            pin = "11122333"
            storage_dir = "/tmp/x"
            mystery = 1

            [[device]]
            name = "Relay"
            endpoint = "zigbee/aa"
            kind = "switch"
        "#;
        assert!(toml::from_str::<Config>(unknown_field).is_err());

        let bad_endpoint = r#"
            [hap]
            name = "Bridge"
            pin = "11122333"
            storage_dir = "/tmp/x"

            [[device]]
            name = "Relay"
            endpoint = "zigbee"
            kind = "switch"
        "#;
        let error = toml::from_str::<Config>(bad_endpoint).expect_err("endpoint must fail");
        assert!(error.to_string().contains("endpoint"), "{error}");
    }

    #[test]
    fn discovery_source_allows_empty_device_list() {
        let raw = r#"
            [hap]
            name = "Bridge"
            pin = "11122333"
            storage_dir = "/tmp/x"

            [devices]
            source = "discovery"
        "#;
        let config: Config = toml::from_str(raw).expect("discovery config parses");
        assert_eq!(config.device_source.source, DeviceSource::Discovery);
        assert!(config.devices.is_empty());
        config
            .validate()
            .expect("empty device list is valid with discovery");

        let mut explicit = base_config();
        explicit.devices.clear();
        assert_eq!(explicit.validate(), Err(ConfigError::NoDevices));

        let source_config: Config = toml::from_str(EXAMPLE).expect("example parses");
        assert_eq!(source_config.device_source.source, DeviceSource::Config);

        let bad = r#"
            [hap]
            name = "Bridge"
            pin = "11122333"
            storage_dir = "/tmp/x"
            [devices]
            source = "magic"
        "#;
        assert!(toml::from_str::<Config>(bad).is_err());
    }

    #[test]
    fn button_config_parses_and_rejects_device_options() {
        let button: DeviceConfig = toml::from_str(
            r#"
                name = "Пульт 1"
                endpoint = "zigbee/remote/1"
                kind = "button"
            "#,
        )
        .expect("button device parses");
        assert_eq!(button.kind, DeviceKind::Button);
        assert_eq!(button.effective_switch_kind(), None);
        assert!(!button.brightness_enabled());
        assert!(!button.battery_enabled());
        let mut config = base_config();
        config.devices = vec![button];
        config.validate().expect("valid button");

        let mut bad: DeviceConfig = toml::from_str(
            r#"
                name = "Пульт 1"
                endpoint = "zigbee/remote/1"
                kind = "button"
                brightness = true
            "#,
        )
        .expect("button with brightness parses");
        bad.kind = DeviceKind::Button;
        let mut config = base_config();
        config.devices = vec![bad];
        assert_eq!(
            config.validate(),
            Err(ConfigError::DeviceOptionsOnButton {
                name: "Пульт 1".to_string(),
            })
        );
    }

    #[test]
    fn ir_button_config_parses_and_validates_fields() {
        let device: DeviceConfig = toml::from_str(
            r#"
                name = "ТВ включить"
                endpoint = "zigbee/b0:e8:e8:ff:fe:44:7c:06/ir-tv-on"
                kind = "ir_button"
                ir_code = " ABC= "
            "#,
        )
        .expect("ir_button device parses");
        assert_eq!(device.kind, DeviceKind::IrButton);
        assert_eq!(device.effective_switch_kind(), None);
        assert_eq!(device.ir_code(), Some("ABC="));
        let mut config = base_config();
        config.devices = vec![device];
        assert_eq!(config.validate(), Ok(()));

        let mut missing = config.devices[0].clone();
        missing.ir_code = None;
        let mut config_missing = base_config();
        config_missing.devices = vec![missing];
        assert_eq!(
            config_missing.validate(),
            Err(ConfigError::MissingIrCode {
                name: "ТВ включить".to_string(),
            })
        );

        let mut with_brightness = config.devices[0].clone();
        with_brightness.brightness = Some(true);
        let mut config_options = base_config();
        config_options.devices = vec![with_brightness];
        assert_eq!(
            config_options.validate(),
            Err(ConfigError::DeviceOptionsOnIrButton {
                name: "ТВ включить".to_string(),
            })
        );

        let mut switch = base_config();
        switch.devices[0].kind = DeviceKind::Switch;
        switch.devices[0].brightness = None;
        switch.devices[0].ir_code = Some("ABC=".to_string());
        assert_eq!(
            switch.validate(),
            Err(ConfigError::IrCodeOnNonIrButton {
                name: "Бра лоджия".to_string(),
            })
        );
    }

    #[test]
    fn cover_config_parses_and_rejects_other_options() {
        let device: DeviceConfig = toml::from_str(
            r#"
                name = "Штора"
                endpoint = "custom/mock-cover-1"
                kind = "cover"
            "#,
        )
        .expect("cover device parses");
        assert_eq!(device.kind, DeviceKind::Cover);
        assert_eq!(device.effective_switch_kind(), None);
        assert!(!device.battery_enabled());
        let mut config = base_config();
        config.devices = vec![device];
        assert_eq!(config.validate(), Ok(()));

        let mut bad = config.devices[0].clone();
        bad.sensors = vec![SensorKind::Contact];
        let mut config = base_config();
        config.devices = vec![bad];
        assert_eq!(
            config.validate(),
            Err(ConfigError::DeviceOptionsOnCover {
                name: "Штора".to_string(),
            })
        );
    }

    #[test]
    fn sensor_config_parses_and_exposes_capabilities() {
        let device: DeviceConfig = toml::from_str(
            r#"
                name = "Датчик"
                endpoint = "zigbee/aa"
                kind = "sensor"
                sensors = ["contact", "carbon_dioxide"]
                battery = true
            "#,
        )
        .expect("sensor device parses");
        assert_eq!(device.kind, DeviceKind::Sensor);
        assert_eq!(
            device.sensors(),
            &[SensorKind::Contact, SensorKind::CarbonDioxide]
        );
        assert!(device.battery_enabled());
        assert!(device.sensor_enabled(SensorKind::Contact));
        assert!(!device.sensor_enabled(SensorKind::Temperature));
        assert!(!device.brightness_enabled());
        assert_eq!(device.effective_switch_kind(), None);

        let mut config = base_config();
        config.devices = vec![device];
        assert_eq!(config.validate(), Ok(()));
    }

    #[test]
    fn rejects_sensor_options_misuse() {
        let sensor = |sensors: Vec<SensorKind>, battery: Option<bool>| DeviceConfig {
            name: "Датчик".to_string(),
            endpoint: endpoint("zigbee/aa"),
            kind: DeviceKind::Sensor,
            brightness: None,
            color: None,
            color_temperature: None,
            switch_kind: None,
            sensors,
            battery,
            ir_code: None,
            buttons: Vec::new(),
            thermostat: None,
            cover: None,
        };

        let mut config = base_config();
        config.devices = vec![sensor(Vec::new(), None)];
        assert_eq!(
            config.validate(),
            Err(ConfigError::SensorWithoutSensors {
                name: "Датчик".to_string()
            })
        );
        config.device_source = DevicesConfig {
            source: DeviceSource::Discovery,
        };
        assert_eq!(
            config.validate(),
            Ok(()),
            "discovery override may omit sensors and keep discovered ones"
        );

        let mut config = base_config();
        let mut bad = sensor(vec![SensorKind::Contact], None);
        bad.brightness = Some(true);
        config.devices = vec![bad];
        assert_eq!(
            config.validate(),
            Err(ConfigError::DeviceOptionsOnSensor {
                name: "Датчик".to_string()
            })
        );

        let mut config = base_config();
        config.devices[0].sensors = vec![SensorKind::Contact];
        assert_eq!(
            config.validate(),
            Err(ConfigError::SensorsOnNonSensor {
                name: "Бра лоджия".to_string()
            })
        );

        let mut config = base_config();
        config.devices[0].battery = Some(true);
        assert_eq!(
            config.validate(),
            Err(ConfigError::SensorsOnNonSensor {
                name: "Бра лоджия".to_string()
            })
        );
    }
}
