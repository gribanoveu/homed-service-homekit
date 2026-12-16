//! Auto-discovery of HOMEd devices for the `[devices] source = "discovery"` mode.
//!
//! HOMEd services publish retained device lists on `{prefix}/status/{service}`
//! and retained capabilities on `{prefix}/expose/{service}/{device}`. A device
//! is selected when it is `active`, has `discovery = true` (the HOMEd "Discovery"
//! checkbox, normally used for Home Assistant MQTT Discovery) and has a supported
//! capability: `light` (`level` brightness, `color` RGB and `colorTemperature`
//! only when listed in `options.light`), `switch`, or one or more read-only
//! sensor exposes (`temperature`, `humidity`, `illuminance`, `motion`,
//! `occupancy`, `contact`, `waterLeak`, `smoke`, `carbonMonoxide`, `co2`;
//! diagnostic sensors are skipped). Devices with `common` exposes and multi-channel devices with
//! sub-endpoint exposes (`"1"`, `"2"`, ...) are both discovered; a multi-channel
//! device yields one HomeKit device per supported sub-endpoint.
//!
//! The identity key is the endpoint (`service/<id>`, zigbee ids are IEEE
//! addresses), never the name. Services with `names = true` are skipped because
//! their MQTT topics use mutable names instead of stable ids.

use std::collections::{BTreeMap, HashMap, HashSet};

use serde_json::Value;

use crate::domain::button;
use crate::domain::config::{ButtonMember, DeviceConfig, DeviceKind, SensorKind};
use crate::domain::cover::{CoverKind, CoverOptions};
use crate::domain::endpoint::Endpoint;
use crate::domain::thermostat::{ThermostatMode, ThermostatOptions};

#[derive(Debug, Clone, PartialEq)]
struct ExposeInfo {
    kind: DeviceKind,
    brightness: bool,
    color: bool,
    color_temperature: bool,
    sensors: Vec<SensorKind>,
    battery: bool,
    action: bool,
    /// Display name of a sub-endpoint (`options.name`, e.g. `Left`).
    name: Option<String>,
    /// Thermostat setpoint range and supported system modes (`thermostat` expose).
    thermostat: Option<ThermostatOptions>,
    /// Cover service type and position inversion (`cover` expose).
    cover: Option<CoverOptions>,
}

#[derive(Debug, Clone)]
struct StatusDevice {
    endpoint: Endpoint,
    name: String,
    inline: Option<ExposeInfo>,
}

#[derive(Debug, Clone)]
struct ServiceDevices {
    names: bool,
    devices: Vec<StatusDevice>,
}

#[derive(Debug, Default)]
pub struct Discovery {
    services: BTreeMap<String, ServiceDevices>,
    exposes: HashMap<Endpoint, ExposeInfo>,
}

impl Discovery {
    /// Feeds one MQTT message (any topic; unrelated ones are ignored). Returns
    /// true when the message was a `status/{service}` or `expose/...` message
    /// that was taken into account.
    pub fn apply(&mut self, prefix: &str, topic: &str, payload: &[u8]) -> bool {
        let Some(rest) = topic.strip_prefix(prefix) else {
            return false;
        };
        if let Some(service) = rest.strip_prefix("/status/") {
            if service.is_empty() || service.contains('/') {
                return false;
            }
            return self.apply_status(service, payload);
        }
        if let Some(rest) = rest.strip_prefix("/expose/") {
            return self.apply_expose(rest, payload);
        }
        false
    }

    fn apply_status(&mut self, service: &str, payload: &[u8]) -> bool {
        let Ok(value) = serde_json::from_slice::<Value>(payload) else {
            return false;
        };
        let Some(raw_devices) = value.get("devices").and_then(Value::as_array) else {
            return false;
        };
        let names = value.get("names").and_then(Value::as_bool).unwrap_or(false);
        let mut devices = Vec::new();
        for device in raw_devices {
            if !device
                .get("active")
                .and_then(Value::as_bool)
                .unwrap_or(true)
            {
                continue;
            }
            if !device
                .get("discovery")
                .and_then(Value::as_bool)
                .unwrap_or(false)
            {
                continue;
            }
            let Some(id) = device
                .get("id")
                .and_then(Value::as_str)
                .or_else(|| device.get("ieeeAddress").and_then(Value::as_str))
            else {
                continue;
            };
            let Ok(endpoint) = Endpoint::parse(&format!("{service}/{id}")) else {
                continue;
            };
            let name = device
                .get("name")
                .and_then(Value::as_str)
                .filter(|name| !name.trim().is_empty())
                .unwrap_or(id)
                .to_string();
            devices.push(StatusDevice {
                endpoint,
                name,
                inline: inline_expose_info(device),
            });
        }
        // The retained status message lists all devices of the service, so it
        // replaces the previous snapshot of that service.
        self.services
            .insert(service.to_string(), ServiceDevices { names, devices });
        true
    }

    fn apply_expose(&mut self, rest: &str, payload: &[u8]) -> bool {
        let Ok(endpoint) = Endpoint::parse(rest) else {
            return false;
        };
        if endpoint.sub().is_some() {
            return false;
        }
        let Ok(value) = serde_json::from_slice::<Value>(payload) else {
            return false;
        };
        match expose_info(&value) {
            Some(info) => {
                self.exposes.insert(endpoint.clone(), info);
            }
            None => {
                self.exposes.remove(&endpoint);
            }
        }
        // Sub-endpoint exposes (multi-channel switches: "1", "2", ...) are
        // stored under `service/device/<key>`. Rebuild them from this payload so
        // removed channels disappear and updated options (names) take effect.
        let stale_subs: Vec<Endpoint> = self
            .exposes
            .keys()
            .filter(|candidate| {
                candidate.service() == endpoint.service()
                    && candidate.device() == endpoint.device()
                    && candidate.sub().is_some()
            })
            .cloned()
            .collect();
        for stale in stale_subs {
            self.exposes.remove(&stale);
        }
        if let Some(map) = value.as_object() {
            for (key, entry) in map {
                if key == "common" {
                    continue;
                }
                let Ok(sub_endpoint) = Endpoint::parse(&format!("{endpoint}/{key}")) else {
                    continue;
                };
                if let Some(info) = endpoint_expose_info(entry) {
                    self.exposes.insert(sub_endpoint, info);
                }
            }
        }
        true
    }

    /// Resolved devices, sorted by endpoint for a deterministic first-time aid
    /// order. Unsupported devices and services with `names = true` are skipped.
    pub fn devices(&self) -> Vec<DeviceConfig> {
        let mut devices = Vec::new();
        for entry in self.services.values() {
            if entry.names {
                continue;
            }
            for status in &entry.devices {
                let info = self
                    .exposes
                    .get(&status.endpoint)
                    .cloned()
                    .or_else(|| status.inline.clone());
                let common_is_control = info
                    .as_ref()
                    .is_some_and(|info| info.kind != DeviceKind::Button);
                if let Some(info) = info {
                    devices.push(device_config(
                        status.name.clone(),
                        status.endpoint.clone(),
                        &info,
                    ));
                }
                let mut sub_exposes: Vec<(&Endpoint, &ExposeInfo)> = self
                    .exposes
                    .iter()
                    .filter(|(candidate, _)| {
                        candidate.service() == status.endpoint.service()
                            && candidate.device() == status.endpoint.device()
                            && candidate.sub().is_some()
                    })
                    .collect();
                sub_exposes.sort_by_key(|(sub, _)| sub.to_string());
                let has_controls = common_is_control
                    || sub_exposes
                        .iter()
                        .any(|(_, info)| info.kind != DeviceKind::Button);
                let mut unnamed_buttons = Vec::new();
                for (sub_endpoint, info) in sub_exposes {
                    if info.kind == DeviceKind::Button {
                        // Physical buttons of switches/lights/sensors are not
                        // exposed separately; only pure action devices such
                        // as remotes keep their buttons.
                        if has_controls {
                            continue;
                        }
                        if info.name.is_none() {
                            unnamed_buttons.push((sub_endpoint, info));
                        } else {
                            push_sub_device(&mut devices, &status.name, sub_endpoint, info);
                        }
                    } else {
                        push_sub_device(&mut devices, &status.name, sub_endpoint, info);
                    }
                }
                if unnamed_buttons.len() > 1 && unnamed_buttons.len() <= usize::from(u8::MAX) {
                    // A multi-button remote without per-button names (e.g.
                    // TS0044 endpoints 1..4) becomes one accessory «Пульт»
                    // with a Service Label and labelled buttons 1..N.
                    let members = unnamed_buttons
                        .iter()
                        .enumerate()
                        .map(|(index, (sub_endpoint, _))| ButtonMember {
                            source: (*sub_endpoint).clone(),
                            index: (index + 1) as u8,
                        })
                        .collect();
                    devices.push(button_config(
                        status.name.clone(),
                        button::group_endpoint(&status.endpoint),
                        members,
                    ));
                } else {
                    for (sub_endpoint, info) in unnamed_buttons {
                        push_sub_device(&mut devices, &status.name, sub_endpoint, info);
                    }
                }
            }
        }
        devices.sort_by_key(|device| device.endpoint.to_string());
        dedupe_names(&mut devices);
        devices
    }

    /// Like [`Discovery::devices`], but explicit `[[device]]` entries win for
    /// the fields (name, kind, brightness) of a discovered endpoint. The
    /// discovery flag still decides which endpoints are exposed; explicit
    /// entries only keep friendly names/kind choices for already known devices.
    pub fn devices_with_overrides(&self, overrides: &[DeviceConfig]) -> Vec<DeviceConfig> {
        let mut devices = self.devices();
        for device in &mut devices {
            if let Some(configured) = overrides
                .iter()
                .find(|candidate| candidate.endpoint == device.endpoint)
            {
                device.name = configured.name.clone();
                device.kind = configured.kind;
                device.brightness = configured.brightness;
                if configured.color.is_some() {
                    device.color = configured.color;
                }
                if configured.color_temperature.is_some() {
                    device.color_temperature = configured.color_temperature;
                }
                if !configured.sensors.is_empty() {
                    device.sensors = configured.sensors.clone();
                }
                if configured.battery.is_some() {
                    device.battery = configured.battery;
                }
                device.switch_kind = configured.switch_kind;
            }
        }
        dedupe_names(&mut devices);
        devices
    }

    /// Services that publish `names = true`; discovery skips them because
    /// their topics use mutable names instead of stable device ids.
    pub fn named_services(&self) -> Vec<String> {
        self.services
            .iter()
            .filter(|(_, entry)| entry.names && !entry.devices.is_empty())
            .map(|(service, _)| service.clone())
            .collect()
    }
}

fn device_config(name: String, endpoint: Endpoint, info: &ExposeInfo) -> DeviceConfig {
    let light = info.kind == DeviceKind::Light;
    let sensor = info.kind == DeviceKind::Sensor;
    let thermostat = info.kind == DeviceKind::Thermostat;
    DeviceConfig {
        name,
        endpoint,
        kind: info.kind,
        brightness: light.then_some(info.brightness),
        color: light.then_some(info.color),
        color_temperature: light.then_some(info.color_temperature),
        switch_kind: None,
        sensors: if sensor {
            info.sensors.clone()
        } else {
            Vec::new()
        },
        battery: (sensor || thermostat).then_some(info.battery),
        ir_code: None,
        buttons: Vec::new(),
        thermostat: if thermostat {
            info.thermostat.clone()
        } else {
            None
        },
        cover: if info.kind == DeviceKind::Cover {
            info.cover.clone()
        } else {
            None
        },
    }
}

fn push_sub_device(
    devices: &mut Vec<DeviceConfig>,
    status_name: &str,
    sub_endpoint: &Endpoint,
    info: &ExposeInfo,
) {
    let label = info
        .name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_string)
        .or_else(|| sub_endpoint.sub().map(str::to_string))
        .unwrap_or_default();
    let name = if label.is_empty() {
        status_name.to_string()
    } else if info.kind == DeviceKind::Button && info.name.is_some() {
        format!("{} {label} Кнопка", status_name.trim_end())
    } else {
        format!("{} {label}", status_name.trim_end())
    };
    devices.push(device_config(name, sub_endpoint.clone(), info));
}

fn button_config(name: String, endpoint: Endpoint, buttons: Vec<ButtonMember>) -> DeviceConfig {
    DeviceConfig {
        name,
        endpoint,
        kind: DeviceKind::Button,
        brightness: None,
        color: None,
        color_temperature: None,
        switch_kind: None,
        sensors: Vec::new(),
        battery: None,
        ir_code: None,
        buttons,
        thermostat: None,
        cover: None,
    }
}

fn dedupe_names(devices: &mut [DeviceConfig]) {
    let mut used_names = HashSet::new();
    for device in devices {
        if used_names.insert(device.name.clone()) {
            continue;
        }
        let base = device.name.clone();
        let mut suffix = 2;
        loop {
            let candidate = format!("{base} {suffix}");
            if used_names.insert(candidate.clone()) {
                device.name = candidate;
                break;
            }
            suffix += 1;
        }
    }
}

fn light_option(options: Option<&Value>, option: &str) -> bool {
    options
        .and_then(|options| options.get("light"))
        .and_then(Value::as_array)
        .is_some_and(|list| list.iter().any(|item| item.as_str() == Some(option)))
}

fn light_brightness(options: Option<&Value>) -> bool {
    light_option(options, "level")
}

fn expose_info(exposes: &Value) -> Option<ExposeInfo> {
    let common = exposes.get("common")?;
    endpoint_expose_info(common)
}

fn cover_options(options: Option<&Value>) -> CoverOptions {
    CoverOptions {
        kind: CoverKind::from_homed(
            options
                .and_then(|options| options.get("cover"))
                .and_then(Value::as_str),
        ),
        invert: options
            .and_then(|options| options.get("invertCover"))
            .and_then(Value::as_bool)
            .unwrap_or(false),
    }
}

fn thermostat_options(options: Option<&Value>) -> ThermostatOptions {
    let mut parsed = ThermostatOptions::default();
    if let Some(target) = options.and_then(|options| options.get("targetTemperature")) {
        if let Some(min) = target.get("min").and_then(Value::as_f64) {
            parsed.min = min;
        }
        if let Some(max) = target.get("max").and_then(Value::as_f64) {
            parsed.max = max;
        }
        if let Some(step) = target.get("step").and_then(Value::as_f64) {
            if step > 0.0 {
                parsed.step = step;
            }
        }
        if parsed.max <= parsed.min {
            parsed.min = ThermostatOptions::default().min;
            parsed.max = ThermostatOptions::default().max;
        }
    }
    if let Some(raw_modes) = options
        .and_then(|options| options.get("systemMode"))
        .and_then(|mode| mode.get("enum"))
        .and_then(Value::as_array)
    {
        let mut modes = Vec::new();
        for mode in raw_modes
            .iter()
            .filter_map(Value::as_str)
            .filter_map(ThermostatMode::from_homed)
        {
            if !modes.contains(&mode) {
                modes.push(mode);
            }
        }
        if !modes.is_empty() {
            parsed.modes = modes;
        }
    }
    parsed
}

fn endpoint_expose_info(entry: &Value) -> Option<ExposeInfo> {
    let items = entry.get("items")?.as_array()?;
    let has = |name: &str| items.iter().any(|item| item.as_str() == Some(name));
    let options = entry.get("options");
    let name = options
        .and_then(|options| options.get("name"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_string);
    if has("cover") {
        Some(ExposeInfo {
            kind: DeviceKind::Cover,
            brightness: false,
            color: false,
            color_temperature: false,
            sensors: Vec::new(),
            battery: false,
            action: has("action"),
            name,
            thermostat: None,
            cover: Some(cover_options(options)),
        })
    } else if has("thermostat") {
        Some(ExposeInfo {
            kind: DeviceKind::Thermostat,
            brightness: false,
            color: false,
            color_temperature: false,
            sensors: Vec::new(),
            battery: has("battery") || has("batteryLow"),
            action: has("action"),
            name,
            thermostat: Some(thermostat_options(options)),
            cover: None,
        })
    } else if has("light") {
        Some(ExposeInfo {
            kind: DeviceKind::Light,
            brightness: light_brightness(options),
            color: light_option(options, "color"),
            color_temperature: light_option(options, "colorTemperature"),
            sensors: Vec::new(),
            battery: false,
            action: has("action"),
            name,
            thermostat: None,
            cover: None,
        })
    } else if has("switch") {
        Some(ExposeInfo {
            kind: DeviceKind::Switch,
            brightness: false,
            color: false,
            color_temperature: false,
            sensors: Vec::new(),
            battery: false,
            action: has("action"),
            name,
            thermostat: None,
            cover: None,
        })
    } else {
        let (sensors, battery) = sensor_items(items, options);
        if !sensors.is_empty() {
            Some(ExposeInfo {
                kind: DeviceKind::Sensor,
                brightness: false,
                color: false,
                color_temperature: false,
                sensors,
                battery,
                action: has("action"),
                name,
                thermostat: None,
                cover: None,
            })
        } else if has("action") {
            Some(ExposeInfo {
                kind: DeviceKind::Button,
                brightness: false,
                color: false,
                color_temperature: false,
                sensors: Vec::new(),
                battery: false,
                action: true,
                name,
                thermostat: None,
                cover: None,
            })
        } else {
            None
        }
    }
}

const SENSOR_ITEMS: &[(&str, SensorKind)] = &[
    ("temperature", SensorKind::Temperature),
    ("humidity", SensorKind::Humidity),
    ("illuminance", SensorKind::Illuminance),
    ("motion", SensorKind::Motion),
    ("occupancy", SensorKind::Occupancy),
    ("contact", SensorKind::Contact),
    ("waterLeak", SensorKind::Leak),
    ("leak", SensorKind::Leak),
    ("smoke", SensorKind::Smoke),
    ("carbonMonoxide", SensorKind::CarbonMonoxide),
    ("co2", SensorKind::CarbonDioxide),
    ("carbonDioxide", SensorKind::CarbonDioxide),
    ("pm25", SensorKind::AirQuality),
    ("pm2_5", SensorKind::AirQuality),
    ("pm10", SensorKind::AirQuality),
    ("voc", SensorKind::AirQuality),
    ("tvoc", SensorKind::AirQuality),
];

fn sensor_items(items: &[Value], options: Option<&Value>) -> (Vec<SensorKind>, bool) {
    let has = |name: &str| items.iter().any(|item| item.as_str() == Some(name));
    let diagnostic = |name: &str| {
        options
            .and_then(|options| options.get(name))
            .and_then(|options| options.get("diagnostic"))
            .and_then(Value::as_bool)
            .unwrap_or(false)
    };
    let mut sensors = Vec::new();
    for (item, kind) in SENSOR_ITEMS {
        if has(item) && !diagnostic(item) && !sensors.contains(kind) {
            sensors.push(*kind);
        }
    }
    let battery = has("battery") || has("batteryLow");
    (sensors, battery)
}

/// Custom services include `exposes` and `options` directly in the status entry.
fn inline_expose_info(device: &Value) -> Option<ExposeInfo> {
    let exposes = device.get("exposes")?.as_array()?;
    let has = |name: &str| exposes.iter().any(|item| item.as_str() == Some(name));
    let options = device.get("options");
    if has("cover") {
        Some(ExposeInfo {
            kind: DeviceKind::Cover,
            brightness: false,
            color: false,
            color_temperature: false,
            sensors: Vec::new(),
            battery: false,
            action: has("action"),
            name: None,
            thermostat: None,
            cover: Some(cover_options(options)),
        })
    } else if has("thermostat") {
        Some(ExposeInfo {
            kind: DeviceKind::Thermostat,
            brightness: false,
            color: false,
            color_temperature: false,
            sensors: Vec::new(),
            battery: has("battery") || has("batteryLow"),
            action: has("action"),
            name: None,
            thermostat: Some(thermostat_options(options)),
            cover: None,
        })
    } else if has("light") {
        Some(ExposeInfo {
            kind: DeviceKind::Light,
            brightness: light_brightness(options),
            color: light_option(options, "color"),
            color_temperature: light_option(options, "colorTemperature"),
            sensors: Vec::new(),
            battery: false,
            action: has("action"),
            name: None,
            thermostat: None,
            cover: None,
        })
    } else if has("switch") {
        Some(ExposeInfo {
            kind: DeviceKind::Switch,
            brightness: false,
            color: false,
            color_temperature: false,
            sensors: Vec::new(),
            battery: false,
            action: has("action"),
            name: None,
            thermostat: None,
            cover: None,
        })
    } else {
        let (sensors, battery) = sensor_items(exposes, options);
        if !sensors.is_empty() {
            Some(ExposeInfo {
                kind: DeviceKind::Sensor,
                brightness: false,
                color: false,
                color_temperature: false,
                sensors,
                battery,
                action: has("action"),
                name: None,
                thermostat: None,
                cover: None,
            })
        } else if has("action") {
            Some(ExposeInfo {
                kind: DeviceKind::Button,
                brightness: false,
                color: false,
                color_temperature: false,
                sensors: Vec::new(),
                battery: false,
                action: true,
                name: None,
                thermostat: None,
                cover: None,
            })
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn endpoint(raw: &str) -> Endpoint {
        Endpoint::parse(raw).expect("valid endpoint")
    }

    #[test]
    fn discovers_action_only_remotes_as_buttons_without_losing_switches() {
        let mut discovery = Discovery::default();
        discovery.apply(
            "homed",
            "homed/status/zigbee",
            r#"{"names":false,"devices":[
                {"active":true,"discovery":true,"ieeeAddress":"remote","name":"Пульт"},
                {"active":true,"discovery":true,"ieeeAddress":"aa","name":"Лампа"},
                {"active":true,"discovery":true,"ieeeAddress":"bb","name":"Выключатель"}
            ]}"#
            .as_bytes(),
        );
        discovery.apply(
            "homed",
            "homed/expose/zigbee/remote",
            br#"{"1":{"items":["action"]},"2":{"items":["action"]},"3":{"items":["action"]},"4":{"items":["action"]},"common":{"items":["battery","linkQuality"]}}"#,
        );
        discovery.apply(
            "homed",
            "homed/expose/zigbee/aa",
            br#"{"common":{"items":["switch","action","temperature"],"options":{"action":{"enum":["singleClick","doubleClick"]}}}}"#,
        );
        discovery.apply(
            "homed",
            "homed/expose/zigbee/bb",
            br#"{"1":{"items":["switch"],"options":{"name":"Left"}},"2":{"items":["switch"],"options":{"name":"Right"}},"41":{"items":["action"],"options":{"name":"Left"}},"42":{"items":["action"],"options":{"name":"Right"}},"51":{"items":["action"],"options":{"name":"Both"}},"common":{"items":["temperature"],"options":{"temperature":{"diagnostic":true}}}}"#,
        );
        let devices = discovery.devices();
        let rows: Vec<(&str, String, DeviceKind)> = devices
            .iter()
            .map(|device| {
                (
                    device.name.as_str(),
                    device.endpoint.to_string(),
                    device.kind,
                )
            })
            .collect();
        assert_eq!(
            rows,
            vec![
                ("Лампа", "zigbee/aa".to_string(), DeviceKind::Switch),
                (
                    "Выключатель Left",
                    "zigbee/bb/1".to_string(),
                    DeviceKind::Switch
                ),
                (
                    "Выключатель Right",
                    "zigbee/bb/2".to_string(),
                    DeviceKind::Switch
                ),
                (
                    "Пульт",
                    "zigbee/remote/buttons".to_string(),
                    DeviceKind::Button
                ),
            ]
        );
        let remote = devices
            .iter()
            .find(|device| device.endpoint.to_string() == "zigbee/remote/buttons")
            .expect("remote group");
        let members: Vec<String> = remote
            .buttons
            .iter()
            .map(|member| format!("{}:{}", member.index, member.source))
            .collect();
        assert_eq!(
            members,
            vec![
                "1:zigbee/remote/1".to_string(),
                "2:zigbee/remote/2".to_string(),
                "3:zigbee/remote/3".to_string(),
                "4:zigbee/remote/4".to_string(),
            ]
        );
    }

    #[test]
    fn discovers_light_and_switch_with_discovery_enabled() {
        let mut discovery = Discovery::default();
        assert!(discovery.apply(
            "homed",
            "homed/status/custom",
            br#"{
                "names": false,
                "devices": [
                    {
                        "active": true,
                        "discovery": true,
                        "cloud": false,
                        "exposes": ["light"],
                        "id": "yeelight-device-1",
                        "name": "Loggia lamp",
                        "options": {"light": ["level", "color"]},
                        "real": true
                    }
                ]
            }"#,
        ));
        assert!(discovery.apply(
            "homed",
            "homed/status/zigbee",
            br#"{
                "names": false,
                "devices": [
                    {
                        "active": true,
                        "discovery": true,
                        "ieeeAddress": "54:ef:44:10:01:6e:d5:d6",
                        "name": "Aqara switch"
                    },
                    {
                        "active": true,
                        "discovery": true,
                        "ieeeAddress": "40:30:59:ff:fe:76:c6:b3",
                        "name": "Wardrobe contact"
                    },
                    {
                        "active": true,
                        "discovery": false,
                        "ieeeAddress": "54:ef:44:10:01:70:5d:1e",
                        "name": "Pantry switch"
                    }
                ]
            }"#,
        ));
        assert!(discovery.apply(
            "homed",
            "homed/expose/zigbee/54:ef:44:10:01:6e:d5:d6",
            br#"{"common":{"items":["switch","action","temperature"],"options":{}}}"#,
        ));
        assert!(discovery.apply(
            "homed",
            "homed/expose/zigbee/40:30:59:ff:fe:76:c6:b3",
            br#"{"common":{"items":["battery","contact","linkQuality"],"options":{}}}"#,
        ));

        let devices = discovery.devices();
        assert_eq!(
            devices
                .iter()
                .map(|device| (
                    device.name.as_str(),
                    device.endpoint.to_string(),
                    device.kind,
                    device.brightness
                ))
                .collect::<Vec<_>>(),
            vec![
                (
                    "Loggia lamp",
                    "custom/yeelight-device-1".to_string(),
                    DeviceKind::Light,
                    Some(true)
                ),
                (
                    "Wardrobe contact",
                    "zigbee/40:30:59:ff:fe:76:c6:b3".to_string(),
                    DeviceKind::Sensor,
                    None
                ),
                (
                    "Aqara switch",
                    "zigbee/54:ef:44:10:01:6e:d5:d6".to_string(),
                    DeviceKind::Switch,
                    None
                ),
            ]
        );
        assert!(discovery.named_services().is_empty());
    }

    #[test]
    fn uses_expose_topic_for_light_brightness_and_falls_back_to_inline_status() {
        let mut discovery = Discovery::default();
        // Zigbee light: kind and options only in the expose topic.
        discovery.apply(
            "homed",
            "homed/status/zigbee",
            br#"{"names":false,"devices":[{"active":true,"discovery":true,"ieeeAddress":"aa:bb","name":"Lamp"}]}"#,
        );
        discovery.apply(
            "homed",
            "homed/expose/zigbee/aa:bb",
            br#"{"common":{"items":["light"],"options":{"light":["level","colorTemperature"]}}}"#,
        );
        // Custom light without an expose message: inline exposes/options.
        discovery.apply(
            "homed",
            "homed/status/custom",
            br#"{"names":false,"devices":[{"active":true,"discovery":true,"id":"lamp-2","name":"Strip","exposes":["light"],"options":{"light":["color"]}}]}"#,
        );

        let devices = discovery.devices();
        assert_eq!(devices.len(), 2);
        let zigbee = devices
            .iter()
            .find(|d| d.endpoint.to_string() == "zigbee/aa:bb")
            .expect("zigbee light");
        assert_eq!(zigbee.kind, DeviceKind::Light);
        assert_eq!(zigbee.brightness, Some(true));
        assert_eq!(zigbee.color, Some(false));
        assert_eq!(zigbee.color_temperature, Some(true));
        let custom = devices
            .iter()
            .find(|d| d.endpoint.to_string() == "custom/lamp-2")
            .expect("custom light");
        assert_eq!(custom.brightness, Some(false));
        assert_eq!(custom.color, Some(true));
        assert_eq!(custom.color_temperature, Some(false));
    }

    #[test]
    fn skips_inactive_disabled_and_unsupported_devices() {
        let mut discovery = Discovery::default();
        discovery.apply(
            "homed",
            "homed/status/zigbee",
            br#"{"names":false,"devices":[
                {"active":false,"discovery":true,"ieeeAddress":"01","name":"Disabled"},
                {"active":true,"discovery":false,"ieeeAddress":"02","name":"No discovery"},
                {"active":true,"discovery":true,"ieeeAddress":"03","name":"Sensor"}
            ]}"#,
        );
        discovery.apply(
            "homed",
            "homed/expose/zigbee/01",
            br#"{"common":{"items":["switch"]}}"#,
        );
        discovery.apply(
            "homed",
            "homed/expose/zigbee/02",
            br#"{"common":{"items":["switch"]}}"#,
        );
        discovery.apply(
            "homed",
            "homed/expose/zigbee/03",
            br#"{"common":{"items":["energy","power"]}}"#,
        );
        assert!(discovery.devices().is_empty());

        // Multi-endpoint switches: each switch sub-endpoint is discovered.
        discovery.apply(
            "homed",
            "homed/status/zigbee",
            br#"{"names":false,"devices":[{"active":true,"discovery":true,"ieeeAddress":"04","name":"Two-gang"}]}"#,
        );
        discovery.apply(
            "homed",
            "homed/expose/zigbee/04",
            br#"{"1":{"items":["switch"],"options":{"name":"Left"}},"2":{"items":["switch"],"options":{"name":"Right"}},"41":{"items":["action"]},"common":{"items":["temperature"],"options":{"temperature":{"diagnostic":true}}}}"#,
        );
        let devices = discovery.devices();
        assert_eq!(
            devices
                .iter()
                .map(|device| (device.name.as_str(), device.endpoint.to_string()))
                .collect::<Vec<_>>(),
            vec![
                ("Two-gang Left", "zigbee/04/1".to_string()),
                ("Two-gang Right", "zigbee/04/2".to_string()),
            ]
        );
        // A channel removed from the expose payload disappears.
        discovery.apply(
            "homed",
            "homed/expose/zigbee/04",
            br#"{"1":{"items":["switch"],"options":{"name":"Left"}},"common":{"items":["temperature"],"options":{"temperature":{"diagnostic":true}}}}"#,
        );
        assert_eq!(
            discovery
                .devices()
                .iter()
                .map(|device| device.endpoint.to_string())
                .collect::<Vec<_>>(),
            vec!["zigbee/04/1".to_string()]
        );
    }

    #[test]
    fn replaces_service_snapshot_and_skips_services_with_names_true() {
        let mut discovery = Discovery::default();
        discovery.apply(
            "homed",
            "homed/status/zigbee",
            br#"{"names":true,"devices":[{"active":true,"discovery":true,"ieeeAddress":"aa","name":"Lamp"}]}"#,
        );
        discovery.apply(
            "homed",
            "homed/expose/zigbee/aa",
            br#"{"common":{"items":["switch"]}}"#,
        );
        assert!(discovery.devices().is_empty());
        assert_eq!(discovery.named_services(), vec!["zigbee".to_string()]);

        let mut discovery = Discovery::default();
        discovery.apply(
            "homed",
            "homed/status/custom",
            br#"{"names":false,"devices":[{"active":true,"discovery":true,"id":"a","name":"A","exposes":["switch"]}]}"#,
        );
        assert_eq!(discovery.devices().len(), 1);
        // Second retained/updated status without the flag removes the device.
        discovery.apply(
            "homed",
            "homed/status/custom",
            br#"{"names":false,"devices":[{"active":true,"discovery":false,"id":"a","name":"A","exposes":["switch"]}]}"#,
        );
        assert!(discovery.devices().is_empty());
    }

    #[test]
    fn deduplicates_names_and_ignores_unrelated_malformed_messages() {
        let mut discovery = Discovery::default();
        assert!(!discovery.apply("homed", "homed/fd/custom/a", b"{}"));
        assert!(!discovery.apply("other", "homed/status/custom", b"{}"));
        assert!(!discovery.apply("homed", "homed/status/custom", b"not json"));
        assert!(!discovery.apply("homed", "homed/status/web", br#"{"dashboards":[]}"#));
        discovery.apply(
            "homed",
            "homed/status/custom",
            br#"{"names":false,"devices":[{"active":true,"discovery":true,"id":"a","name":"Lamp","exposes":["switch"]}]}"#,
        );
        discovery.apply(
            "homed",
            "homed/status/zigbee",
            br#"{"names":false,"devices":[{"active":true,"discovery":true,"ieeeAddress":"aa","name":"Lamp"}]}"#,
        );
        discovery.apply(
            "homed",
            "homed/expose/zigbee/aa",
            br#"{"common":{"items":["switch"]}}"#,
        );
        let devices = discovery.devices();
        assert_eq!(devices.len(), 2);
        assert_eq!(devices[0].name, "Lamp");
        assert_eq!(devices[1].name, "Lamp 2");
        // Endpoint keys stay intact after name disambiguation.
        assert_eq!(devices[1].endpoint, endpoint("zigbee/aa"));
    }

    #[test]
    fn explicit_devices_override_name_and_kind_but_do_not_select_devices() {
        let mut discovery = Discovery::default();
        discovery.apply(
            "homed",
            "homed/status/zigbee",
            br#"{"names":false,"devices":[
                {"active":true,"discovery":true,"ieeeAddress":"aa","name":"Loggia lamp"},
                {"active":true,"discovery":false,"ieeeAddress":"bb","name":"Hidden"}
            ]}"#,
        );
        discovery.apply(
            "homed",
            "homed/expose/zigbee/aa",
            br#"{"common":{"items":["switch"]}}"#,
        );
        let overrides = vec![
            DeviceConfig {
                name: "Aqara switch".to_string(),
                endpoint: endpoint("zigbee/aa"),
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
            },
            DeviceConfig {
                name: "Hidden override".to_string(),
                endpoint: endpoint("zigbee/bb"),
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
            },
        ];
        let devices = discovery.devices_with_overrides(&overrides);
        assert_eq!(devices.len(), 1);
        assert_eq!(devices[0].name, "Aqara switch");
        assert_eq!(devices[0].endpoint, endpoint("zigbee/aa"));
    }

    #[test]
    fn discovers_cover_exposes_as_window_covering_and_garage() {
        let mut discovery = Discovery::default();
        discovery.apply(
            "homed",
            "homed/status/zigbee",
            r#"{"names":false,"devices":[{"active":true,"discovery":true,"id":"shutter-1","name":"Штора"},{"active":true,"discovery":true,"id":"garage-1","name":"Ворота"}]}"#.as_bytes(),
        );
        discovery.apply(
            "homed",
            "homed/expose/zigbee/shutter-1",
            br#"{"common":{"items":["cover"],"options":{"cover":"shutter"}}}"#,
        );
        discovery.apply(
            "homed",
            "homed/expose/zigbee/garage-1",
            br#"{"common":{"items":["cover"],"options":{"cover":"garage","invertCover":true}}}"#,
        );
        let devices = discovery.devices();
        assert_eq!(devices.len(), 2);
        let shutter = devices
            .iter()
            .find(|device| device.name == "Штора")
            .expect("shutter device");
        assert_eq!(shutter.kind, DeviceKind::Cover);
        assert_eq!(shutter.cover_options().kind, CoverKind::WindowCovering);
        assert!(!shutter.cover_options().invert);
        let garage = devices
            .iter()
            .find(|device| device.name == "Ворота")
            .expect("garage device");
        assert_eq!(garage.kind, DeviceKind::Cover);
        assert_eq!(garage.cover_options().kind, CoverKind::GarageDoorOpener);
        assert!(garage.cover_options().invert);
    }

    #[test]
    fn discovers_inline_custom_cover_expose() {
        let mut discovery = Discovery::default();
        discovery.apply(
            "homed",
            "homed/status/custom",
            r#"{"names":false,"devices":[{"active":true,"discovery":true,"id":"mock-cover-1","name":"Тест штора","exposes":["cover"],"options":{"cover":"blind"}}]}"#.as_bytes(),
        );
        let devices = discovery.devices();
        assert_eq!(devices.len(), 1);
        assert_eq!(devices[0].kind, DeviceKind::Cover);
        assert_eq!(devices[0].cover_options().kind, CoverKind::WindowCovering);
        assert!(!devices[0].cover_options().invert);
    }

    #[test]
    fn discovers_thermostat_expose_with_range_modes_and_battery() {
        let mut discovery = Discovery::default();
        discovery.apply(
            "homed",
            "homed/status/zigbee",
            r#"{"names":false,"devices":[{"active":true,"discovery":true,"id":"trv-1","name":"Термостат"}]}"#.as_bytes(),
        );
        discovery.apply(
            "homed",
            "homed/expose/zigbee/trv-1",
            r#"{"common":{"items":["battery","thermostat","linkQuality"],"options":{"runningStatus":true,"systemMode":{"enum":["off","auto","heat"],"type":"select"},"targetTemperature":{"max":35,"min":4,"step":0.5,"type":"number","unit":"°C"}}}}"#.as_bytes(),
        );
        let devices = discovery.devices();
        assert_eq!(devices.len(), 1);
        assert_eq!(devices[0].kind, DeviceKind::Thermostat);
        assert!(devices[0].sensors.is_empty());
        assert_eq!(devices[0].battery, Some(true));
        let options = devices[0].thermostat_options();
        assert_eq!(options.min, 4.0);
        assert_eq!(options.max, 35.0);
        assert_eq!(options.step, 0.5);
        assert_eq!(
            options.modes,
            vec![
                ThermostatMode::Off,
                ThermostatMode::Auto,
                ThermostatMode::Heat
            ]
        );
    }

    #[test]
    fn discovers_air_quality_exposes_as_one_air_quality_sensor() {
        let mut discovery = Discovery::default();
        discovery.apply(
            "homed",
            "homed/status/custom",
            r#"{"names":false,"devices":[{"active":true,"discovery":true,"id":"mock-air-1","name":"Тест качество воздуха"}]}"#.as_bytes(),
        );
        discovery.apply(
            "homed",
            "homed/expose/custom/mock-air-1",
            br#"{"common":{"items":["pm25","pm10","voc"]}}"#,
        );
        let devices = discovery.devices();
        assert_eq!(devices.len(), 1);
        assert_eq!(devices[0].kind, DeviceKind::Sensor);
        assert_eq!(devices[0].sensors, vec![SensorKind::AirQuality]);
        assert_eq!(devices[0].battery, Some(false));
    }

    #[test]
    fn discovers_sensor_exposes_with_battery_and_skips_diagnostics() {
        let mut discovery = Discovery::default();
        discovery.apply(
            "homed",
            "homed/status/zigbee",
            r#"{"names":false,"devices":[
                {"active":true,"discovery":true,"ieeeAddress":"aa","name":"Открытие шкаф"},
                {"active":true,"discovery":true,"ieeeAddress":"bb","name":"Датчик температуры"},
                {"active":true,"discovery":true,"ieeeAddress":"cc","name":"Выключатель"}
            ]}"#
            .as_bytes(),
        );
        discovery.apply(
            "homed",
            "homed/expose/zigbee/aa",
            br#"{"common":{
                "items":["battery","batteryLow","contact","linkQuality","tamper"],
                "options":{
                    "battery":{"type":"sensor","unit":"%"},
                    "contact":{"type":"binary","class":"door"}
                }
            }}"#,
        );
        discovery.apply(
            "homed",
            "homed/expose/zigbee/bb",
            br#"{"common":{
                "items":["battery","temperature","humidity"],
                "options":{
                    "temperature":{"class":"temperature","diagnostic":true},
                    "humidity":{"class":"humidity"}
                }
            }}"#,
        );
        discovery.apply(
            "homed",
            "homed/expose/zigbee/cc",
            br#"{"common":{
                "items":["temperature"],
                "options":{"temperature":{"class":"temperature","diagnostic":true}}
            }}"#,
        );

        let devices = discovery.devices();
        assert_eq!(devices.len(), 2);
        let contact = devices
            .iter()
            .find(|device| device.endpoint == endpoint("zigbee/aa"))
            .expect("contact sensor");
        assert_eq!(contact.kind, DeviceKind::Sensor);
        assert_eq!(contact.sensors, vec![SensorKind::Contact]);
        assert_eq!(contact.battery, Some(true));
        assert!(contact.battery_enabled());
        assert!(!contact.brightness_enabled());

        let humidity = devices
            .iter()
            .find(|device| device.endpoint == endpoint("zigbee/bb"))
            .expect("humidity sensor");
        assert_eq!(humidity.kind, DeviceKind::Sensor);
        assert_eq!(humidity.sensors, vec![SensorKind::Humidity]);
        assert_eq!(humidity.battery, Some(true));

        assert!(
            devices
                .iter()
                .all(|device| device.endpoint != endpoint("zigbee/cc")),
            "a diagnostic-only sensor must not create a device"
        );
    }
}
