//! HAP `Thermostat` accessory for HOMEd `thermostat` exposes (temperature,
//! target setpoint, system mode and running state), with an optional Battery
//! service.

use hap::{
    accessory::{AccessoryInformation, HapAccessory},
    characteristic::HapCharacteristic,
    service::{
        accessory_information::AccessoryInformationService, battery::BatteryService,
        thermostat::ThermostatService, HapService,
    },
    HapType, Result,
};
use serde::ser::{Serialize, SerializeStruct, Serializer};
use serde_json::Value;

use crate::domain::config::DeviceConfig;

pub struct ThermostatAccessory {
    id: u64,
    accessory_information: AccessoryInformationService,
    pub thermostat: ThermostatService,
    battery: Option<BatteryService>,
}

impl ThermostatAccessory {
    pub fn new(aid: u64, information: AccessoryInformation, device: &DeviceConfig) -> Result<Self> {
        let options = device.thermostat_options();
        let accessory_information = information.to_service(1, aid)?;
        let info_max_iid = accessory_information
            .get_characteristics()
            .iter()
            .map(|characteristic| characteristic.get_id())
            .max()
            .unwrap_or(1);

        let mut thermostat = ThermostatService::new(info_max_iid + 1, aid);
        thermostat.name = None;
        thermostat.current_relative_humidity = None;
        thermostat.target_relative_humidity = None;
        thermostat.cooling_threshold_temperature = None;
        thermostat.heating_threshold_temperature = None;
        thermostat.set_primary(true);
        thermostat
            .current_temperature
            .set_min_value(Some(Value::from(-270.0)))?;
        thermostat
            .current_temperature
            .set_max_value(Some(Value::from(100.0)))?;
        thermostat
            .target_temperature
            .set_min_value(Some(Value::from(options.min)))?;
        thermostat
            .target_temperature
            .set_max_value(Some(Value::from(options.max)))?;
        thermostat
            .target_temperature
            .set_step_value(Some(Value::from(options.step)))?;
        thermostat
            .current_heating_cooling_state
            .set_valid_values(Some(vec![
                Value::from(0u8),
                Value::from(1u8),
                Value::from(2u8),
            ]))?;
        let mode_values: Vec<Value> = options
            .modes
            .iter()
            .map(|mode| Value::from(mode.hap_code()))
            .collect();
        if !mode_values.is_empty() {
            thermostat
                .target_heating_cooling_state
                .set_valid_values(Some(mode_values))?;
        }

        let battery = if device.battery_enabled() {
            let max_iid = thermostat
                .get_characteristics()
                .iter()
                .map(|characteristic| characteristic.get_id())
                .max()
                .unwrap_or(info_max_iid + 1);
            let mut battery = BatteryService::new(max_iid + 1, aid);
            battery.name = None;
            battery.set_primary(false);
            Some(battery)
        } else {
            None
        };

        Ok(Self {
            id: aid,
            accessory_information,
            thermostat,
            battery,
        })
    }
}

impl HapAccessory for ThermostatAccessory {
    fn get_id(&self) -> u64 {
        self.id
    }

    fn set_id(&mut self, id: u64) {
        self.id = id;
    }

    fn get_service(&self, hap_type: HapType) -> Option<&dyn HapService> {
        if self.accessory_information.get_type() == hap_type {
            return Some(&self.accessory_information);
        }
        if self.thermostat.get_type() == hap_type {
            return Some(&self.thermostat);
        }
        self.battery
            .as_ref()
            .filter(|battery| battery.get_type() == hap_type)
            .map(|battery| battery as &dyn HapService)
    }

    fn get_mut_service(&mut self, hap_type: HapType) -> Option<&mut dyn HapService> {
        if self.accessory_information.get_type() == hap_type {
            return Some(&mut self.accessory_information);
        }
        if self.thermostat.get_type() == hap_type {
            return Some(&mut self.thermostat);
        }
        self.battery
            .as_mut()
            .filter(|battery| battery.get_type() == hap_type)
            .map(|battery| battery as &mut dyn HapService)
    }

    fn get_services(&self) -> Vec<&dyn HapService> {
        let mut services: Vec<&dyn HapService> =
            vec![&self.accessory_information, &self.thermostat];
        if let Some(battery) = self.battery.as_ref() {
            services.push(battery);
        }
        services
    }

    fn get_mut_services(&mut self) -> Vec<&mut dyn HapService> {
        let mut services: Vec<&mut dyn HapService> =
            vec![&mut self.accessory_information, &mut self.thermostat];
        if let Some(battery) = self.battery.as_mut() {
            services.push(battery);
        }
        services
    }
}

impl Serialize for ThermostatAccessory {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        let mut state = serializer.serialize_struct("HapAccessory", 2)?;
        state.serialize_field("aid", &self.id)?;
        state.serialize_field("services", &self.get_services())?;
        state.end()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::config::{DeviceConfig, DeviceKind};
    use crate::domain::endpoint::Endpoint;
    use crate::domain::thermostat::{ThermostatMode, ThermostatOptions};
    use std::collections::HashSet;

    fn thermostat_device(battery: bool) -> DeviceConfig {
        DeviceConfig {
            name: "Термостат".to_string(),
            endpoint: Endpoint::parse("zigbee/trv").expect("endpoint"),
            kind: DeviceKind::Thermostat,
            brightness: None,
            color: None,
            color_temperature: None,
            switch_kind: None,
            sensors: Vec::new(),
            battery: Some(battery),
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
        }
    }

    fn information() -> AccessoryInformation {
        AccessoryInformation {
            manufacturer: "HOMEd".into(),
            model: "zigbee/trv".into(),
            name: "Термостат".into(),
            serial_number: "zigbee/trv".into(),
            ..Default::default()
        }
    }

    #[test]
    fn thermostat_has_expected_metadata_battery_and_unique_iids() {
        let device = thermostat_device(true);
        let accessory = ThermostatAccessory::new(5, information(), &device).expect("accessory");
        let json = serde_json::to_value(&accessory).expect("serialize accessory");
        let services = json["services"].as_array().expect("services");
        let types: Vec<&str> = services
            .iter()
            .filter_map(|service| service["type"].as_str())
            .collect();
        assert_eq!(types, vec!["3E", "4A", "96"]);
        assert_eq!(services[1]["primary"], true);
        assert_eq!(services[2]["primary"], false);

        let characteristics = services[1]["characteristics"].as_array().expect("chars");
        let by_type = |kind: &str| {
            characteristics
                .iter()
                .find(|characteristic| characteristic["type"] == kind)
                .unwrap_or_else(|| panic!("missing characteristic {kind}"))
        };
        let target = by_type("35");
        assert_eq!(target["minValue"], 4.0);
        assert_eq!(target["maxValue"], 35.0);
        assert_eq!(target["minStep"], 0.5);
        let current = by_type("11");
        assert_eq!(current["minValue"], -270.0);
        assert_eq!(current["maxValue"], 100.0);
        let target_mode = by_type("33");
        let valid: Vec<u64> = target_mode["valid-values"]
            .as_array()
            .expect("valid values")
            .iter()
            .filter_map(Value::as_u64)
            .collect();
        assert_eq!(valid, vec![0, 1, 3]);
        let current_mode = by_type("F");
        let current_valid: Vec<u64> = current_mode["valid-values"]
            .as_array()
            .expect("valid values")
            .iter()
            .filter_map(Value::as_u64)
            .collect();
        assert_eq!(current_valid, vec![0, 1, 2]);

        let mut iids = Vec::new();
        for service in services {
            iids.push(service["iid"].as_u64().expect("service iid"));
            for characteristic in service["characteristics"].as_array().expect("chars") {
                iids.push(characteristic["iid"].as_u64().expect("characteristic iid"));
            }
        }
        let unique: HashSet<u64> = iids.iter().copied().collect();
        assert_eq!(unique.len(), iids.len(), "iids must be unique: {iids:?}");
    }
}
