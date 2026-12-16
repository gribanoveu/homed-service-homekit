use serde_json::Value;

use crate::domain::endpoint::Endpoint;
use crate::domain::thermostat::ThermostatMode;

/// Read-only sensor values mapped from HOMEd `fd` to HAP characteristics.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SensorSetting {
    /// Temperature in °C.
    Temperature(f64),
    /// Relative humidity in %.
    Humidity(f64),
    /// Ambient light level in lux.
    Illuminance(f64),
    Motion(bool),
    Occupancy(bool),
    /// HOMEd `contact`: true = open, false = closed.
    Contact(bool),
    Leak(bool),
    Smoke(bool),
    CarbonMonoxide(bool),
    CarbonDioxideDetected(bool),
    /// CO2 concentration in ppm.
    CarbonDioxideLevel(f64),
    /// Overall air quality category 0..=5 (HAP CurrentAirQuality).
    AirQuality(u8),
    /// PM2.5 density in µg/m³.
    Pm2_5(f64),
    /// PM10 density in µg/m³.
    Pm10(f64),
    /// Volatile organic compound density in µg/m³.
    Voc(f64),
    Battery(u8),
    BatteryLow(bool),
    Tamper(bool),
    Fault(bool),
}

/// Thermostat values mapped both ways between HOMEd `fd`/`td` and HAP.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ThermostatSetting {
    /// Measured current temperature in °C (read-only from HOMEd).
    CurrentTemperature(f64),
    /// Target temperature in °C (read/write).
    TargetTemperature(f64),
    /// HAP CurrentHeatingCoolingState 0..=2 (read-only).
    CurrentHeatingCoolingState(u8),
    /// HAP TargetHeatingCoolingState mode (read/write).
    TargetHeatingCoolingState(ThermostatMode),
}

/// Cover values mapped both ways between HOMEd `fd`/`td` and HAP.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CoverSetting {
    /// HAP CurrentPosition 0..=100 %.
    CurrentPosition(u8),
    /// HAP TargetPosition 0..=100 % (writable).
    TargetPosition(u8),
    /// HAP PositionState: 0 decreasing, 1 increasing, 2 stopped.
    PositionState(u8),
    /// HAP GarageDoorOpener CurrentDoorState: 0 open, 1 closed, 2 opening, 3 closing, 4 stopped.
    CurrentDoorState(u8),
    /// HAP GarageDoorOpener TargetDoorState: 0 open, 1 closed (writable).
    TargetDoorState(u8),
    /// HAP WindowCovering HoldPosition write -> HOMEd `cover: stop`.
    HoldPosition,
}

/// A physical button event mapped to HAP `ProgrammableSwitchEvent`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ButtonEvent {
    SinglePress,
    DoublePress,
    LongPress,
}

impl ButtonEvent {
    pub fn hap_code(self) -> u8 {
        match self {
            ButtonEvent::SinglePress => 0,
            ButtonEvent::DoublePress => 1,
            ButtonEvent::LongPress => 2,
        }
    }
}

/// A HAP characteristic value: On, Brightness (0..=100 %), Hue (0..=359°),
/// Saturation (0..=100 %), ColorTemperature (mired), a read-only sensor value
/// or a read-only button event (`index` is the 1-based Service Label Index of
/// a grouped multi-button accessory, 0 for a single-button accessory).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Setting {
    On(bool),
    Brightness(u8),
    Hue(u16),
    Saturation(u8),
    ColorTemperature(u16),
    Sensor(SensorSetting),
    Thermostat(ThermostatSetting),
    Cover(CoverSetting),
    Button { index: u8, event: ButtonEvent },
}

/// A change of one characteristic on one configured device.
///
/// It travels in both directions: from a HomeKit controller to the service
/// (a `td` command has to be published), and from a HOMEd `fd` message to the
/// service (the HAP characteristic has to be updated).
#[derive(Debug, Clone, PartialEq)]
pub struct Change {
    pub endpoint: Endpoint,
    pub setting: Setting,
}

/// A HOMEd control message to publish on `{prefix}/td/{service}/{device}[/{sub}]`.
#[derive(Debug, Clone, PartialEq)]
pub struct Command {
    pub endpoint: Endpoint,
    pub payload: Value,
}
