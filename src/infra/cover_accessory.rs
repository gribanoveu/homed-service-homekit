//! HAP cover accessories for HOMEd `cover` exposes: `WindowCovering` for
//! curtains/blinds/shutters and `GarageDoorOpener` for garage doors/gates.

use hap::{
    accessory::{AccessoryInformation, HapAccessory},
    characteristic::HapCharacteristic,
    service::{
        accessory_information::AccessoryInformationService,
        garage_door_opener::GarageDoorOpenerService, window_covering::WindowCoveringService,
        HapService,
    },
    HapType, Result,
};
use serde::ser::{Serialize, SerializeStruct, Serializer};
use serde_json::Value;

use crate::domain::config::DeviceConfig;
use crate::domain::cover::CoverKind;

pub struct CoverAccessory {
    id: u64,
    accessory_information: AccessoryInformationService,
    pub window_covering: Option<WindowCoveringService>,
    pub garage_door_opener: Option<GarageDoorOpenerService>,
}

impl CoverAccessory {
    pub fn new(aid: u64, information: AccessoryInformation, device: &DeviceConfig) -> Result<Self> {
        let options = device.cover_options();
        let accessory_information = information.to_service(1, aid)?;
        let info_max_iid = accessory_information
            .get_characteristics()
            .iter()
            .map(|characteristic| characteristic.get_id())
            .max()
            .unwrap_or(1);
        let service_id = info_max_iid + 1;

        let (window_covering, garage_door_opener) = match options.kind {
            CoverKind::WindowCovering => {
                let mut service = WindowCoveringService::new(service_id, aid);
                service.name = None;
                service.current_horizontal_tilt_angle = None;
                service.target_horizontal_tilt_angle = None;
                service.current_vertical_tilt_angle = None;
                service.target_vertical_tilt_angle = None;
                service.obstruction_detected = None;
                service.set_primary(true);
                service.position_state.set_valid_values(Some(vec![
                    Value::from(0u8),
                    Value::from(1u8),
                    Value::from(2u8),
                ]))?;
                (Some(service), None)
            }
            CoverKind::GarageDoorOpener => {
                let mut service = GarageDoorOpenerService::new(service_id, aid);
                service.name = None;
                service.lock_current_state = None;
                service.lock_target_state = None;
                service.set_primary(true);
                service
                    .target_door_state
                    .set_valid_values(Some(vec![Value::from(0u8), Value::from(1u8)]))?;
                (None, Some(service))
            }
        };

        Ok(Self {
            id: aid,
            accessory_information,
            window_covering,
            garage_door_opener,
        })
    }
}

impl HapAccessory for CoverAccessory {
    fn get_id(&self) -> u64 {
        self.id
    }

    fn set_id(&mut self, id: u64) {
        self.id = id;
    }

    fn get_service(&self, hap_type: HapType) -> Option<&dyn HapService> {
        self.get_services()
            .into_iter()
            .find(|service| service.get_type() == hap_type)
    }

    fn get_mut_service(&mut self, hap_type: HapType) -> Option<&mut dyn HapService> {
        self.get_mut_services()
            .into_iter()
            .find(|service| service.get_type() == hap_type)
    }

    fn get_services(&self) -> Vec<&dyn HapService> {
        let mut services: Vec<&dyn HapService> = vec![&self.accessory_information];
        if let Some(service) = self.window_covering.as_ref() {
            services.push(service);
        }
        if let Some(service) = self.garage_door_opener.as_ref() {
            services.push(service);
        }
        services
    }

    fn get_mut_services(&mut self) -> Vec<&mut dyn HapService> {
        let mut services: Vec<&mut dyn HapService> = vec![&mut self.accessory_information];
        if let Some(service) = self.window_covering.as_mut() {
            services.push(service);
        }
        if let Some(service) = self.garage_door_opener.as_mut() {
            services.push(service);
        }
        services
    }
}

impl Serialize for CoverAccessory {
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
    use crate::domain::cover::{CoverKind, CoverOptions};
    use crate::domain::endpoint::Endpoint;
    use std::collections::HashSet;

    fn cover_device(kind: CoverKind, invert: bool) -> DeviceConfig {
        DeviceConfig {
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
        }
    }

    fn information() -> AccessoryInformation {
        AccessoryInformation {
            manufacturer: "HOMEd".into(),
            model: "custom/mock-cover-1".into(),
            name: "Штора".into(),
            serial_number: "custom/mock-cover-1".into(),
            ..Default::default()
        }
    }

    fn unique_iids(json: &Value) -> (Vec<String>, Vec<u64>) {
        let services = json["services"].as_array().expect("services");
        let types = services
            .iter()
            .filter_map(|service| service["type"].as_str().map(str::to_string))
            .collect();
        let mut iids = Vec::new();
        for service in services {
            iids.push(service["iid"].as_u64().expect("service iid"));
            for characteristic in service["characteristics"].as_array().expect("chars") {
                iids.push(characteristic["iid"].as_u64().expect("characteristic iid"));
            }
        }
        let unique: HashSet<u64> = iids.iter().copied().collect();
        assert_eq!(unique.len(), iids.len(), "iids must be unique: {iids:?}");
        (types, iids)
    }

    #[test]
    fn window_covering_has_position_and_hold_characteristics() {
        let accessory = CoverAccessory::new(
            7,
            information(),
            &cover_device(CoverKind::WindowCovering, false),
        )
        .expect("accessory");
        let json = serde_json::to_value(&accessory).expect("serialize accessory");
        let (types, _) = unique_iids(&json);
        assert_eq!(types, vec!["3E", "8C"]);
        let characteristics = json["services"][1]["characteristics"]
            .as_array()
            .expect("chars");
        let type_set: HashSet<&str> = characteristics
            .iter()
            .filter_map(|characteristic| characteristic["type"].as_str())
            .collect();
        for expected in ["6D", "72", "7C", "6F"] {
            assert!(
                type_set.contains(expected),
                "missing characteristic {expected}"
            );
        }
        assert!(!type_set.contains("24"), "obstruction must be omitted");
    }

    #[test]
    fn garage_door_opener_has_door_states() {
        let accessory = CoverAccessory::new(
            8,
            information(),
            &cover_device(CoverKind::GarageDoorOpener, true),
        )
        .expect("accessory");
        let json = serde_json::to_value(&accessory).expect("serialize accessory");
        let (types, _) = unique_iids(&json);
        assert_eq!(types, vec!["3E", "41"]);
        let characteristics = json["services"][1]["characteristics"]
            .as_array()
            .expect("chars");
        let type_set: HashSet<&str> = characteristics
            .iter()
            .filter_map(|characteristic| characteristic["type"].as_str())
            .collect();
        for expected in ["E", "32", "24"] {
            assert!(
                type_set.contains(expected),
                "missing characteristic {expected}"
            );
        }
        let target = characteristics
            .iter()
            .find(|characteristic| characteristic["type"] == "32")
            .expect("target door state");
        let valid: Vec<u64> = target["valid-values"]
            .as_array()
            .expect("valid values")
            .iter()
            .filter_map(Value::as_u64)
            .collect();
        assert_eq!(valid, vec![0, 1]);
    }
}
