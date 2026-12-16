//! Pure conversions between HOMEd `fd`/`td` JSON and HAP characteristic values.
//!
//! HOMEd `level` is 0..=255 while HAP Brightness is 0..=100; `status` is
//! `"on"`/`"off"`/`"toggle"` and `fd` only carries the settled states.

use serde_json::{json, Value};

use crate::domain::command::ButtonEvent;
use crate::domain::thermostat::ThermostatMode;

pub const MAX_LEVEL: u16 = 255;
pub const MAX_BRIGHTNESS: i32 = 100;
/// HOMEd `colorTemperature` is in mired; this is the range used by the lamps.
pub const MIN_MIRED: u16 = 153;
pub const MAX_MIRED: u16 = 370;

/// An RGB colour triplet, each component 0..=255.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

/// A parsed light `fd` payload: `on`, `brightness` (HAP percent 0..=100) and
/// optional colour fields (RGB, colour mode, colour temperature in mired).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LightState {
    pub on: Option<bool>,
    pub brightness: Option<u8>,
    pub color_mode: Option<bool>,
    pub color: Option<Rgb>,
    pub color_temperature: Option<u16>,
}

/// HOMEd `level` (0..=255) to HAP Brightness percent (0..=100):
/// `round(level * 100 / 255)`.
pub fn brightness_percent_from_level(level: f64) -> u8 {
    let clamped = level.round().clamp(0.0, f64::from(MAX_LEVEL)) as u16;
    ((clamped * 100 + 127) / MAX_LEVEL) as u8
}

/// HAP Brightness percent (0..=100) to HOMEd `level` (0..=255):
/// `round(percent * 2.55)`.
pub fn brightness_level_from_percent(percent: i32) -> u8 {
    let clamped = percent.clamp(0, MAX_BRIGHTNESS) as u16;
    ((clamped * 255 + 50) / 100) as u8
}

/// Parses a HOMEd `action` event string into a HAP button event.
pub fn parse_action(payload: &Value) -> Option<ButtonEvent> {
    match payload.get("action")?.as_str()? {
        "singleClick" => Some(ButtonEvent::SinglePress),
        "doubleClick" => Some(ButtonEvent::DoublePress),
        "hold" | "longClick" | "longPress" | "holdClick" => Some(ButtonEvent::LongPress),
        _ => None,
    }
}

/// Parses `status` from an `fd` payload. `toggle` is a command, not a state, so it yields `None`.
pub fn parse_on_status(payload: &Value) -> Option<bool> {
    match payload.get("status")?.as_str()? {
        "on" => Some(true),
        "off" => Some(false),
        _ => None,
    }
}

/// Parsed values of a sensor `fd` payload. Values not present in the payload
/// are `None`; the sync layer only applies fields supported by the device.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct SensorState {
    /// Temperature in °C.
    pub temperature: Option<f64>,
    /// Relative humidity in %.
    pub humidity: Option<f64>,
    /// Ambient illuminance in lux.
    pub illuminance: Option<f64>,
    pub motion: Option<bool>,
    pub occupancy: Option<bool>,
    /// HOMEd `contact`: true = open, false = closed.
    pub contact: Option<bool>,
    pub leak: Option<bool>,
    pub smoke: Option<bool>,
    pub carbon_monoxide: Option<bool>,
    /// CO2 concentration in ppm.
    pub carbon_dioxide: Option<f64>,
    /// PM2.5 density in µg/m³.
    pub pm2_5: Option<f64>,
    /// PM10 density in µg/m³.
    pub pm10: Option<f64>,
    /// Volatile organic compound density in µg/m³.
    pub voc: Option<f64>,
    /// Battery level in % (rounded to 0..=100).
    pub battery: Option<u8>,
    pub battery_low: Option<bool>,
    pub tamper: Option<bool>,
    pub fault: Option<bool>,
}

/// CO2 concentration (ppm) at/above which the CarbonDioxideSensor reports
/// "abnormal" (`CarbonDioxideDetected = 1`).
pub const CO2_ALERT_PPM: f64 = 1000.0;

/// Parses a read-only sensor `fd` payload; unknown fields are ignored and all
/// values are clamped to their HAP ranges.
///
/// HOMEd exposes binary `contact` as true = open (see homed-web `expose.js`:
/// `contact ? 'open' : 'closed'`), which maps to HAP ContactSensorState 1.
pub fn parse_sensor_fd(payload: &Value) -> SensorState {
    SensorState {
        temperature: payload
            .get("temperature")
            .and_then(Value::as_f64)
            .map(|value| value.clamp(-270.0, 100.0)),
        humidity: payload
            .get("humidity")
            .and_then(Value::as_f64)
            .map(|value| value.clamp(0.0, 100.0)),
        illuminance: payload
            .get("illuminance")
            .and_then(Value::as_f64)
            .map(|value| value.clamp(0.0001, 100000.0)),
        motion: payload.get("motion").and_then(parse_bool),
        occupancy: payload.get("occupancy").and_then(parse_bool),
        contact: payload.get("contact").and_then(parse_bool),
        leak: payload
            .get("waterLeak")
            .or_else(|| payload.get("leak"))
            .and_then(parse_bool),
        smoke: payload.get("smoke").and_then(parse_bool),
        carbon_monoxide: payload.get("carbonMonoxide").and_then(parse_bool),
        carbon_dioxide: payload
            .get("co2")
            .or_else(|| payload.get("carbonDioxide"))
            .and_then(Value::as_f64)
            .map(|value| value.clamp(0.0, 100000.0)),
        pm2_5: payload
            .get("pm25")
            .or_else(|| payload.get("pm2_5"))
            .or_else(|| payload.get("pm2.5"))
            .and_then(Value::as_f64)
            .map(|value| value.clamp(0.0, 1000.0)),
        pm10: payload
            .get("pm10")
            .and_then(Value::as_f64)
            .map(|value| value.clamp(0.0, 1000.0)),
        voc: payload
            .get("voc")
            .or_else(|| payload.get("tvoc"))
            .and_then(Value::as_f64)
            .map(|value| value.clamp(0.0, 1000.0)),
        battery: payload
            .get("battery")
            .and_then(Value::as_f64)
            .map(|value| value.round().clamp(0.0, 100.0) as u8),
        battery_low: payload.get("batteryLow").and_then(parse_bool),
        tamper: payload.get("tamper").and_then(parse_bool),
        fault: payload.get("fault").and_then(parse_bool),
    }
}

fn parse_bool(value: &Value) -> Option<bool> {
    if let Some(flag) = value.as_bool() {
        return Some(flag);
    }
    if let Some(number) = value.as_i64() {
        return Some(number != 0);
    }
    match value.as_str()? {
        "on" | "true" | "1" => Some(true),
        "off" | "false" | "0" => Some(false),
        _ => None,
    }
}

/// HAP ContactSensorState from HOMEd `contact`: 1 = open / contact not detected,
/// 0 = closed / contact detected.
pub fn contact_sensor_state(contact_open: bool) -> u8 {
    u8::from(contact_open)
}

/// Thermostat values parsed from a HOMEd `fd` payload.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ThermostatState {
    pub current_temperature: Option<f64>,
    pub target_temperature: Option<f64>,
    pub system_mode: Option<ThermostatMode>,
    pub running: Option<bool>,
}

/// Parses thermostat fields from a HOMEd `fd` JSON object.
pub fn parse_thermostat_fd(payload: &Value) -> ThermostatState {
    ThermostatState {
        current_temperature: payload
            .get("temperature")
            .and_then(Value::as_f64)
            .map(|value| value.clamp(-270.0, 100.0)),
        target_temperature: payload.get("targetTemperature").and_then(Value::as_f64),
        system_mode: payload
            .get("systemMode")
            .and_then(Value::as_str)
            .and_then(ThermostatMode::from_homed),
        running: payload.get("running").and_then(Value::as_bool),
    }
}

/// HAP CurrentAirQuality values (`0` unknown, `1` excellent, `2` good,
/// `3` fair, `4` inferior, `5` poor).
///
/// The overall category is the worst of the measured PM2.5, PM10 and VOC
/// densities; thresholds follow the US AQI breakpoints for PM and common
/// TVOC guideline steps, rounded to the five HomeKit categories.
pub fn air_quality_category(pm2_5: Option<f64>, pm10: Option<f64>, voc: Option<f64>) -> Option<u8> {
    let mut worst: Option<u8> = None;
    let mut include = |category: u8| {
        worst = Some(worst.map_or(category, |current| current.max(category)));
    };
    if let Some(value) = pm2_5 {
        include(if value <= 12.0 {
            1
        } else if value <= 35.0 {
            2
        } else if value <= 55.0 {
            3
        } else if value <= 150.0 {
            4
        } else {
            5
        });
    }
    if let Some(value) = pm10 {
        include(if value <= 20.0 {
            1
        } else if value <= 50.0 {
            2
        } else if value <= 100.0 {
            3
        } else if value <= 150.0 {
            4
        } else {
            5
        });
    }
    if let Some(value) = voc {
        include(if value <= 100.0 {
            1
        } else if value <= 250.0 {
            2
        } else if value <= 400.0 {
            3
        } else if value <= 600.0 {
            4
        } else {
            5
        });
    }
    worst
}

/// HAP boolean sensor state (1 = detected/abnormal, 0 = normal).
pub fn sensor_flag_state(flag: bool) -> u8 {
    u8::from(flag)
}

/// Parses a switch `fd` payload (`status` only; extra fields are ignored).
pub fn parse_switch_fd(payload: &Value) -> Option<bool> {
    parse_on_status(payload)
}

/// Parses a light `fd` payload (`status`, `level`, `color`, `colorMode`,
/// `colorTemperature`; unknown fields are ignored).
pub fn parse_light_fd(payload: &Value) -> LightState {
    LightState {
        on: parse_on_status(payload),
        brightness: payload
            .get("level")
            .and_then(Value::as_f64)
            .map(brightness_percent_from_level),
        color_mode: payload.get("colorMode").and_then(Value::as_bool),
        color: payload.get("color").and_then(parse_rgb),
        color_temperature: payload
            .get("colorTemperature")
            .and_then(Value::as_f64)
            .map(clamp_mired),
    }
}

fn parse_rgb(value: &Value) -> Option<Rgb> {
    let components = value.as_array()?;
    if components.len() < 3 {
        return None;
    }
    let component = |index: usize| {
        components[index]
            .as_f64()
            .map(|value| value.round().clamp(0.0, 255.0) as u8)
    };
    Some(Rgb {
        r: component(0)?,
        g: component(1)?,
        b: component(2)?,
    })
}

/// Clamps a HOMEd mired value to the lamp range 153..=370.
pub fn clamp_mired(value: f64) -> u16 {
    value
        .round()
        .clamp(f64::from(MIN_MIRED), f64::from(MAX_MIRED)) as u16
}

/// RGB (0..=255) to HAP Hue (0..=359, degrees) and Saturation (0..=100, %)
/// using the HSV/HSB model.
pub fn rgb_to_hue_saturation(rgb: Rgb) -> (u16, u8) {
    let r = f64::from(rgb.r) / 255.0;
    let g = f64::from(rgb.g) / 255.0;
    let b = f64::from(rgb.b) / 255.0;
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let delta = max - min;
    let hue = if delta == 0.0 {
        0.0
    } else if max == r {
        ((g - b) / delta).rem_euclid(6.0) * 60.0
    } else if max == g {
        ((b - r) / delta + 2.0) * 60.0
    } else {
        ((r - g) / delta + 4.0) * 60.0
    };
    let saturation = if max == 0.0 { 0.0 } else { delta / max * 100.0 };
    let hue = (hue.round() as i64).rem_euclid(360) as u16;
    let saturation = saturation.round().clamp(0.0, 100.0) as u8;
    (hue, saturation)
}

/// HAP Hue (degrees) and Saturation (%) to RGB (0..=255) at full value.
pub fn hue_saturation_to_rgb(hue: u16, saturation: u8) -> Rgb {
    let h = f64::from(hue % 360);
    let s = f64::from(saturation.min(100)) / 100.0;
    let c = s;
    let x = c * (1.0 - (((h / 60.0) % 2.0) - 1.0).abs());
    let m = 1.0 - c;
    let (r, g, b) = match (h / 60.0) as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let channel = |value: f64| (value * 255.0).round().clamp(0.0, 255.0) as u8;
    Rgb {
        r: channel(r + m),
        g: channel(g + m),
        b: channel(b + m),
    }
}

/// Command payload for the On characteristic (`{"status":"on"|"off"}`).
pub fn command_on(on: bool) -> Value {
    json!({ "status": if on { "on" } else { "off" } })
}

/// Command payload for the Brightness characteristic (`{"level":0..255}`).
pub fn command_brightness(percent: i32) -> Value {
    json!({ "level": brightness_level_from_percent(percent) })
}

/// Command payload for an RGB colour (`{"color":[r,g,b]}`); HOMEd switches
/// `colorMode` to true by itself when `color` is written.
pub fn command_color(rgb: Rgb) -> Value {
    json!({ "color": [rgb.r, rgb.g, rgb.b] })
}

/// Command payload for colour temperature in mired (`{"colorTemperature":mired}`);
/// HOMEd switches `colorMode` to false by itself when `colorTemperature` is written.
pub fn command_color_temperature(mired: u16) -> Value {
    json!({ "colorTemperature": clamp_mired(f64::from(mired)) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_known_levels_to_percent() {
        assert_eq!(brightness_percent_from_level(0.0), 0);
        assert_eq!(brightness_percent_from_level(128.0), 50);
        assert_eq!(brightness_percent_from_level(51.0), 20);
        assert_eq!(brightness_percent_from_level(184.0), 72);
        assert_eq!(brightness_percent_from_level(255.0), 100);
    }

    #[test]
    fn rounds_and_clamps_incoming_levels() {
        assert_eq!(brightness_percent_from_level(127.6), 50);
        assert_eq!(brightness_percent_from_level(-5.0), 0);
        assert_eq!(brightness_percent_from_level(300.0), 100);
    }

    #[test]
    fn converts_percent_to_level() {
        assert_eq!(brightness_level_from_percent(0), 0);
        assert_eq!(brightness_level_from_percent(1), 3);
        assert_eq!(brightness_level_from_percent(20), 51);
        assert_eq!(brightness_level_from_percent(50), 128);
        assert_eq!(brightness_level_from_percent(100), 255);
    }

    #[test]
    fn clamps_out_of_range_percent() {
        assert_eq!(brightness_level_from_percent(-10), 0);
        assert_eq!(brightness_level_from_percent(150), 255);
    }

    #[test]
    fn brightness_round_trip_stays_within_two_levels() {
        let mut previous = 0;
        for level in 0..=255 {
            let percent = brightness_percent_from_level(f64::from(level));
            assert!(percent <= 100, "level {level} gave {percent}%");
            assert!(percent >= previous, "not monotonic at level {level}");
            previous = percent;
            let back = i32::from(brightness_level_from_percent(i32::from(percent)));
            let diff = (level - back).abs();
            assert!(diff <= 2, "level {level} -> {percent}% -> {back}");
        }
    }

    #[test]
    fn parses_live_light_fd_sample() {
        let payload = json!({
            "color": [250, 242, 255],
            "colorMode": false,
            "colorTemperature": 357,
            "level": 184,
            "status": "on"
        });
        assert_eq!(
            parse_light_fd(&payload),
            LightState {
                on: Some(true),
                brightness: Some(72),
                color_mode: Some(false),
                color: Some(Rgb {
                    r: 250,
                    g: 242,
                    b: 255
                }),
                color_temperature: Some(357),
            }
        );
    }

    #[test]
    fn parses_off_and_missing_fields() {
        assert_eq!(
            parse_light_fd(&json!({ "status": "off" })),
            LightState {
                on: Some(false),
                ..LightState::default()
            }
        );
        assert_eq!(parse_light_fd(&json!({})), LightState::default());
        assert_eq!(parse_light_fd(&json!(null)), LightState::default());
        assert_eq!(
            parse_light_fd(&json!({ "status": "toggle", "level": "bright" })),
            LightState::default()
        );
    }

    #[test]
    fn converts_rgb_to_hue_saturation_and_back() {
        assert_eq!(rgb_to_hue_saturation(Rgb { r: 255, g: 0, b: 0 }), (0, 100));
        assert_eq!(
            rgb_to_hue_saturation(Rgb { r: 0, g: 255, b: 0 }),
            (120, 100)
        );
        assert_eq!(
            rgb_to_hue_saturation(Rgb { r: 0, g: 0, b: 255 }),
            (240, 100)
        );
        assert_eq!(
            rgb_to_hue_saturation(Rgb {
                r: 255,
                g: 255,
                b: 255
            }),
            (0, 0)
        );
        assert_eq!(hue_saturation_to_rgb(0, 100), Rgb { r: 255, g: 0, b: 0 });
        assert_eq!(hue_saturation_to_rgb(120, 100), Rgb { r: 0, g: 255, b: 0 });
        assert_eq!(hue_saturation_to_rgb(240, 100), Rgb { r: 0, g: 0, b: 255 });
        assert_eq!(
            hue_saturation_to_rgb(123, 0),
            Rgb {
                r: 255,
                g: 255,
                b: 255
            }
        );
    }

    #[test]
    fn clamps_mired_and_builds_colour_commands() {
        assert_eq!(clamp_mired(100.0), MIN_MIRED);
        assert_eq!(clamp_mired(400.0), MAX_MIRED);
        assert_eq!(clamp_mired(300.4), 300);
        assert_eq!(
            command_color(Rgb {
                r: 255,
                g: 0,
                b: 128
            }),
            json!({ "color": [255, 0, 128] })
        );
        assert_eq!(
            command_color_temperature(400),
            json!({ "colorTemperature": MAX_MIRED })
        );
    }

    #[test]
    fn parses_switch_fd_sample() {
        let payload = json!({
            "indicatorMode": "default",
            "linkQuality": 220,
            "outageCount": 0,
            "status": "off",
            "statusMemory": true,
            "switchMode": "relay",
            "temperature": 25
        });
        assert_eq!(parse_switch_fd(&payload), Some(false));
        assert_eq!(parse_switch_fd(&json!({ "status": "on" })), Some(true));
        assert_eq!(parse_switch_fd(&json!({ "status": "toggle" })), None);
        assert_eq!(parse_switch_fd(&json!({})), None);
    }

    #[test]
    fn builds_command_payloads() {
        assert_eq!(command_on(true), json!({ "status": "on" }));
        assert_eq!(command_on(false), json!({ "status": "off" }));
        assert_eq!(command_brightness(50), json!({ "level": 128 }));
        assert_eq!(command_brightness(20), json!({ "level": 51 }));
        assert_eq!(command_brightness(-5), json!({ "level": 0 }));
        assert_eq!(command_brightness(200), json!({ "level": 255 }));
    }

    #[test]
    fn parses_sensor_fd_and_clamps_values() {
        let state = parse_sensor_fd(&json!({
            "temperature": 24.6,
            "humidity": 55.2,
            "illuminance": 0,
            "motion": true,
            "occupancy": false,
            "contact": true,
            "waterLeak": false,
            "smoke": true,
            "carbonMonoxide": false,
            "co2": 1200,
            "battery": 99.6,
            "batteryLow": false,
            "tamper": true,
            "fault": false,
            "linkQuality": 200
        }));
        assert_eq!(
            state,
            SensorState {
                temperature: Some(24.6),
                humidity: Some(55.2),
                illuminance: Some(0.0001),
                motion: Some(true),
                occupancy: Some(false),
                contact: Some(true),
                leak: Some(false),
                smoke: Some(true),
                carbon_monoxide: Some(false),
                carbon_dioxide: Some(1200.0),
                pm2_5: None,
                pm10: None,
                voc: None,
                battery: Some(100),
                battery_low: Some(false),
                tamper: Some(true),
                fault: Some(false),
            }
        );

        let clamped = parse_sensor_fd(&json!({
            "temperature": -999,
            "humidity": 150,
            "illuminance": 200000,
            "co2": 200000,
            "pm25": 5000,
            "pm10": -3,
            "tvoc": 120,
            "battery": -5,
            "leak": true
        }));
        assert_eq!(clamped.temperature, Some(-270.0));
        assert_eq!(clamped.humidity, Some(100.0));
        assert_eq!(clamped.illuminance, Some(100000.0));
        assert_eq!(clamped.carbon_dioxide, Some(100000.0));
        assert_eq!(clamped.pm2_5, Some(1000.0));
        assert_eq!(clamped.pm10, Some(0.0));
        assert_eq!(clamped.voc, Some(120.0));
        assert_eq!(clamped.battery, Some(0));
        assert_eq!(clamped.leak, Some(true));

        let air = parse_sensor_fd(&json!({
            "pm2_5": 18.5,
            "pm10": 30,
            "voc": 180
        }));
        assert_eq!(air.pm2_5, Some(18.5));
        assert_eq!(air.pm10, Some(30.0));
        assert_eq!(air.voc, Some(180.0));
        assert_eq!(air_quality_category(air.pm2_5, air.pm10, air.voc), Some(2));
        assert_eq!(air_quality_category(None, None, None), None);
        assert_eq!(
            air_quality_category(Some(10.0), Some(30.0), Some(50.0)),
            Some(2)
        );
        assert_eq!(air_quality_category(Some(80.0), None, None), Some(4));
        assert_eq!(air_quality_category(None, Some(180.0), None), Some(5));
        assert_eq!(air_quality_category(None, None, Some(450.0)), Some(4));

        let flags = parse_sensor_fd(&json!({"contact": "true", "motion": 1, "occupancy": "0"}));
        assert_eq!(flags.contact, Some(true));
        assert_eq!(flags.motion, Some(true));
        assert_eq!(flags.occupancy, Some(false));
    }

    #[test]
    fn parses_thermostat_fd_values() {
        let state = parse_thermostat_fd(&json!({
            "temperature": 23.8,
            "targetTemperature": 24.5,
            "systemMode": "heat",
            "running": true,
            "battery": 100
        }));
        assert_eq!(
            state,
            ThermostatState {
                current_temperature: Some(23.8),
                target_temperature: Some(24.5),
                system_mode: Some(ThermostatMode::Heat),
                running: Some(true),
            }
        );
        let clamped =
            parse_thermostat_fd(&json!({ "temperature": 120.0, "systemMode": "unknown" }));
        assert_eq!(clamped.current_temperature, Some(100.0));
        assert_eq!(clamped.system_mode, None);
    }

    #[test]
    fn maps_homed_action_events_to_hap_button_events() {
        assert_eq!(
            parse_action(&json!({ "action": "singleClick" })),
            Some(ButtonEvent::SinglePress)
        );
        assert_eq!(
            parse_action(&json!({ "action": "doubleClick" })),
            Some(ButtonEvent::DoublePress)
        );
        assert_eq!(
            parse_action(&json!({ "action": "hold" })),
            Some(ButtonEvent::LongPress)
        );
        assert_eq!(
            parse_action(&json!({ "action": "longClick" })),
            Some(ButtonEvent::LongPress)
        );
        assert_eq!(parse_action(&json!({ "action": "tripleClick" })), None);
        assert_eq!(parse_action(&json!({ "status": "on" })), None);
        assert_eq!(ButtonEvent::SinglePress.hap_code(), 0);
        assert_eq!(ButtonEvent::DoublePress.hap_code(), 1);
        assert_eq!(ButtonEvent::LongPress.hap_code(), 2);
    }

    #[test]
    fn maps_contact_and_boolean_flags_to_hap_states() {
        // HOMEd contact true = open; HAP ContactSensorState 1 = open/not detected.
        assert_eq!(contact_sensor_state(true), 1);
        assert_eq!(contact_sensor_state(false), 0);
        assert_eq!(sensor_flag_state(true), 1);
        assert_eq!(sensor_flag_state(false), 0);
    }
}
