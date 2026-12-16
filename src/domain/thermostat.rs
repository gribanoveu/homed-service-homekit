//! Mapping rules for HOMEd `thermostat` exposes (temperature setpoint, system
//! mode and running state) to the HAP `Thermostat` service.

/// HAP `TargetHeatingCoolingState` codes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThermostatMode {
    Off,
    Heat,
    Cool,
    Auto,
}

impl ThermostatMode {
    pub fn from_homed(value: &str) -> Option<Self> {
        match value {
            "off" => Some(Self::Off),
            "heat" => Some(Self::Heat),
            "cool" => Some(Self::Cool),
            "auto" => Some(Self::Auto),
            _ => None,
        }
    }

    pub fn as_homed(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Heat => "heat",
            Self::Cool => "cool",
            Self::Auto => "auto",
        }
    }

    pub fn hap_code(self) -> u8 {
        match self {
            Self::Off => 0,
            Self::Heat => 1,
            Self::Cool => 2,
            Self::Auto => 3,
        }
    }

    pub fn from_hap(code: u8) -> Option<Self> {
        match code {
            0 => Some(Self::Off),
            1 => Some(Self::Heat),
            2 => Some(Self::Cool),
            3 => Some(Self::Auto),
            _ => None,
        }
    }
}

/// Range and supported system modes of a thermostat from HOMEd expose options.
#[derive(Debug, Clone, PartialEq)]
pub struct ThermostatOptions {
    pub min: f64,
    pub max: f64,
    pub step: f64,
    pub modes: Vec<ThermostatMode>,
}

impl Default for ThermostatOptions {
    fn default() -> Self {
        Self {
            min: 10.0,
            max: 38.0,
            step: 0.5,
            modes: vec![
                ThermostatMode::Off,
                ThermostatMode::Heat,
                ThermostatMode::Cool,
                ThermostatMode::Auto,
            ],
        }
    }
}

impl ThermostatOptions {
    /// Clamp a temperature to the supported range without snapping it to a step.
    pub fn clamp_range(&self, value: f64) -> f64 {
        value.clamp(self.min, self.max)
    }

    /// Clamp and snap a HomeKit target setpoint to the device's step grid.
    pub fn clamp_target(&self, value: f64) -> f64 {
        let clamped = self.clamp_range(value);
        if self.step <= 0.0 {
            return clamped;
        }
        let steps = ((clamped - self.min) / self.step).round();
        let snapped = self.min + steps * self.step;
        (snapped.clamp(self.min, self.max) * 1000.0).round() / 1000.0
    }

    /// HAP `CurrentHeatingCoolingState` for the running/idle status and mode.
    pub fn current_state(&self, mode: ThermostatMode, running: bool) -> u8 {
        if !running {
            return 0;
        }
        match mode {
            ThermostatMode::Off => 0,
            ThermostatMode::Heat | ThermostatMode::Auto => 1,
            ThermostatMode::Cool => 2,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_modes_between_homed_and_hap() {
        assert_eq!(ThermostatMode::from_homed("off"), Some(ThermostatMode::Off));
        assert_eq!(
            ThermostatMode::from_homed("heat"),
            Some(ThermostatMode::Heat)
        );
        assert_eq!(
            ThermostatMode::from_homed("cool"),
            Some(ThermostatMode::Cool)
        );
        assert_eq!(
            ThermostatMode::from_homed("auto"),
            Some(ThermostatMode::Auto)
        );
        assert_eq!(ThermostatMode::from_homed("dry"), None);
        for mode in [
            ThermostatMode::Off,
            ThermostatMode::Heat,
            ThermostatMode::Cool,
            ThermostatMode::Auto,
        ] {
            assert_eq!(ThermostatMode::from_homed(mode.as_homed()), Some(mode));
            assert_eq!(ThermostatMode::from_hap(mode.hap_code()), Some(mode));
        }
        assert_eq!(ThermostatMode::from_hap(4), None);
    }

    #[test]
    fn clamps_and_snaps_target_temperature() {
        let options = ThermostatOptions {
            min: 4.0,
            max: 35.0,
            step: 0.5,
            modes: vec![
                ThermostatMode::Off,
                ThermostatMode::Heat,
                ThermostatMode::Auto,
            ],
        };
        assert_eq!(options.clamp_range(3.0), 4.0);
        assert_eq!(options.clamp_range(40.0), 35.0);
        assert_eq!(options.clamp_target(24.7), 24.5);
        assert_eq!(options.clamp_target(24.8), 25.0);
        assert_eq!(options.clamp_target(3.0), 4.0);
        assert_eq!(options.clamp_target(40.0), 35.0);
    }

    #[test]
    fn current_state_follows_running_and_mode() {
        let options = ThermostatOptions::default();
        assert_eq!(options.current_state(ThermostatMode::Heat, true), 1);
        assert_eq!(options.current_state(ThermostatMode::Heat, false), 0);
        assert_eq!(options.current_state(ThermostatMode::Cool, true), 2);
        assert_eq!(options.current_state(ThermostatMode::Auto, true), 1);
        assert_eq!(options.current_state(ThermostatMode::Off, true), 0);
    }
}
