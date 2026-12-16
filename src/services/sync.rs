//! Synchronisation rules between HomeKit and HOMEd.
//!
//! `SyncState` keeps a shadow copy of the HAP values of every configured
//! device. That copy is the loop guard:
//!
//! * a HAP change publishes one `td` command and updates the shadow;
//! * the `fd` echo of that command maps back to the same value and therefore
//!   produces no HAP update at all (and so cannot run the callback again);
//! * a `fd` change that differs from the shadow produces a HAP update, and
//!   `infra::hap` applies it without notifying the callback back to MQTT.

use std::collections::HashMap;

use serde_json::{json, Value};

use crate::domain::button;
use crate::domain::command::{
    Change, Command, CoverSetting, SensorSetting, Setting, ThermostatSetting,
};
use crate::domain::config::{DeviceConfig, DeviceKind, SensorKind};
use crate::domain::cover::{self, CoverKind, CoverOptions};
use crate::domain::endpoint::Endpoint;
use crate::domain::mapping;
use crate::domain::thermostat::{ThermostatMode, ThermostatOptions};
use crate::domain::zigbee;

#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct SensorShadow {
    temperature: Option<f64>,
    humidity: Option<f64>,
    illuminance: Option<f64>,
    motion: Option<bool>,
    occupancy: Option<bool>,
    contact: Option<bool>,
    leak: Option<bool>,
    smoke: Option<bool>,
    carbon_monoxide: Option<bool>,
    carbon_dioxide: Option<bool>,
    carbon_dioxide_level: Option<f64>,
    pm2_5: Option<f64>,
    pm10: Option<f64>,
    voc: Option<f64>,
    air_quality: Option<u8>,
    battery: Option<u8>,
    battery_low: Option<bool>,
    tamper: Option<bool>,
    fault: Option<bool>,
}

#[derive(Debug, Clone, Copy, Default)]
struct ThermostatShadow {
    current_temperature: Option<f64>,
    target_temperature: Option<f64>,
    system_mode: Option<ThermostatMode>,
    running: Option<bool>,
    current_state: Option<u8>,
}

#[derive(Debug, Clone, Copy, Default)]
struct CoverShadow {
    current_position: Option<u8>,
    target_position: Option<u8>,
    pending_target: Option<u8>,
    position_state: Option<u8>,
    current_door_state: Option<u8>,
    target_door_state: Option<u8>,
}

#[derive(Debug, Clone, Copy, Default)]
struct Shadow {
    on: Option<bool>,
    brightness: Option<u8>,
    hue: Option<u16>,
    saturation: Option<u8>,
    color_temperature: Option<u16>,
    color_mode: Option<bool>,
    /// Last RGB sent to HOMEd or received from it, to ignore our own fd echo.
    last_color: Option<mapping::Rgb>,
    sensor: SensorShadow,
    thermostat: ThermostatShadow,
    cover: CoverShadow,
}

#[derive(Debug, Clone)]
struct Device {
    kind: DeviceKind,
    brightness: bool,
    color: bool,
    color_temperature: bool,
    sensors: Vec<SensorKind>,
    battery: bool,
    thermostat: Option<ThermostatOptions>,
    cover: Option<CoverOptions>,
    ir_code: Option<String>,
    shadow: Shadow,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ButtonTarget {
    endpoint: Endpoint,
    index: u8,
}

pub struct SyncState {
    prefix: String,
    devices: HashMap<Endpoint, Device>,
    zigbee_permit_join: Option<Endpoint>,
    /// HOMEd fd source endpoints feeding button accessories.
    button_sources: HashMap<Endpoint, Vec<ButtonTarget>>,
}

impl SyncState {
    pub fn new(prefix: &str, devices: &[DeviceConfig]) -> Self {
        let zigbee_permit_join = devices
            .iter()
            .find(|device| zigbee::is_permit_join_endpoint(&device.endpoint))
            .map(|device| device.endpoint.clone());
        let mut button_sources: HashMap<Endpoint, Vec<ButtonTarget>> = HashMap::new();
        for device in devices
            .iter()
            .filter(|device| device.kind == DeviceKind::Button)
        {
            if device.buttons.is_empty() {
                let source = button::source_endpoint(&device.endpoint);
                button_sources
                    .entry(source)
                    .or_default()
                    .push(ButtonTarget {
                        endpoint: device.endpoint.clone(),
                        index: 0,
                    });
            } else {
                for member in &device.buttons {
                    button_sources
                        .entry(member.source.clone())
                        .or_default()
                        .push(ButtonTarget {
                            endpoint: device.endpoint.clone(),
                            index: member.index,
                        });
                }
            }
        }
        let devices = devices
            .iter()
            .map(|device| {
                (
                    device.endpoint.clone(),
                    Device {
                        kind: device.kind,
                        brightness: device.brightness_enabled(),
                        color: device.color_enabled(),
                        color_temperature: device.color_temperature_enabled(),
                        sensors: device.sensors().to_vec(),
                        battery: device.battery_enabled(),
                        thermostat: (device.kind == DeviceKind::Thermostat)
                            .then(|| device.thermostat_options()),
                        cover: (device.kind == DeviceKind::Cover).then(|| device.cover_options()),
                        ir_code: (device.kind == DeviceKind::IrButton)
                            .then(|| device.ir_code().unwrap_or_default().to_string()),
                        shadow: Shadow::default(),
                    },
                )
            })
            .collect();
        Self {
            prefix: prefix.to_string(),
            devices,
            zigbee_permit_join,
            button_sources,
        }
    }

    /// A change made through HomeKit: returns the `td` command to publish, if the
    /// value actually differs from the shadow state.
    pub fn from_hap(&mut self, change: &Change) -> Option<Command> {
        let is_permit_join = self.zigbee_permit_join.as_ref() == Some(&change.endpoint);
        let Some(device) = self.devices.get_mut(&change.endpoint) else {
            log::warn!(
                "ignoring HAP change for unknown endpoint {}",
                change.endpoint
            );
            return None;
        };
        if is_permit_join {
            let Setting::On(on) = change.setting else {
                log::warn!(
                    "ignoring non-On change for {} (Zigbee pairing switch)",
                    change.endpoint
                );
                return None;
            };
            if device.shadow.on == Some(on) {
                return None;
            }
            device.shadow.on = Some(on);
            return Some(Command {
                endpoint: change.endpoint.clone(),
                payload: zigbee::permit_join_command(on),
            });
        }
        if device.kind == DeviceKind::Button {
            log::warn!(
                "ignoring HAP change for {} (read-only button)",
                change.endpoint
            );
            return None;
        }
        if device.kind == DeviceKind::IrButton {
            return match change.setting {
                Setting::On(true) => {
                    let code = device.ir_code.clone().unwrap_or_default();
                    if code.is_empty() {
                        log::warn!("ignoring IR button {} without ir_code", change.endpoint);
                        return None;
                    }
                    Some(Command {
                        endpoint: change.endpoint.base(),
                        payload: json!({ "irCode": code }),
                    })
                }
                Setting::On(false) => None,
                _ => {
                    log::warn!("ignoring non-On change for {} (IR button)", change.endpoint);
                    None
                }
            };
        }
        let payload = match change.setting {
            Setting::On(on) => {
                if matches!(
                    device.kind,
                    DeviceKind::Sensor | DeviceKind::Thermostat | DeviceKind::Cover
                ) {
                    log::warn!(
                        "ignoring On change for {} (read-only device)",
                        change.endpoint
                    );
                    return None;
                }
                if device.shadow.on == Some(on) {
                    return None;
                }
                device.shadow.on = Some(on);
                mapping::command_on(on)
            }
            Setting::Brightness(percent) => {
                if device.kind != DeviceKind::Light || !device.brightness {
                    log::warn!(
                        "ignoring Brightness change for {} (not a light with brightness)",
                        change.endpoint
                    );
                    return None;
                }
                if device.shadow.brightness == Some(percent) {
                    return None;
                }
                device.shadow.brightness = Some(percent);
                mapping::command_brightness(i32::from(percent))
            }
            Setting::Hue(hue) => {
                if device.kind != DeviceKind::Light || !device.color {
                    log::warn!(
                        "ignoring Hue change for {} (not a light with colour)",
                        change.endpoint
                    );
                    return None;
                }
                let hue = hue % 360;
                if device.shadow.hue == Some(hue) && device.shadow.color_mode == Some(true) {
                    return None;
                }
                let saturation = device.shadow.saturation.unwrap_or(0);
                let rgb = mapping::hue_saturation_to_rgb(hue, saturation);
                device.shadow.hue = Some(hue);
                device.shadow.color_mode = Some(true);
                device.shadow.last_color = Some(rgb);
                with_off_guard(device.shadow, mapping::command_color(rgb))
            }
            Setting::Saturation(saturation) => {
                if device.kind != DeviceKind::Light || !device.color {
                    log::warn!(
                        "ignoring Saturation change for {} (not a light with colour)",
                        change.endpoint
                    );
                    return None;
                }
                let saturation = saturation.min(100);
                if device.shadow.saturation == Some(saturation)
                    && device.shadow.color_mode == Some(true)
                {
                    return None;
                }
                let hue = device.shadow.hue.unwrap_or(0);
                let rgb = mapping::hue_saturation_to_rgb(hue, saturation);
                device.shadow.saturation = Some(saturation);
                device.shadow.color_mode = Some(true);
                device.shadow.last_color = Some(rgb);
                with_off_guard(device.shadow, mapping::command_color(rgb))
            }
            Setting::ColorTemperature(mired) => {
                if device.kind != DeviceKind::Light || !device.color_temperature {
                    log::warn!(
                        "ignoring ColorTemperature change for {} (not a light with colour temperature)",
                        change.endpoint
                    );
                    return None;
                }
                let mired = mapping::clamp_mired(f64::from(mired));
                if device.shadow.color_temperature == Some(mired)
                    && device.shadow.color_mode == Some(false)
                {
                    return None;
                }
                device.shadow.color_temperature = Some(mired);
                device.shadow.color_mode = Some(false);
                with_off_guard(device.shadow, mapping::command_color_temperature(mired))
            }
            Setting::Sensor(_) => {
                log::warn!(
                    "ignoring sensor change for {} from HAP (read-only)",
                    change.endpoint
                );
                return None;
            }
            Setting::Thermostat(setting) => {
                if device.kind != DeviceKind::Thermostat {
                    log::warn!(
                        "ignoring thermostat change for {} (not a thermostat)",
                        change.endpoint
                    );
                    return None;
                }
                let options = device.thermostat.clone().unwrap_or_default();
                match setting {
                    ThermostatSetting::TargetTemperature(value) => {
                        let value = options.clamp_target(value);
                        if device.shadow.thermostat.target_temperature == Some(value) {
                            return None;
                        }
                        device.shadow.thermostat.target_temperature = Some(value);
                        json!({ "targetTemperature": value })
                    }
                    ThermostatSetting::TargetHeatingCoolingState(mode) => {
                        if !options.modes.contains(&mode) {
                            log::warn!(
                                "ignoring unsupported thermostat mode {mode:?} for {}",
                                change.endpoint
                            );
                            return None;
                        }
                        if device.shadow.thermostat.system_mode == Some(mode) {
                            return None;
                        }
                        device.shadow.thermostat.system_mode = Some(mode);
                        json!({ "systemMode": mode.as_homed() })
                    }
                    ThermostatSetting::CurrentTemperature(_)
                    | ThermostatSetting::CurrentHeatingCoolingState(_) => {
                        log::warn!(
                            "ignoring read-only thermostat change for {}",
                            change.endpoint
                        );
                        return None;
                    }
                }
            }
            Setting::Cover(setting) => {
                if device.kind != DeviceKind::Cover {
                    log::warn!(
                        "ignoring cover change for {} (not a cover)",
                        change.endpoint
                    );
                    return None;
                }
                let options = device.cover.clone().unwrap_or_default();
                match setting {
                    CoverSetting::TargetPosition(value) => {
                        if options.kind != CoverKind::WindowCovering {
                            log::warn!(
                                "ignoring TargetPosition for {} (not a WindowCovering)",
                                change.endpoint
                            );
                            return None;
                        }
                        let position = value.min(100);
                        let shadow = &mut device.shadow.cover;
                        if shadow.pending_target == Some(position)
                            || (shadow.current_position == Some(position)
                                && shadow.target_position == Some(position))
                        {
                            return None;
                        }
                        shadow.target_position = Some(position);
                        shadow.pending_target = Some(position);
                        json!({
                            "position": cover::cover_homed_position(position, options.invert)
                        })
                    }
                    CoverSetting::HoldPosition => {
                        if options.kind != CoverKind::WindowCovering {
                            log::warn!(
                                "ignoring HoldPosition for {} (not a WindowCovering)",
                                change.endpoint
                            );
                            return None;
                        }
                        device.shadow.cover.pending_target = None;
                        json!({ "cover": cover::CoverAction::Stop.as_homed() })
                    }
                    CoverSetting::TargetDoorState(value) => {
                        if options.kind != CoverKind::GarageDoorOpener {
                            log::warn!(
                                "ignoring TargetDoorState for {} (not a GarageDoorOpener)",
                                change.endpoint
                            );
                            return None;
                        }
                        let Some(action) = cover::garage_cover_command(value) else {
                            log::warn!(
                                "ignoring invalid TargetDoorState {value} for {}",
                                change.endpoint
                            );
                            return None;
                        };
                        if device.shadow.cover.target_door_state == Some(value) {
                            return None;
                        }
                        device.shadow.cover.target_door_state = Some(value);
                        json!({ "cover": action.as_homed() })
                    }
                    CoverSetting::CurrentPosition(_)
                    | CoverSetting::PositionState(_)
                    | CoverSetting::CurrentDoorState(_) => {
                        log::warn!("ignoring read-only cover change for {}", change.endpoint);
                        return None;
                    }
                }
            }
            Setting::Button { .. } => {
                log::warn!(
                    "ignoring button event for {} from HAP (read-only)",
                    change.endpoint
                );
                return None;
            }
        };
        Some(Command {
            endpoint: change.endpoint.clone(),
            payload,
        })
    }

    /// A HOMEd `fd` message or `status/zigbee` permit-join update: returns the
    /// HAP updates needed to follow it.
    pub fn from_mqtt(&mut self, topic: &str, payload: &[u8]) -> Vec<Change> {
        if let Some(endpoint) = self.zigbee_permit_join.clone() {
            if zigbee::is_status_topic(&self.prefix, topic) {
                let Some(permit_join) = zigbee::parse_permit_join_status(payload) else {
                    return Vec::new();
                };
                let Some(device) = self.devices.get_mut(&endpoint) else {
                    return Vec::new();
                };
                if device.shadow.on == Some(permit_join) {
                    return Vec::new();
                }
                device.shadow.on = Some(permit_join);
                return vec![Change {
                    endpoint,
                    setting: Setting::On(permit_join),
                }];
            }
        }
        let Some(endpoint) = Endpoint::parse_fd_topic(&self.prefix, topic) else {
            return Vec::new();
        };
        let value: Value = match serde_json::from_slice(payload) {
            Ok(value) => value,
            Err(error) => {
                log::warn!("ignoring malformed fd payload on {topic}: {error}");
                return Vec::new();
            }
        };
        let mut changes = Vec::new();
        let button_targets = self
            .button_sources
            .get(&endpoint)
            .cloned()
            .unwrap_or_default();
        if let Some(device) = self.devices.get_mut(&endpoint) {
            match device.kind {
                DeviceKind::Light => {
                    let state = mapping::parse_light_fd(&value);
                    if let Some(on) = state.on {
                        if device.shadow.on != Some(on) {
                            device.shadow.on = Some(on);
                            changes.push(Change {
                                endpoint: endpoint.clone(),
                                setting: Setting::On(on),
                            });
                        }
                    }
                    if device.brightness {
                        if let Some(brightness) = state.brightness {
                            if device.shadow.brightness != Some(brightness) {
                                device.shadow.brightness = Some(brightness);
                                changes.push(Change {
                                    endpoint: endpoint.clone(),
                                    setting: Setting::Brightness(brightness),
                                });
                            }
                        }
                    }
                    let mode = state.color_mode.or(device.shadow.color_mode);
                    let mode_changed = state.color_mode.is_some()
                        && device.shadow.color_mode.is_some()
                        && device.shadow.color_mode != state.color_mode;
                    if let Some(mode) = state.color_mode {
                        device.shadow.color_mode = Some(mode);
                    }
                    if device.color {
                        if let Some(rgb) = state.color {
                            let (hue, saturation) = mapping::rgb_to_hue_saturation(rgb);
                            // In CCT mode HOMEd still carries the last RGB colour;
                            // cache it for outgoing colour writes without emitting
                            // Hue/Saturation events that would switch Home's UI.
                            if mode != Some(false) {
                                let own_echo =
                                    !mode_changed && device.shadow.last_color == Some(rgb);
                                if !own_echo {
                                    if mode_changed || device.shadow.hue != Some(hue) {
                                        device.shadow.hue = Some(hue);
                                        changes.push(Change {
                                            endpoint: endpoint.clone(),
                                            setting: Setting::Hue(hue),
                                        });
                                    }
                                    if mode_changed || device.shadow.saturation != Some(saturation)
                                    {
                                        device.shadow.saturation = Some(saturation);
                                        changes.push(Change {
                                            endpoint: endpoint.clone(),
                                            setting: Setting::Saturation(saturation),
                                        });
                                    }
                                }
                                device.shadow.last_color = Some(rgb);
                            } else {
                                // Cache the lamp's last RGB colour for outgoing HAP
                                // colour writes while keeping Home on the CCT channel.
                                device.shadow.hue = Some(hue);
                                device.shadow.saturation = Some(saturation);
                            }
                        }
                    }
                    if device.color_temperature {
                        if let Some(mired) = state.color_temperature {
                            if mode != Some(true) {
                                if mode_changed || device.shadow.color_temperature != Some(mired) {
                                    device.shadow.color_temperature = Some(mired);
                                    changes.push(Change {
                                        endpoint: endpoint.clone(),
                                        setting: Setting::ColorTemperature(mired),
                                    });
                                }
                            } else {
                                device.shadow.color_temperature = Some(mired);
                            }
                        }
                    }
                }
                DeviceKind::Switch => {
                    if let Some(on) = mapping::parse_switch_fd(&value) {
                        if device.shadow.on != Some(on) {
                            device.shadow.on = Some(on);
                            changes.push(Change {
                                endpoint: endpoint.clone(),
                                setting: Setting::On(on),
                            });
                        }
                    }
                }
                DeviceKind::Sensor => {
                    push_sensor_changes(device, &endpoint, &value, &mut changes);
                }
                DeviceKind::Thermostat => {
                    push_thermostat_changes(device, &endpoint, &value, &mut changes);
                    push_sensor_changes(device, &endpoint, &value, &mut changes);
                }
                DeviceKind::Cover => {
                    push_cover_changes(device, &endpoint, &value, &mut changes);
                }
                DeviceKind::Button => {}
                DeviceKind::IrButton => {}
            }
        }
        if let Some(event) = mapping::parse_action(&value) {
            for target in button_targets {
                changes.push(Change {
                    endpoint: target.endpoint,
                    setting: Setting::Button {
                        index: target.index,
                        event,
                    },
                });
            }
        }
        changes
    }
}

fn push_cover_changes(
    device: &mut Device,
    endpoint: &Endpoint,
    payload: &Value,
    changes: &mut Vec<Change>,
) {
    let options = device.cover.clone().unwrap_or_default();
    let state = cover::parse_cover_fd(payload);
    let shadow = &mut device.shadow.cover;
    let push = |setting: CoverSetting, changes: &mut Vec<Change>| {
        changes.push(Change {
            endpoint: endpoint.clone(),
            setting: Setting::Cover(setting),
        });
    };
    match options.kind {
        CoverKind::WindowCovering => {
            if let Some(raw) = state.position {
                let position = cover::cover_hap_position(raw, options.invert);
                if shadow.current_position != Some(position) {
                    shadow.current_position = Some(position);
                    push(CoverSetting::CurrentPosition(position), changes);
                }
                if let Some(target) = shadow.pending_target {
                    if position == target {
                        shadow.pending_target = None;
                        if shadow.target_position != Some(position) {
                            shadow.target_position = Some(position);
                            push(CoverSetting::TargetPosition(position), changes);
                        }
                        if shadow.position_state != Some(2) {
                            shadow.position_state = Some(2);
                            push(CoverSetting::PositionState(2), changes);
                        }
                    } else {
                        // 0 = decreasing, 1 = increasing.
                        let position_state = if target > position { 1 } else { 0 };
                        if shadow.position_state != Some(position_state) {
                            shadow.position_state = Some(position_state);
                            push(CoverSetting::PositionState(position_state), changes);
                        }
                    }
                } else {
                    if shadow.target_position != Some(position) {
                        shadow.target_position = Some(position);
                        push(CoverSetting::TargetPosition(position), changes);
                    }
                    if shadow.position_state != Some(2) {
                        shadow.position_state = Some(2);
                        push(CoverSetting::PositionState(2), changes);
                    }
                }
            }
            if state.action == Some(cover::CoverAction::Stop) {
                shadow.pending_target = None;
                if let Some(current) = shadow.current_position {
                    if shadow.target_position != Some(current) {
                        shadow.target_position = Some(current);
                        push(CoverSetting::TargetPosition(current), changes);
                    }
                }
                if shadow.position_state != Some(2) {
                    shadow.position_state = Some(2);
                    push(CoverSetting::PositionState(2), changes);
                }
            }
        }
        CoverKind::GarageDoorOpener => {
            if let Some(action) = state.action {
                if let Some(target) = cover::garage_target_door_state(action) {
                    if shadow.target_door_state != Some(target) {
                        shadow.target_door_state = Some(target);
                        push(CoverSetting::TargetDoorState(target), changes);
                    }
                }
            }
            if let Some(current) =
                cover::garage_door_state(state.action, state.position, shadow.target_door_state)
            {
                if shadow.current_door_state != Some(current) {
                    shadow.current_door_state = Some(current);
                    push(CoverSetting::CurrentDoorState(current), changes);
                }
            }
        }
    }
}

fn push_thermostat_changes(
    device: &mut Device,
    endpoint: &Endpoint,
    payload: &Value,
    changes: &mut Vec<Change>,
) {
    let options = device.thermostat.clone().unwrap_or_default();
    let state = mapping::parse_thermostat_fd(payload);
    let shadow = &mut device.shadow.thermostat;
    let push = |setting: ThermostatSetting, changes: &mut Vec<Change>| {
        changes.push(Change {
            endpoint: endpoint.clone(),
            setting: Setting::Thermostat(setting),
        });
    };
    if let Some(value) = state.current_temperature {
        if shadow.current_temperature != Some(value) {
            shadow.current_temperature = Some(value);
            push(ThermostatSetting::CurrentTemperature(value), changes);
        }
    }
    if let Some(value) = state.target_temperature {
        let value = options.clamp_range(value);
        if shadow.target_temperature != Some(value) {
            shadow.target_temperature = Some(value);
            push(ThermostatSetting::TargetTemperature(value), changes);
        }
    }
    if let Some(mode) = state.system_mode {
        if shadow.system_mode != Some(mode) {
            shadow.system_mode = Some(mode);
            push(ThermostatSetting::TargetHeatingCoolingState(mode), changes);
        }
    }
    if let Some(running) = state.running {
        shadow.running = Some(running);
    }
    if (state.system_mode.is_some() || state.running.is_some()) && shadow.system_mode.is_some() {
        let mode = shadow.system_mode.unwrap_or(ThermostatMode::Off);
        let running = shadow.running.unwrap_or(false);
        let current = options.current_state(mode, running);
        if shadow.current_state != Some(current) {
            shadow.current_state = Some(current);
            push(
                ThermostatSetting::CurrentHeatingCoolingState(current),
                changes,
            );
        }
    }
}

fn push_sensor_changes(
    device: &mut Device,
    endpoint: &Endpoint,
    payload: &Value,
    changes: &mut Vec<Change>,
) {
    let state = mapping::parse_sensor_fd(payload);
    let shadow = &mut device.shadow.sensor;
    let push = |setting: SensorSetting, changes: &mut Vec<Change>| {
        changes.push(Change {
            endpoint: endpoint.clone(),
            setting: Setting::Sensor(setting),
        });
    };
    if device.sensors.contains(&SensorKind::Temperature) {
        if let Some(value) = state.temperature {
            if shadow.temperature != Some(value) {
                shadow.temperature = Some(value);
                push(SensorSetting::Temperature(value), changes);
            }
        }
    }
    if device.sensors.contains(&SensorKind::Humidity) {
        if let Some(value) = state.humidity {
            if shadow.humidity != Some(value) {
                shadow.humidity = Some(value);
                push(SensorSetting::Humidity(value), changes);
            }
        }
    }
    if device.sensors.contains(&SensorKind::Illuminance) {
        if let Some(value) = state.illuminance {
            if shadow.illuminance != Some(value) {
                shadow.illuminance = Some(value);
                push(SensorSetting::Illuminance(value), changes);
            }
        }
    }
    if device.sensors.contains(&SensorKind::Motion) {
        if let Some(value) = state.motion {
            if shadow.motion != Some(value) {
                shadow.motion = Some(value);
                push(SensorSetting::Motion(value), changes);
            }
        }
    }
    if device.sensors.contains(&SensorKind::Occupancy) {
        if let Some(value) = state.occupancy {
            if shadow.occupancy != Some(value) {
                shadow.occupancy = Some(value);
                push(SensorSetting::Occupancy(value), changes);
            }
        }
    }
    if device.sensors.contains(&SensorKind::Contact) {
        if let Some(value) = state.contact {
            if shadow.contact != Some(value) {
                shadow.contact = Some(value);
                push(SensorSetting::Contact(value), changes);
            }
        }
    }
    if device.sensors.contains(&SensorKind::Leak) {
        if let Some(value) = state.leak {
            if shadow.leak != Some(value) {
                shadow.leak = Some(value);
                push(SensorSetting::Leak(value), changes);
            }
        }
    }
    if device.sensors.contains(&SensorKind::Smoke) {
        if let Some(value) = state.smoke {
            if shadow.smoke != Some(value) {
                shadow.smoke = Some(value);
                push(SensorSetting::Smoke(value), changes);
            }
        }
    }
    if device.sensors.contains(&SensorKind::CarbonMonoxide) {
        if let Some(value) = state.carbon_monoxide {
            if shadow.carbon_monoxide != Some(value) {
                shadow.carbon_monoxide = Some(value);
                push(SensorSetting::CarbonMonoxide(value), changes);
            }
        }
    }
    if device.sensors.contains(&SensorKind::CarbonDioxide) {
        if let Some(level) = state.carbon_dioxide {
            let detected = level >= mapping::CO2_ALERT_PPM;
            if shadow.carbon_dioxide_level != Some(level) {
                shadow.carbon_dioxide_level = Some(level);
                push(SensorSetting::CarbonDioxideLevel(level), changes);
            }
            if shadow.carbon_dioxide != Some(detected) {
                shadow.carbon_dioxide = Some(detected);
                push(SensorSetting::CarbonDioxideDetected(detected), changes);
            }
        }
    }
    if device.sensors.contains(&SensorKind::AirQuality) {
        if let Some(value) = state.pm2_5 {
            if shadow.pm2_5 != Some(value) {
                shadow.pm2_5 = Some(value);
                push(SensorSetting::Pm2_5(value), changes);
            }
        }
        if let Some(value) = state.pm10 {
            if shadow.pm10 != Some(value) {
                shadow.pm10 = Some(value);
                push(SensorSetting::Pm10(value), changes);
            }
        }
        if let Some(value) = state.voc {
            if shadow.voc != Some(value) {
                shadow.voc = Some(value);
                push(SensorSetting::Voc(value), changes);
            }
        }
        if state.pm2_5.is_some() || state.pm10.is_some() || state.voc.is_some() {
            if let Some(category) =
                mapping::air_quality_category(shadow.pm2_5, shadow.pm10, shadow.voc)
            {
                if shadow.air_quality != Some(category) {
                    shadow.air_quality = Some(category);
                    push(SensorSetting::AirQuality(category), changes);
                }
            }
        }
    }
    if device.battery {
        if let Some(level) = state.battery {
            if shadow.battery != Some(level) {
                shadow.battery = Some(level);
                push(SensorSetting::Battery(level), changes);
            }
        }
        let low = state
            .battery_low
            .or_else(|| state.battery.map(|level| level < 20));
        if let Some(low) = low {
            if shadow.battery_low != Some(low) {
                shadow.battery_low = Some(low);
                push(SensorSetting::BatteryLow(low), changes);
            }
        }
    }
    if let Some(tamper) = state.tamper {
        if shadow.tamper != Some(tamper) {
            shadow.tamper = Some(tamper);
            push(SensorSetting::Tamper(tamper), changes);
        }
    }
    if let Some(fault) = state.fault {
        if shadow.fault != Some(fault) {
            shadow.fault = Some(fault);
            push(SensorSetting::Fault(fault), changes);
        }
    }
}

/// Adding colour to a Yeelight can turn it on; preserve the current off state
/// (and level) when sending a colour command while HOMEd reports the light off.
fn with_off_guard(shadow: Shadow, mut payload: Value) -> Value {
    if shadow.on == Some(false) {
        payload["status"] = json!("off");
        if let Some(percent) = shadow.brightness {
            payload["level"] = json!(mapping::brightness_level_from_percent(i32::from(percent)));
        }
    }
    payload
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::command::ButtonEvent;
    use crate::domain::config::{ButtonMember, Config};
    use crate::domain::cover::{CoverKind, CoverOptions};
    use serde_json::json;

    fn config() -> Config {
        let config: Config =
            toml::from_str(include_str!("../../config.example.toml")).expect("example config");
        config.validate().expect("example config is valid");
        config
    }

    fn endpoint(config: &Config, index: usize) -> Endpoint {
        config.devices[index].endpoint.clone()
    }

    fn on(endpoint: &Endpoint, value: bool) -> Change {
        Change {
            endpoint: endpoint.clone(),
            setting: Setting::On(value),
        }
    }

    fn brightness(endpoint: &Endpoint, value: u8) -> Change {
        Change {
            endpoint: endpoint.clone(),
            setting: Setting::Brightness(value),
        }
    }

    fn fd(endpoint: &Endpoint) -> String {
        endpoint.fd_topic("homed")
    }

    #[test]
    fn initial_fd_state_becomes_hap_updates() {
        let config = config();
        let mut sync = SyncState::new(&config.mqtt.prefix, &config.devices);
        let light = endpoint(&config, 0);
        let switch = endpoint(&config, 1);

        let updates = sync.from_mqtt(
            &fd(&light),
            br#"{"color":[250,242,255],"colorTemperature":357,"level":128,"status":"on"}"#,
        );
        assert_eq!(updates, vec![on(&light, true), brightness(&light, 50)]);

        let updates = sync.from_mqtt(&fd(&switch), br#"{"status":"off","temperature":25}"#);
        assert_eq!(updates, vec![on(&switch, false)]);

        // Repeating the same state produces nothing.
        assert!(sync
            .from_mqtt(&fd(&switch), br#"{"status":"off"}"#)
            .is_empty());
    }

    #[test]
    fn hap_write_produces_one_command_and_the_fd_echo_produces_nothing() {
        let config = config();
        let mut sync = SyncState::new(&config.mqtt.prefix, &config.devices);
        let light = endpoint(&config, 0);
        sync.from_mqtt(&fd(&light), br#"{"status":"off","level":128}"#);

        let command = sync.from_hap(&on(&light, true)).expect("On must be sent");
        assert_eq!(
            command,
            Command {
                endpoint: light.clone(),
                payload: json!({ "status": "on" }),
            }
        );
        // hap-rs fires callbacks even for an unchanged value; a repeat must not republish.
        assert_eq!(sync.from_hap(&on(&light, true)), None);

        // HOMEd echoes the command back: no HAP update, hence no callback and no loop.
        let echo = sync.from_mqtt(&fd(&light), br#"{"status":"on","level":128}"#);
        assert!(
            echo.is_empty(),
            "echo must not become a HAP update: {echo:?}"
        );

        let command = sync
            .from_hap(&brightness(&light, 20))
            .expect("Brightness must be sent");
        assert_eq!(command.payload, json!({ "level": 51 }));
        let echo = sync.from_mqtt(&fd(&light), br#"{"status":"on","level":51}"#);
        assert!(
            echo.is_empty(),
            "brightness echo must not become a HAP update: {echo:?}"
        );
    }

    #[test]
    fn fd_echo_with_rounded_level_does_not_reapply() {
        let config = config();
        let mut sync = SyncState::new(&config.mqtt.prefix, &config.devices);
        let light = endpoint(&config, 0);
        sync.from_mqtt(&fd(&light), br#"{"status":"on","level":0}"#);

        let command = sync.from_hap(&brightness(&light, 50)).expect("command");
        assert_eq!(command.payload, json!({ "level": 128 }));

        // 127 and 128 both map to 50%: neither is a change.
        assert!(sync
            .from_mqtt(&fd(&light), br#"{"status":"on","level":127}"#)
            .is_empty());
        assert!(sync
            .from_mqtt(&fd(&light), br#"{"status":"on","level":128}"#)
            .is_empty());
    }

    #[test]
    fn external_fd_change_produces_only_hap_updates() {
        let config = config();
        let mut sync = SyncState::new(&config.mqtt.prefix, &config.devices);
        let light = endpoint(&config, 0);
        sync.from_mqtt(&fd(&light), br#"{"status":"off","level":0}"#);

        let updates = sync.from_mqtt(&fd(&light), br#"{"status":"on","level":184}"#);
        assert_eq!(updates, vec![on(&light, true), brightness(&light, 72)]);
        assert!(sync
            .from_mqtt(&fd(&light), br#"{"status":"on","level":184}"#)
            .is_empty());
    }

    #[test]
    fn ignores_unknown_malformed_and_non_fd_messages() {
        let config = config();
        let mut sync = SyncState::new(&config.mqtt.prefix, &config.devices);
        let light = endpoint(&config, 0);
        let switch = endpoint(&config, 1);

        assert!(sync
            .from_mqtt("homed/fd/custom/unknown-device", br#"{"status":"on"}"#)
            .is_empty());
        assert!(sync
            .from_mqtt("other/fd/custom/yeelight-device-1", br#"{"status":"on"}"#)
            .is_empty());
        assert!(sync.from_mqtt(&fd(&light), b"not json").is_empty());
        assert!(sync
            .from_mqtt(&fd(&light), br#"{"status":"toggle"}"#)
            .is_empty());
        assert!(sync
            .from_mqtt("homed/td/custom/yeelight-device-1", b"{}")
            .is_empty());

        // A switch ignores a level field and a light ignores unknown fields.
        let updates = sync.from_mqtt(&fd(&switch), br#"{"status":"on","level":184}"#);
        assert_eq!(updates, vec![on(&switch, true)]);
        let updates = sync.from_mqtt(&fd(&light), br#"{"status":"on","mystery":1}"#);
        assert_eq!(updates, vec![on(&light, true)]);
    }

    #[test]
    fn light_without_brightness_ignores_brightness() {
        let mut config = config();
        config.devices[0].brightness = Some(false);
        let light = endpoint(&config, 0);
        let mut sync = SyncState::new(&config.mqtt.prefix, &config.devices);

        let updates = sync.from_mqtt(&fd(&light), br#"{"status":"on","level":184}"#);
        assert_eq!(updates, vec![on(&light, true)]);
        assert_eq!(sync.from_hap(&brightness(&light, 50)), None);
    }

    #[test]
    fn ignores_hap_changes_for_unknown_endpoints_and_switches_brightness() {
        let config = config();
        let mut sync = SyncState::new(&config.mqtt.prefix, &config.devices);
        let unknown = Endpoint::parse("custom/missing").expect("valid endpoint");
        let switch = endpoint(&config, 1);

        assert_eq!(sync.from_hap(&on(&unknown, true)), None);
        assert_eq!(sync.from_hap(&brightness(&switch, 50)), None);
        assert_eq!(sync.from_hap(&brightness(&unknown, 50)), None);
    }

    fn colour_config() -> Config {
        let mut config = config();
        config.devices[0].color = Some(true);
        config.devices[0].color_temperature = Some(true);
        config
    }

    fn setting(endpoint: &Endpoint, setting: Setting) -> Change {
        Change {
            endpoint: endpoint.clone(),
            setting,
        }
    }

    #[test]
    fn colour_state_and_colour_temperature_map_in_both_directions() {
        let config = colour_config();
        let light = endpoint(&config, 0);
        let mut sync = SyncState::new(&config.mqtt.prefix, &config.devices);

        // CCT mode: HOMEd still carries the last RGB colour, but only
        // ColorTemperature is reported to HAP.
        let updates = sync.from_mqtt(
            &fd(&light),
            br#"{"color":[250,242,255],"colorMode":false,"colorTemperature":357,"level":128,"status":"on"}"#,
        );
        assert_eq!(
            updates,
            vec![
                on(&light, true),
                brightness(&light, 50),
                setting(&light, Setting::ColorTemperature(357)),
            ]
        );
        assert!(sync
            .from_mqtt(
                &fd(&light),
                br#"{"color":[250,242,255],"colorMode":false,"colorTemperature":357,"level":128,"status":"on"}"#
            )
            .is_empty());

        // HOMEd switches to RGB red.
        let updates = sync.from_mqtt(
            &fd(&light),
            br#"{"color":[255,0,0],"colorMode":true,"colorTemperature":357,"level":128,"status":"on"}"#,
        );
        assert_eq!(
            updates,
            vec![
                setting(&light, Setting::Hue(0)),
                setting(&light, Setting::Saturation(100)),
            ]
        );

        // HAP writes a new hue: one td command, and its fd echo changes nothing.
        let hue = setting(&light, Setting::Hue(120));
        let command = sync.from_hap(&hue).expect("colour must be sent");
        assert_eq!(command.payload, json!({ "color": [0, 255, 0] }));
        assert_eq!(sync.from_hap(&hue), None);
        let echo = sync.from_mqtt(
            &fd(&light),
            br#"{"color":[0,255,0],"colorMode":true,"colorTemperature":357,"level":128,"status":"on"}"#,
        );
        assert!(echo.is_empty(), "colour echo must not re-apply: {echo:?}");

        // HAP writes a colour temperature: command + no-op echo.
        let temperature = setting(&light, Setting::ColorTemperature(300));
        let command = sync
            .from_hap(&temperature)
            .expect("colour temperature must be sent");
        assert_eq!(command.payload, json!({ "colorTemperature": 300 }));
        assert_eq!(sync.from_hap(&temperature), None);
        let echo = sync.from_mqtt(
            &fd(&light),
            br#"{"color":[0,255,0],"colorMode":false,"colorTemperature":300,"level":128,"status":"on"}"#,
        );
        assert!(
            echo.is_empty(),
            "colour temperature echo must not re-apply: {echo:?}"
        );

        // External change of colour temperature in CCT mode becomes one HAP update.
        let updates = sync.from_mqtt(
            &fd(&light),
            br#"{"color":[0,255,0],"colorMode":false,"colorTemperature":250,"level":128,"status":"on"}"#,
        );
        assert_eq!(
            updates,
            vec![setting(&light, Setting::ColorTemperature(250))]
        );
    }

    #[test]
    fn colour_commands_keep_an_off_light_off_and_are_ignored_without_capability() {
        let colour = colour_config();
        let light = endpoint(&colour, 0);
        let mut sync = SyncState::new(&colour.mqtt.prefix, &colour.devices);
        sync.from_mqtt(
            &fd(&light),
            br#"{"color":[250,242,255],"colorMode":false,"colorTemperature":357,"level":0,"status":"off"}"#,
        );
        let command = sync
            .from_hap(&setting(&light, Setting::ColorTemperature(300)))
            .expect("colour temperature command");
        assert_eq!(
            command.payload,
            json!({ "colorTemperature": 300, "status": "off", "level": 0 })
        );
        let command = sync
            .from_hap(&setting(&light, Setting::Hue(120)))
            .expect("colour command");
        assert_eq!(
            command.payload,
            json!({ "color": [242, 255, 242], "status": "off", "level": 0 })
        );

        let mut plain = config();
        plain.devices[0].color = Some(false);
        plain.devices[0].color_temperature = Some(false);
        let light = endpoint(&plain, 0);
        let mut sync = SyncState::new(&plain.mqtt.prefix, &plain.devices);
        assert_eq!(sync.from_hap(&setting(&light, Setting::Hue(120))), None);
        assert_eq!(
            sync.from_hap(&setting(&light, Setting::Saturation(50))),
            None
        );
        assert_eq!(
            sync.from_hap(&setting(&light, Setting::ColorTemperature(300))),
            None
        );
        let updates = sync.from_mqtt(
            &fd(&light),
            br#"{"color":[255,0,0],"colorMode":true,"colorTemperature":300,"level":128,"status":"on"}"#,
        );
        assert_eq!(updates, vec![on(&light, true), brightness(&light, 50)]);
    }

    fn sensor(endpoint: &Endpoint, setting: SensorSetting) -> Change {
        Change {
            endpoint: endpoint.clone(),
            setting: Setting::Sensor(setting),
        }
    }

    fn sensor_config(sensors: Vec<SensorKind>, battery: bool) -> Config {
        let mut config = config();
        config.devices = vec![DeviceConfig {
            name: "Датчик".to_string(),
            endpoint: Endpoint::parse("zigbee/sensor").expect("endpoint"),
            kind: DeviceKind::Sensor,
            brightness: None,
            color: None,
            color_temperature: None,
            switch_kind: None,
            sensors,
            battery: Some(battery),
            ir_code: None,
            buttons: Vec::new(),
            thermostat: None,
            cover: None,
        }];
        config
    }

    #[test]
    fn sensor_fd_is_read_only_and_loop_guarded() {
        let config = sensor_config(vec![SensorKind::Contact], true);
        let device = endpoint(&config, 0);
        let mut sync = SyncState::new(&config.mqtt.prefix, &config.devices);

        let payload = br#"{"battery":100,"batteryLow":false,"contact":false,"linkQuality":200,"tamper":false}"#;
        assert_eq!(
            sync.from_mqtt(&fd(&device), payload),
            vec![
                sensor(&device, SensorSetting::Contact(false)),
                sensor(&device, SensorSetting::Battery(100)),
                sensor(&device, SensorSetting::BatteryLow(false)),
                sensor(&device, SensorSetting::Tamper(false)),
            ]
        );
        assert!(sync.from_mqtt(&fd(&device), payload).is_empty());

        assert_eq!(
            sync.from_mqtt(&fd(&device), br#"{"contact":true}"#),
            vec![sensor(&device, SensorSetting::Contact(true))]
        );
        assert_eq!(sync.from_hap(&on(&device, true)), None);
        assert_eq!(
            sync.from_hap(&sensor(&device, SensorSetting::Contact(false))),
            None
        );
    }

    fn cover_config(kind: CoverKind, invert: bool) -> Config {
        let mut config = config();
        config.devices = vec![DeviceConfig {
            name: "Штора".to_string(),
            endpoint: Endpoint::parse("custom/mock-cover-1").expect("endpoint"),
            kind: DeviceKind::Cover,
            brightness: None,
            color: None,
            color_temperature: None,
            switch_kind: None,
            sensors: Vec::new(),
            battery: None,
            ir_code: None,
            buttons: Vec::new(),
            thermostat: None,
            cover: Some(CoverOptions { kind, invert }),
        }];
        config
    }

    #[test]
    fn window_covering_fd_and_hap_round_trip_with_position_state() {
        let config = cover_config(CoverKind::WindowCovering, true);
        let device = endpoint(&config, 0);
        let mut sync = SyncState::new(&config.mqtt.prefix, &config.devices);
        let cover = |setting: CoverSetting| Change {
            endpoint: device.clone(),
            setting: Setting::Cover(setting),
        };

        // Raw HOMEd position 60 with invertCover = true becomes HAP 40.
        let payload = br#"{"cover":"close","position":60}"#;
        assert_eq!(
            sync.from_mqtt(&fd(&device), payload),
            vec![
                cover(CoverSetting::CurrentPosition(40)),
                cover(CoverSetting::TargetPosition(40)),
                cover(CoverSetting::PositionState(2)),
            ]
        );
        assert!(sync.from_mqtt(&fd(&device), payload).is_empty());

        let command = sync
            .from_hap(&cover(CoverSetting::TargetPosition(70)))
            .expect("target position must be sent");
        assert_eq!(command.payload, json!({ "position": 30 }));
        assert_eq!(
            sync.from_hap(&cover(CoverSetting::TargetPosition(70))),
            None
        );
        // HOMEd echoes the raw position: HAP current catches up with the target.
        assert_eq!(
            sync.from_mqtt(&fd(&device), br#"{"position":30}"#),
            vec![cover(CoverSetting::CurrentPosition(70))]
        );

        let command = sync
            .from_hap(&cover(CoverSetting::HoldPosition))
            .expect("stop command must be sent");
        assert_eq!(command.payload, json!({ "cover": "stop" }));
        assert_eq!(
            sync.from_mqtt(&fd(&device), br#"{"cover":"stop","position":50}"#),
            vec![
                cover(CoverSetting::CurrentPosition(50)),
                cover(CoverSetting::TargetPosition(50)),
            ]
        );
        assert_eq!(
            sync.from_hap(&cover(CoverSetting::CurrentPosition(50))),
            None
        );
        assert_eq!(sync.from_hap(&cover(CoverSetting::PositionState(1))), None);
    }

    #[test]
    fn garage_door_fd_and_hap_round_trip() {
        let config = cover_config(CoverKind::GarageDoorOpener, false);
        let device = endpoint(&config, 0);
        let mut sync = SyncState::new(&config.mqtt.prefix, &config.devices);
        let cover = |setting: CoverSetting| Change {
            endpoint: device.clone(),
            setting: Setting::Cover(setting),
        };

        let payload = br#"{"cover":"close","position":0}"#;
        assert_eq!(
            sync.from_mqtt(&fd(&device), payload),
            vec![
                cover(CoverSetting::TargetDoorState(1)),
                cover(CoverSetting::CurrentDoorState(1)),
            ]
        );
        assert!(sync.from_mqtt(&fd(&device), payload).is_empty());

        let command = sync
            .from_hap(&cover(CoverSetting::TargetDoorState(0)))
            .expect("open command must be sent");
        assert_eq!(command.payload, json!({ "cover": "open" }));
        assert_eq!(
            sync.from_hap(&cover(CoverSetting::TargetDoorState(0))),
            None
        );
        assert_eq!(
            sync.from_mqtt(&fd(&device), br#"{"cover":"open","position":100}"#),
            vec![cover(CoverSetting::CurrentDoorState(0))]
        );

        let command = sync
            .from_hap(&cover(CoverSetting::TargetDoorState(1)))
            .expect("close command must be sent");
        assert_eq!(command.payload, json!({ "cover": "close" }));
        assert_eq!(
            sync.from_mqtt(&fd(&device), br#"{"cover":"stop","position":50}"#),
            vec![cover(CoverSetting::CurrentDoorState(4))]
        );
        assert_eq!(
            sync.from_hap(&cover(CoverSetting::TargetDoorState(2))),
            None
        );
        assert_eq!(
            sync.from_hap(&cover(CoverSetting::CurrentDoorState(0))),
            None
        );
    }

    #[test]
    fn thermostat_fd_and_hap_round_trip_with_loop_guard() {
        let mut config = config();
        config.devices = vec![DeviceConfig {
            name: "Термостат".to_string(),
            endpoint: Endpoint::parse("zigbee/trv").expect("endpoint"),
            kind: DeviceKind::Thermostat,
            brightness: None,
            color: None,
            color_temperature: None,
            switch_kind: None,
            sensors: Vec::new(),
            battery: Some(true),
            ir_code: None,
            buttons: Vec::new(),
            thermostat: Some(ThermostatOptions {
                min: 4.0,
                max: 35.0,
                step: 0.5,
                modes: vec![
                    ThermostatMode::Off,
                    ThermostatMode::Heat,
                    ThermostatMode::Auto,
                ],
            }),
            cover: None,
        }];
        let device = endpoint(&config, 0);
        let mut sync = SyncState::new(&config.mqtt.prefix, &config.devices);
        let thermostat = |setting: ThermostatSetting| Change {
            endpoint: device.clone(),
            setting: Setting::Thermostat(setting),
        };

        let payload = br#"{"battery":100,"running":true,"systemMode":"heat","targetTemperature":24.5,"temperature":23.8}"#;
        assert_eq!(
            sync.from_mqtt(&fd(&device), payload),
            vec![
                thermostat(ThermostatSetting::CurrentTemperature(23.8)),
                thermostat(ThermostatSetting::TargetTemperature(24.5)),
                thermostat(ThermostatSetting::TargetHeatingCoolingState(
                    ThermostatMode::Heat
                )),
                thermostat(ThermostatSetting::CurrentHeatingCoolingState(1)),
                sensor(&device, SensorSetting::Battery(100)),
                sensor(&device, SensorSetting::BatteryLow(false)),
            ]
        );
        assert!(sync.from_mqtt(&fd(&device), payload).is_empty());

        // Snapping 24.7 to 24.5 matches the current shadow setpoint, so no
        // duplicate command is sent.
        assert_eq!(
            sync.from_hap(&thermostat(ThermostatSetting::TargetTemperature(24.7))),
            None
        );
        let command = sync
            .from_hap(&thermostat(ThermostatSetting::TargetTemperature(25.0)))
            .expect("target temperature must be sent");
        assert_eq!(command.payload, json!({ "targetTemperature": 25.0 }));
        assert_eq!(
            sync.from_hap(&thermostat(ThermostatSetting::TargetTemperature(25.0))),
            None
        );
        let command = sync
            .from_hap(&thermostat(ThermostatSetting::TargetHeatingCoolingState(
                ThermostatMode::Auto,
            )))
            .expect("system mode must be sent");
        assert_eq!(command.payload, json!({ "systemMode": "auto" }));
        assert_eq!(
            sync.from_hap(&thermostat(ThermostatSetting::TargetHeatingCoolingState(
                ThermostatMode::Cool
            ))),
            None
        );
        assert_eq!(
            sync.from_hap(&thermostat(ThermostatSetting::CurrentTemperature(25.0))),
            None
        );
        let updates = sync.from_mqtt(
            &fd(&device),
            br#"{"running":false,"systemMode":"off","targetTemperature":25.0}"#,
        );
        assert_eq!(
            updates,
            vec![
                thermostat(ThermostatSetting::TargetHeatingCoolingState(
                    ThermostatMode::Off
                )),
                thermostat(ThermostatSetting::CurrentHeatingCoolingState(0)),
            ]
        );
    }

    #[test]
    fn sensor_air_quality_emits_densities_and_worst_category() {
        let config = sensor_config(vec![SensorKind::AirQuality], false);
        let device = endpoint(&config, 0);
        let mut sync = SyncState::new(&config.mqtt.prefix, &config.devices);

        assert_eq!(
            sync.from_mqtt(&fd(&device), br#"{"pm25":18.5,"pm10":30,"voc":180}"#),
            vec![
                sensor(&device, SensorSetting::Pm2_5(18.5)),
                sensor(&device, SensorSetting::Pm10(30.0)),
                sensor(&device, SensorSetting::Voc(180.0)),
                sensor(&device, SensorSetting::AirQuality(2)),
            ]
        );
        // Partial updates keep the other densities in the shadow and only
        // emit what changed (including a changed overall category).
        assert_eq!(
            sync.from_mqtt(&fd(&device), br#"{"voc":500}"#),
            vec![
                sensor(&device, SensorSetting::Voc(500.0)),
                sensor(&device, SensorSetting::AirQuality(4)),
            ]
        );
        assert!(sync.from_mqtt(&fd(&device), br#"{"pm25":18.5}"#).is_empty());
    }

    #[test]
    fn sensor_values_cover_metrics_thresholds_and_battery_fallback() {
        let config = sensor_config(
            vec![
                SensorKind::Temperature,
                SensorKind::Humidity,
                SensorKind::CarbonDioxide,
            ],
            true,
        );
        let device = endpoint(&config, 0);
        let mut sync = SyncState::new(&config.mqtt.prefix, &config.devices);

        assert_eq!(
            sync.from_mqtt(
                &fd(&device),
                br#"{"temperature":24.5,"humidity":50.0,"co2":800,"battery":15}"#
            ),
            vec![
                sensor(&device, SensorSetting::Temperature(24.5)),
                sensor(&device, SensorSetting::Humidity(50.0)),
                sensor(&device, SensorSetting::CarbonDioxideLevel(800.0)),
                sensor(&device, SensorSetting::CarbonDioxideDetected(false)),
                sensor(&device, SensorSetting::Battery(15)),
                sensor(&device, SensorSetting::BatteryLow(true)),
            ]
        );
        assert_eq!(
            sync.from_mqtt(&fd(&device), br#"{"co2":1200}"#),
            vec![
                sensor(&device, SensorSetting::CarbonDioxideLevel(1200.0)),
                sensor(&device, SensorSetting::CarbonDioxideDetected(true)),
            ]
        );
        assert_eq!(
            sync.from_mqtt(&fd(&device), br#"{"temperature":-300}"#),
            vec![sensor(&device, SensorSetting::Temperature(-270.0))]
        );
        assert_eq!(
            sync.from_mqtt(&fd(&device), br#"{"temperature":150,"status":"on"}"#),
            vec![sensor(&device, SensorSetting::Temperature(100.0))]
        );
    }

    #[test]
    fn sensor_ignores_properties_not_listed_in_config() {
        let config = sensor_config(vec![SensorKind::Motion], false);
        let device = endpoint(&config, 0);
        let mut sync = SyncState::new(&config.mqtt.prefix, &config.devices);
        assert_eq!(
            sync.from_mqtt(
                &fd(&device),
                br#"{"temperature":25,"humidity":40,"battery":100,"motion":true}"#
            ),
            vec![sensor(&device, SensorSetting::Motion(true))]
        );
        assert_eq!(
            sync.from_mqtt(&fd(&device), br#"{"motion":false}"#),
            vec![sensor(&device, SensorSetting::Motion(false))]
        );
    }

    #[test]
    fn button_action_events_repeat_and_common_action_shares_fd_with_switch() {
        let base = |name: &str, raw: &str, kind: DeviceKind| DeviceConfig {
            name: name.to_string(),
            endpoint: Endpoint::parse(raw).expect("endpoint"),
            kind,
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
        };
        let mut remote = base("Пульт", "zigbee/remote/buttons", DeviceKind::Button);
        remote.buttons = vec![
            ButtonMember {
                source: Endpoint::parse("zigbee/remote/1").expect("endpoint"),
                index: 1,
            },
            ButtonMember {
                source: Endpoint::parse("zigbee/remote/2").expect("endpoint"),
                index: 2,
            },
        ];
        let devices = vec![
            remote,
            base("Выключатель", "zigbee/aa", DeviceKind::Switch),
            base("Выключатель Кнопка", "zigbee/aa/button", DeviceKind::Button),
        ];
        let remote = devices[0].endpoint.clone();
        let switch = devices[1].endpoint.clone();
        let common_button = devices[2].endpoint.clone();
        let mut sync = SyncState::new("homed", &devices);

        let single = vec![setting(
            &remote,
            Setting::Button {
                index: 1,
                event: ButtonEvent::SinglePress,
            },
        )];
        assert_eq!(
            sync.from_mqtt("homed/fd/zigbee/remote/1", br#"{"action":"singleClick"}"#),
            single
        );
        // Repeated presses of the same button are new events, not state echoes.
        assert_eq!(
            sync.from_mqtt("homed/fd/zigbee/remote/1", br#"{"action":"singleClick"}"#),
            single
        );
        assert_eq!(
            sync.from_mqtt("homed/fd/zigbee/remote/2", br#"{"action":"hold"}"#),
            vec![setting(
                &remote,
                Setting::Button {
                    index: 2,
                    event: ButtonEvent::LongPress,
                }
            )]
        );

        assert_eq!(
            sync.from_mqtt(
                "homed/fd/zigbee/aa",
                br#"{"status":"on","action":"doubleClick"}"#
            ),
            vec![
                on(&switch, true),
                setting(
                    &common_button,
                    Setting::Button {
                        index: 0,
                        event: ButtonEvent::DoublePress,
                    }
                ),
            ]
        );
        assert_eq!(sync.from_hap(&on(&common_button, true)), None);
        assert_eq!(
            sync.from_hap(&setting(
                &remote,
                Setting::Button {
                    index: 1,
                    event: ButtonEvent::SinglePress,
                }
            )),
            None
        );
    }

    #[test]
    fn ir_button_sends_ir_code_to_base_endpoint() {
        let mut config = config();
        let ir_endpoint =
            Endpoint::parse("zigbee/b0:e8:e8:ff:fe:44:7c:06/ir-tv-on").expect("virtual endpoint");
        config.devices = vec![DeviceConfig {
            name: "ТВ включить".to_string(),
            endpoint: ir_endpoint.clone(),
            kind: DeviceKind::IrButton,
            brightness: None,
            color: None,
            color_temperature: None,
            switch_kind: None,
            sensors: Vec::new(),
            battery: None,
            ir_code: Some(" ABC= ".to_string()),
            buttons: Vec::new(),
            thermostat: None,
            cover: None,
        }];
        let mut sync = SyncState::new("homed", &config.devices);

        let command = sync.from_hap(&on(&ir_endpoint, true)).expect("ir command");
        assert_eq!(
            command.endpoint.to_string(),
            "zigbee/b0:e8:e8:ff:fe:44:7c:06"
        );
        assert_eq!(command.payload, json!({ "irCode": "ABC=" }));
        // The tile is reset to off by main, so repeated presses must send again.
        assert!(sync.from_hap(&on(&ir_endpoint, true)).is_some());
        assert_eq!(sync.from_hap(&on(&ir_endpoint, false)), None);
        assert_eq!(sync.from_hap(&brightness(&ir_endpoint, 50)), None);
        assert!(sync
            .from_mqtt(&fd(&command.endpoint), br#"{"irCode":"ABC="}"#)
            .is_empty());
    }

    #[test]
    fn zigbee_permit_join_switch_maps_between_status_and_command() {
        let devices = vec![zigbee::permit_join_device()];
        let endpoint = devices[0].endpoint.clone();
        let mut sync = SyncState::new("homed", &devices);

        assert_eq!(
            sync.from_mqtt(
                "homed/status/zigbee",
                br#"{"permitJoin":false,"devices":[]}"#
            ),
            vec![on(&endpoint, false)]
        );
        assert!(sync
            .from_mqtt("homed/status/zigbee", br#"{"permitJoin":false}"#)
            .is_empty());

        let command = sync
            .from_hap(&on(&endpoint, true))
            .expect("permit join command");
        assert_eq!(command.endpoint, endpoint);
        assert_eq!(
            command.payload,
            json!({ "action": "setPermitJoin", "enabled": true })
        );
        assert_eq!(sync.from_hap(&on(&endpoint, true)), None);
        assert!(sync
            .from_mqtt("homed/status/zigbee", br#"{"permitJoin":true}"#)
            .is_empty());
        assert_eq!(
            sync.from_mqtt("homed/status/zigbee", br#"{"permitJoin":false}"#),
            vec![on(&endpoint, false)]
        );
        assert_eq!(sync.from_hap(&brightness(&endpoint, 50)), None);
        assert!(sync
            .from_mqtt("homed/status/zigbee", b"not json")
            .is_empty());
    }
}
