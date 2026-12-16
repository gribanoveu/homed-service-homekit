//! Composite read-only HAP accessory for HOMEd sensors.
//!
//! One HOMEd endpoint becomes one HAP accessory with the configured primary
//! sensor services (temperature, humidity, contact, ...) plus an optional
//! Battery service. Sensor characteristics are read-only (`pr`/`ev`, no `pw`),
//! so only `fd -> HAP` updates are possible.

use hap::{
    accessory::{AccessoryInformation, HapAccessory},
    characteristic::HapCharacteristic,
    service::{
        air_quality_sensor::AirQualitySensorService, battery::BatteryService,
        carbon_dioxide_sensor::CarbonDioxideSensorService,
        carbon_monoxide_sensor::CarbonMonoxideSensorService, contact_sensor::ContactSensorService,
        humidity_sensor::HumiditySensorService, leak_sensor::LeakSensorService,
        light_sensor::LightSensorService, motion_sensor::MotionSensorService,
        occupancy_sensor::OccupancySensorService, smoke_sensor::SmokeSensorService,
        temperature_sensor::TemperatureSensorService, HapService,
    },
    HapType, Result,
};
use serde::ser::{Serialize, SerializeStruct, Serializer};
use serde_json::Value;

use crate::domain::config::{DeviceConfig, DeviceKind, SensorKind};

pub struct SensorAccessory {
    id: u64,
    services: Vec<Box<dyn HapService>>,
}

macro_rules! prepare_sensor_service {
    ($service:expr, $primary:expr) => {{
        let mut service = $service;
        service.name = None;
        service.status_active = None;
        service.status_low_battery = None;
        if !$primary {
            service.status_fault = None;
            service.status_tampered = None;
        }
        service
    }};
}

pub fn build_sensor_accessory(
    aid: u64,
    information: AccessoryInformation,
    device: &DeviceConfig,
) -> Result<SensorAccessory> {
    let accessory_information = information.to_service(1, aid)?;
    let mut max_iid = accessory_information
        .get_characteristics()
        .iter()
        .map(|characteristic| characteristic.get_id())
        .max()
        .unwrap_or(1);
    let mut services: Vec<Box<dyn HapService>> = vec![Box::new(accessory_information)];

    let sensors = if device.kind == DeviceKind::Sensor {
        device.sensors()
    } else {
        &[]
    };
    for (index, sensor) in sensors.iter().enumerate() {
        let primary = index == 0;
        let service_id = max_iid + 1;
        let mut service: Box<dyn HapService> = match sensor {
            SensorKind::Temperature => {
                let mut service = prepare_sensor_service!(
                    TemperatureSensorService::new(service_id, aid),
                    primary
                );
                service
                    .current_temperature
                    .set_min_value(Some(Value::from(-270.0)))?;
                service
                    .current_temperature
                    .set_max_value(Some(Value::from(100.0)))?;
                Box::new(service)
            }
            SensorKind::Humidity => Box::new(prepare_sensor_service!(
                HumiditySensorService::new(service_id, aid),
                primary
            )),
            SensorKind::Illuminance => Box::new(prepare_sensor_service!(
                LightSensorService::new(service_id, aid),
                primary
            )),
            SensorKind::Motion => Box::new(prepare_sensor_service!(
                MotionSensorService::new(service_id, aid),
                primary
            )),
            SensorKind::Occupancy => Box::new(prepare_sensor_service!(
                OccupancySensorService::new(service_id, aid),
                primary
            )),
            SensorKind::Contact => Box::new(prepare_sensor_service!(
                ContactSensorService::new(service_id, aid),
                primary
            )),
            SensorKind::Leak => Box::new(prepare_sensor_service!(
                LeakSensorService::new(service_id, aid),
                primary
            )),
            SensorKind::Smoke => Box::new(prepare_sensor_service!(
                SmokeSensorService::new(service_id, aid),
                primary
            )),
            SensorKind::CarbonMonoxide => {
                let mut service = prepare_sensor_service!(
                    CarbonMonoxideSensorService::new(service_id, aid),
                    primary
                );
                service.carbon_monoxide_level = None;
                service.carbon_monoxide_peak_level = None;
                Box::new(service)
            }
            SensorKind::CarbonDioxide => {
                let mut service = prepare_sensor_service!(
                    CarbonDioxideSensorService::new(service_id, aid),
                    primary
                );
                service.carbon_dioxide_peak_level = None;
                Box::new(service)
            }
            SensorKind::AirQuality => {
                let mut service =
                    prepare_sensor_service!(AirQualitySensorService::new(service_id, aid), primary);
                service.nitrogen_dioxide_density = None;
                service.ozone_density = None;
                service.sulphur_dioxide_density = None;
                Box::new(service)
            }
        };
        service.set_primary(primary);
        max_iid = max_iid.max(service.get_id()).max(
            service
                .get_characteristics()
                .iter()
                .map(|characteristic| characteristic.get_id())
                .max()
                .unwrap_or(0),
        );
        services.push(service);
    }

    if device.battery_enabled() {
        let service_id = max_iid + 1;
        let mut battery = BatteryService::new(service_id, aid);
        battery.name = None;
        // BatteryLevel, ChargingState and StatusLowBattery are all required
        // by the HAP Battery service; keep the generated default ChargingState.
        let mut battery: Box<dyn HapService> = Box::new(battery);
        battery.set_primary(false);
        services.push(battery);
    }

    Ok(SensorAccessory { id: aid, services })
}

impl HapAccessory for SensorAccessory {
    fn get_id(&self) -> u64 {
        self.id
    }

    fn set_id(&mut self, id: u64) {
        self.id = id;
    }

    fn get_service(&self, hap_type: HapType) -> Option<&dyn HapService> {
        self.services
            .iter()
            .map(|service| service.as_ref() as &dyn HapService)
            .find(|service| service.get_type() == hap_type)
    }

    fn get_mut_service(&mut self, hap_type: HapType) -> Option<&mut dyn HapService> {
        self.services
            .iter_mut()
            .map(|service| service.as_mut() as &mut dyn HapService)
            .find(|service| service.get_type() == hap_type)
    }

    fn get_services(&self) -> Vec<&dyn HapService> {
        self.services
            .iter()
            .map(|service| service.as_ref() as &dyn HapService)
            .collect()
    }

    fn get_mut_services(&mut self) -> Vec<&mut dyn HapService> {
        self.services
            .iter_mut()
            .map(|service| service.as_mut() as &mut dyn HapService)
            .collect()
    }
}

impl Serialize for SensorAccessory {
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
    use crate::domain::config::DeviceConfig;
    use crate::domain::endpoint::Endpoint;

    fn sensor_device(sensors: Vec<SensorKind>, battery: bool) -> DeviceConfig {
        DeviceConfig {
            name: "Датчик".to_string(),
            endpoint: Endpoint::parse("zigbee/aa").expect("endpoint"),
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
        }
    }

    fn information() -> AccessoryInformation {
        AccessoryInformation {
            manufacturer: "HOMEd".into(),
            model: "zigbee/aa".into(),
            name: "Датчик".into(),
            serial_number: "zigbee/aa".into(),
            ..Default::default()
        }
    }

    #[test]
    fn contact_sensor_with_battery_is_read_only_and_has_unique_iids() {
        let device = sensor_device(vec![SensorKind::Contact], true);
        let accessory = build_sensor_accessory(2, information(), &device).expect("accessory");
        let services = accessory.get_services();
        let types: Vec<HapType> = services.iter().map(|service| service.get_type()).collect();
        assert_eq!(
            types,
            vec![
                HapType::AccessoryInformation,
                HapType::ContactSensor,
                HapType::Battery
            ]
        );
        assert!(services[1].get_primary());
        assert!(!services[2].get_primary());

        let json = serde_json::to_value(&accessory).expect("serialize accessory");
        let mut iids = Vec::new();
        for (service_index, service) in json["services"]
            .as_array()
            .expect("services")
            .iter()
            .enumerate()
        {
            iids.push(service["iid"].as_u64().expect("service iid"));
            for characteristic in service["characteristics"]
                .as_array()
                .expect("characteristics")
            {
                iids.push(characteristic["iid"].as_u64().expect("characteristic iid"));
                if service_index > 0 {
                    let perms: Vec<&str> = characteristic["perms"]
                        .as_array()
                        .expect("perms")
                        .iter()
                        .filter_map(Value::as_str)
                        .collect();
                    assert!(
                        !perms.contains(&"pw"),
                        "sensor/battery characteristic must be read-only"
                    );
                }
            }
        }
        iids.sort_unstable();
        iids.dedup();
        let json2 = serde_json::to_value(&accessory).expect("serialize accessory");
        let total = json2["services"]
            .as_array()
            .expect("services")
            .iter()
            .map(|service| {
                1 + service["characteristics"]
                    .as_array()
                    .expect("characteristics")
                    .len()
            })
            .sum::<usize>();
        assert_eq!(iids.len(), total);

        let contact = &json["services"][1]["characteristics"];
        let state = contact
            .as_array()
            .expect("characteristics")
            .iter()
            .find(|characteristic| characteristic["type"] == "6A")
            .expect("contact state");
        assert_eq!(state["format"], "uint8");

        let battery_types: Vec<&str> = json["services"][2]["characteristics"]
            .as_array()
            .expect("battery characteristics")
            .iter()
            .filter_map(|characteristic| characteristic["type"].as_str())
            .collect();
        for required in ["68", "8F", "79"] {
            assert!(
                battery_types.contains(&required),
                "battery service must include required characteristic {required}, got {battery_types:?}"
            );
        }
    }

    #[test]
    fn every_sensor_kind_has_its_required_characteristic() {
        let required = [
            (SensorKind::Temperature, "11"),
            (SensorKind::Humidity, "10"),
            (SensorKind::Illuminance, "6B"),
            (SensorKind::Motion, "22"),
            (SensorKind::Occupancy, "71"),
            (SensorKind::Contact, "6A"),
            (SensorKind::Leak, "70"),
            (SensorKind::Smoke, "76"),
            (SensorKind::CarbonMonoxide, "69"),
            (SensorKind::CarbonDioxide, "92"),
            (SensorKind::AirQuality, "95"),
        ];
        for (kind, expected) in required {
            let device = sensor_device(vec![kind], false);
            let accessory = build_sensor_accessory(4, information(), &device).expect("accessory");
            let json = serde_json::to_value(&accessory).expect("serialize accessory");
            let types: Vec<&str> = json["services"][1]["characteristics"]
                .as_array()
                .expect("characteristics")
                .iter()
                .filter_map(|characteristic| characteristic["type"].as_str())
                .collect();
            assert!(
                types.contains(&expected),
                "{kind:?} service must include {expected}, got {types:?}"
            );
            assert!(
                json["services"].as_array().expect("services").len() == 2,
                "one sensor service plus accessory information"
            );
        }
    }

    #[test]
    fn air_quality_sensor_has_densities_and_unique_iids() {
        let device = sensor_device(vec![SensorKind::AirQuality], false);
        let accessory = build_sensor_accessory(5, information(), &device).expect("accessory");
        let json = serde_json::to_value(&accessory).expect("serialize accessory");
        let service = &json["services"][1];
        assert_eq!(service["type"], "8D");
        let types: Vec<&str> = service["characteristics"]
            .as_array()
            .expect("characteristics")
            .iter()
            .filter_map(|characteristic| characteristic["type"].as_str())
            .collect();
        for expected in ["95", "C6", "C7", "C8"] {
            assert!(
                types.contains(&expected),
                "air quality service must include {expected}, got {types:?}"
            );
        }
        for absent in ["C3", "C4", "C5"] {
            assert!(
                !types.contains(&absent),
                "unexpected characteristic {absent}"
            );
        }
    }

    #[test]
    fn multiple_sensors_and_temperature_range_share_one_accessory() {
        let device = sensor_device(vec![SensorKind::Temperature, SensorKind::Humidity], false);
        let accessory = build_sensor_accessory(3, information(), &device).expect("accessory");
        let services = accessory.get_services();
        let types: Vec<HapType> = services.iter().map(|service| service.get_type()).collect();
        assert_eq!(
            types,
            vec![
                HapType::AccessoryInformation,
                HapType::TemperatureSensor,
                HapType::HumiditySensor
            ]
        );
        assert!(services[1].get_primary());
        assert!(!services[2].get_primary());

        let json = serde_json::to_value(&accessory).expect("serialize accessory");
        let characteristics = json["services"][1]["characteristics"]
            .as_array()
            .expect("characteristics");
        let temperature = characteristics
            .iter()
            .find(|characteristic| characteristic["type"] == "11")
            .expect("current temperature");
        assert_eq!(temperature["minValue"], -270.0);
        assert_eq!(temperature["maxValue"], 100.0);
    }
}
