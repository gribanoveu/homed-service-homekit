//! HAP server, accessories and the bridge between HOMEd updates and HAP characteristics.

use std::collections::{BTreeSet, HashMap};
use std::io::Read;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use anyhow::{Context, Result};
use hap::{
    accessory::{
        bridge::BridgeAccessory, lightbulb::LightbulbAccessory, outlet::OutletAccessory,
        switch::SwitchAccessory, AccessoryCategory, AccessoryInformation, HapAccessory,
    },
    characteristic::CharacteristicCallbacks,
    characteristic::HapCharacteristic,
    futures::{lock::Mutex, FutureExt},
    server::{IpServer, Server},
    service::{
        accessory_information::AccessoryInformationService, label::LabelService,
        stateless_programmable_switch::StatelessProgrammableSwitchService, HapService,
    },
    storage::{FileStorage, Storage},
    Config as HapConfig, HapType, Pin,
};
use serde::ser::{Serialize, SerializeStruct, Serializer};
use serde_json::Value;
use tokio::sync::mpsc;

use crate::domain::aids::AidMap;
use crate::domain::command::{Change, CoverSetting, SensorSetting, Setting, ThermostatSetting};
use crate::domain::config::{Config, DeviceConfig, DeviceKind, SwitchKind, MAX_DEVICES};
use crate::domain::endpoint::Endpoint;
use crate::domain::mapping::{self, MAX_MIRED, MIN_MIRED};
use crate::domain::setup_uri::{
    setup_id_from_bytes, setup_uri as build_setup_uri, validate_setup_id,
};
use crate::domain::status::PairingInfo;
use crate::domain::thermostat::ThermostatMode;
use crate::domain::zigbee;
use crate::infra::cover_accessory::CoverAccessory;
use crate::infra::sensor_accessory::build_sensor_accessory;
use crate::infra::thermostat_accessory::ThermostatAccessory;

type AccessoryPtr = Arc<Mutex<Box<dyn HapAccessory>>>;

/// Button accessory: a single Stateless Programmable Switch, or a multi-button
/// panel with a Service Label (`namespace = 1`, numbered buttons 1..N) linked
/// to the numbered switch services.
struct ButtonAccessory {
    id: u64,
    accessory_information: AccessoryInformationService,
    label: Option<LabelService>,
    buttons: Vec<StatelessProgrammableSwitchService>,
}

impl ButtonAccessory {
    async fn new(id: u64, information: AccessoryInformation, button_count: usize) -> Result<Self> {
        let display_name = information.name.clone();
        let accessory_information = information.to_service(1, id)?;
        let info_characteristics = accessory_information.get_characteristics().len() as u64;
        // Service ids follow the generated accessories' allocation: the
        // information service starts at 1 and reserves its characteristics,
        // then the next service id is the first free id after them.
        let mut next_id = 1 + info_characteristics + 1;
        let multi = button_count > 1;
        let mut label = None;
        let mut buttons = Vec::with_capacity(button_count);
        let mut button_iids = Vec::with_capacity(button_count);
        if multi {
            let mut service = LabelService::new(next_id, id);
            service.label_namespace.set_value(Value::from(1u8)).await?;
            service.set_primary(true);
            next_id += 2; // service + label namespace characteristic
            label = Some(service);
        }
        for index in 1..=button_count {
            let mut service = StatelessProgrammableSwitchService::new(next_id, id);
            let service_name = if multi {
                format!("Кнопка {index}")
            } else {
                display_name.clone()
            };
            let mut name = service.name.take().context("generated button has a Name")?;
            name.set_value(Value::from(service_name)).await?;
            service.name = Some(name);
            if multi {
                let mut label_index = service
                    .label_index
                    .take()
                    .context("generated button has a Label Index")?;
                label_index.set_value(Value::from(index as u8)).await?;
                service.label_index = Some(label_index);
                service.set_primary(false);
            } else {
                // A single-button accessory must not carry a Service Label Index.
                service.label_index = None;
                service.set_primary(true);
            }
            button_iids.push(service.get_id());
            buttons.push(service);
            next_id += 4; // service + event + reserved name/label-index slots
        }
        if let Some(service) = label.as_mut() {
            service.set_linked_services(button_iids);
        }
        Ok(Self {
            id,
            accessory_information,
            label,
            buttons,
        })
    }
}

impl HapAccessory for ButtonAccessory {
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
        if let Some(label) = self.label.as_ref() {
            services.push(label);
        }
        for service in &self.buttons {
            services.push(service);
        }
        services
    }

    fn get_mut_services(&mut self) -> Vec<&mut dyn HapService> {
        let mut services: Vec<&mut dyn HapService> = Vec::new();
        services.push(&mut self.accessory_information);
        if let Some(label) = self.label.as_mut() {
            services.push(label);
        }
        for service in &mut self.buttons {
            services.push(service);
        }
        services
    }
}

impl Serialize for ButtonAccessory {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        let mut state = serializer.serialize_struct("HapAccessory", 2)?;
        state.serialize_field("aid", &self.id)?;
        state.serialize_field("services", &self.get_services())?;
        state.end()
    }
}

struct DeviceHandle {
    accessory: AccessoryPtr,
    kind: DeviceKind,
    brightness: bool,
    color: bool,
    color_temperature: bool,
    suppress_on: Arc<AtomicBool>,
    suppress_brightness: Arc<AtomicBool>,
    suppress_hue: Arc<AtomicBool>,
    suppress_saturation: Arc<AtomicBool>,
    suppress_color_temperature: Arc<AtomicBool>,
    suppress_sensor: Arc<AtomicBool>,
    suppress_thermostat: Arc<AtomicBool>,
    suppress_cover: Arc<AtomicBool>,
}

/// The running HAP bridge. Dropping it stops nothing by itself: the server runs
/// until its `run_handle` future (or the process) ends.
pub struct HapBridge {
    server: IpServer,
    devices: HashMap<Endpoint, DeviceHandle>,
    pairing: PairingInfo,
}

fn info(name: &str, manufacturer: &str, model: &str, serial: &str) -> AccessoryInformation {
    AccessoryInformation {
        manufacturer: manufacturer.into(),
        model: model.into(),
        name: name.into(),
        serial_number: serial.into(),
        ..Default::default()
    }
}

/// Forwards a controller-originated On change to the service loop, unless the
/// change is being applied from HOMEd (`suppress` is set).
fn wire_on<C: CharacteristicCallbacks<bool>>(
    characteristic: &mut C,
    label: String,
    endpoint: Endpoint,
    events: mpsc::UnboundedSender<Change>,
    suppress: Arc<AtomicBool>,
) {
    characteristic.on_update(Some(move |current: &bool, new: &bool| {
        if suppress.load(Ordering::SeqCst) {
            return Ok(());
        }
        log::info!("HAP '{label}' On: {current} -> {new}");
        let change = Change {
            endpoint: endpoint.clone(),
            setting: Setting::On(*new),
        };
        if events.send(change).is_err() {
            log::warn!("HAP event loop is gone; dropping On change for {endpoint}");
        }
        Ok(())
    }));
}

fn wire_brightness<C: CharacteristicCallbacks<i32>>(
    characteristic: &mut C,
    label: String,
    endpoint: Endpoint,
    events: mpsc::UnboundedSender<Change>,
    suppress: Arc<AtomicBool>,
) {
    characteristic.on_update(Some(move |current: &i32, new: &i32| {
        if suppress.load(Ordering::SeqCst) {
            return Ok(());
        }
        let percent = (*new).clamp(0, 100) as u8;
        log::info!("HAP '{label}' Brightness: {current} -> {percent}");
        let change = Change {
            endpoint: endpoint.clone(),
            setting: Setting::Brightness(percent),
        };
        if events.send(change).is_err() {
            log::warn!("HAP event loop is gone; dropping Brightness change for {endpoint}");
        }
        Ok(())
    }));
}

fn wire_hue<C: CharacteristicCallbacks<f32>>(
    characteristic: &mut C,
    label: String,
    endpoint: Endpoint,
    events: mpsc::UnboundedSender<Change>,
    suppress: Arc<AtomicBool>,
) {
    characteristic.on_update(Some(move |current: &f32, new: &f32| {
        if suppress.load(Ordering::SeqCst) {
            return Ok(());
        }
        let hue = ((*new).round() as i64).rem_euclid(360) as u16;
        log::info!("HAP '{label}' Hue: {current} -> {hue}");
        let change = Change {
            endpoint: endpoint.clone(),
            setting: Setting::Hue(hue),
        };
        if events.send(change).is_err() {
            log::warn!("HAP event loop is gone; dropping Hue change for {endpoint}");
        }
        Ok(())
    }));
}

fn wire_saturation<C: CharacteristicCallbacks<f32>>(
    characteristic: &mut C,
    label: String,
    endpoint: Endpoint,
    events: mpsc::UnboundedSender<Change>,
    suppress: Arc<AtomicBool>,
) {
    characteristic.on_update(Some(move |current: &f32, new: &f32| {
        if suppress.load(Ordering::SeqCst) {
            return Ok(());
        }
        let saturation = (*new).round().clamp(0.0, 100.0) as u8;
        log::info!("HAP '{label}' Saturation: {current} -> {saturation}");
        let change = Change {
            endpoint: endpoint.clone(),
            setting: Setting::Saturation(saturation),
        };
        if events.send(change).is_err() {
            log::warn!("HAP event loop is gone; dropping Saturation change for {endpoint}");
        }
        Ok(())
    }));
}

async fn configure_color_temperature<C: HapCharacteristic>(characteristic: &mut C) -> Result<()> {
    characteristic.set_min_value(Some(Value::from(i32::from(MIN_MIRED))))?;
    characteristic.set_max_value(Some(Value::from(i32::from(MAX_MIRED))))?;
    // hap-rs initializes ColorTemperature to its generated minimum 140, which is
    // below the HAP range we advertise (153..370); Apple Home rejects an
    // out-of-range characteristic value as "Accessory out of compliance".
    let current = characteristic.get_value().await?;
    let mired = current
        .as_i64()
        .unwrap_or(i64::from(MIN_MIRED))
        .clamp(i64::from(MIN_MIRED), i64::from(MAX_MIRED)) as i32;
    characteristic.set_value(Value::from(mired)).await?;
    Ok(())
}

fn wire_color_temperature<C: CharacteristicCallbacks<i32>>(
    characteristic: &mut C,
    label: String,
    endpoint: Endpoint,
    events: mpsc::UnboundedSender<Change>,
    suppress: Arc<AtomicBool>,
) {
    characteristic.on_update(Some(move |current: &i32, new: &i32| {
        if suppress.load(Ordering::SeqCst) {
            return Ok(());
        }
        let mired = (*new).clamp(i32::from(MIN_MIRED), i32::from(MAX_MIRED)) as u16;
        log::info!("HAP '{label}' ColorTemperature: {current} -> {mired}");
        let change = Change {
            endpoint: endpoint.clone(),
            setting: Setting::ColorTemperature(mired),
        };
        if events.send(change).is_err() {
            log::warn!("HAP event loop is gone; dropping ColorTemperature change for {endpoint}");
        }
        Ok(())
    }));
}

fn wire_target_temperature<C: CharacteristicCallbacks<f32>>(
    characteristic: &mut C,
    label: String,
    endpoint: Endpoint,
    events: mpsc::UnboundedSender<Change>,
    suppress: Arc<AtomicBool>,
) {
    characteristic.on_update(Some(move |current: &f32, new: &f32| {
        if suppress.load(Ordering::SeqCst) {
            return Ok(());
        }
        log::info!("HAP '{label}' TargetTemperature: {current} -> {new}");
        let change = Change {
            endpoint: endpoint.clone(),
            setting: Setting::Thermostat(ThermostatSetting::TargetTemperature(f64::from(*new))),
        };
        if events.send(change).is_err() {
            log::warn!("HAP event loop is gone; dropping TargetTemperature change for {endpoint}");
        }
        Ok(())
    }));
}

fn wire_target_heating_cooling_state<C: CharacteristicCallbacks<u8>>(
    characteristic: &mut C,
    label: String,
    endpoint: Endpoint,
    events: mpsc::UnboundedSender<Change>,
    suppress: Arc<AtomicBool>,
) {
    characteristic.on_update(Some(move |current: &u8, new: &u8| {
        if suppress.load(Ordering::SeqCst) {
            return Ok(());
        }
        let Some(mode) = ThermostatMode::from_hap(*new) else {
            log::warn!("ignoring unknown thermostat mode {new} from Home for {endpoint}");
            return Ok(());
        };
        log::info!("HAP '{label}' TargetHeatingCoolingState: {current} -> {new}");
        let change = Change {
            endpoint: endpoint.clone(),
            setting: Setting::Thermostat(ThermostatSetting::TargetHeatingCoolingState(mode)),
        };
        if events.send(change).is_err() {
            log::warn!(
                "HAP event loop is gone; dropping TargetHeatingCoolingState change for {endpoint}"
            );
        }
        Ok(())
    }));
}

fn wire_cover_target_position<C: CharacteristicCallbacks<u8>>(
    characteristic: &mut C,
    label: String,
    endpoint: Endpoint,
    events: mpsc::UnboundedSender<Change>,
    suppress: Arc<AtomicBool>,
) {
    characteristic.on_update(Some(move |current: &u8, new: &u8| {
        if suppress.load(Ordering::SeqCst) {
            return Ok(());
        }
        log::info!("HAP '{label}' TargetPosition: {current} -> {new}");
        let change = Change {
            endpoint: endpoint.clone(),
            setting: Setting::Cover(CoverSetting::TargetPosition(*new)),
        };
        if events.send(change).is_err() {
            log::warn!("HAP event loop is gone; dropping TargetPosition change for {endpoint}");
        }
        Ok(())
    }));
}

fn wire_cover_hold_position<C: CharacteristicCallbacks<bool>>(
    characteristic: &mut C,
    label: String,
    endpoint: Endpoint,
    events: mpsc::UnboundedSender<Change>,
    suppress: Arc<AtomicBool>,
) {
    characteristic.on_update(Some(move |current: &bool, new: &bool| {
        if suppress.load(Ordering::SeqCst) || !*new {
            return Ok(());
        }
        log::info!("HAP '{label}' HoldPosition: {current} -> {new}");
        let change = Change {
            endpoint: endpoint.clone(),
            setting: Setting::Cover(CoverSetting::HoldPosition),
        };
        if events.send(change).is_err() {
            log::warn!("HAP event loop is gone; dropping HoldPosition change for {endpoint}");
        }
        Ok(())
    }));
}

fn wire_cover_target_door_state<C: CharacteristicCallbacks<u8>>(
    characteristic: &mut C,
    label: String,
    endpoint: Endpoint,
    events: mpsc::UnboundedSender<Change>,
    suppress: Arc<AtomicBool>,
) {
    characteristic.on_update(Some(move |current: &u8, new: &u8| {
        if suppress.load(Ordering::SeqCst) {
            return Ok(());
        }
        log::info!("HAP '{label}' TargetDoorState: {current} -> {new}");
        let change = Change {
            endpoint: endpoint.clone(),
            setting: Setting::Cover(CoverSetting::TargetDoorState(*new)),
        };
        if events.send(change).is_err() {
            log::warn!("HAP event loop is gone; dropping TargetDoorState change for {endpoint}");
        }
        Ok(())
    }));
}

fn cover_hap_value(setting: CoverSetting) -> Option<(HapType, Value)> {
    match setting {
        CoverSetting::CurrentPosition(position) => {
            Some((HapType::CurrentPosition, Value::from(position)))
        }
        CoverSetting::TargetPosition(position) => {
            Some((HapType::TargetPosition, Value::from(position)))
        }
        CoverSetting::PositionState(state) => Some((HapType::PositionState, Value::from(state))),
        CoverSetting::CurrentDoorState(state) => {
            Some((HapType::CurrentDoorState, Value::from(state)))
        }
        CoverSetting::TargetDoorState(state) => {
            Some((HapType::TargetDoorState, Value::from(state)))
        }
        CoverSetting::HoldPosition => None,
    }
}

fn thermostat_hap_value(setting: ThermostatSetting) -> (HapType, Value) {
    match setting {
        ThermostatSetting::CurrentTemperature(value) => {
            (HapType::CurrentTemperature, f32_value(value as f32))
        }
        ThermostatSetting::TargetTemperature(value) => {
            (HapType::TargetTemperature, f32_value(value as f32))
        }
        ThermostatSetting::CurrentHeatingCoolingState(state) => {
            (HapType::CurrentHeatingCoolingState, Value::from(state))
        }
        ThermostatSetting::TargetHeatingCoolingState(mode) => (
            HapType::TargetHeatingCoolingState,
            Value::from(mode.hap_code()),
        ),
    }
}

fn f32_value(value: f32) -> Value {
    serde_json::to_value(value).unwrap_or(Value::Null)
}

fn sensor_hap_value(setting: SensorSetting) -> (HapType, Value) {
    match setting {
        SensorSetting::Temperature(value) => (HapType::CurrentTemperature, f32_value(value as f32)),
        SensorSetting::Humidity(value) => {
            (HapType::CurrentRelativeHumidity, f32_value(value as f32))
        }
        SensorSetting::Illuminance(value) => (HapType::CurrentLightLevel, f32_value(value as f32)),
        SensorSetting::Motion(detected) => (HapType::MotionDetected, Value::from(detected)),
        SensorSetting::Occupancy(detected) => (
            HapType::OccupancyDetected,
            Value::from(mapping::sensor_flag_state(detected)),
        ),
        SensorSetting::Contact(open) => (
            HapType::ContactSensorState,
            Value::from(mapping::contact_sensor_state(open)),
        ),
        SensorSetting::Leak(detected) => (
            HapType::LeakDetected,
            Value::from(mapping::sensor_flag_state(detected)),
        ),
        SensorSetting::Smoke(detected) => (
            HapType::SmokeDetected,
            Value::from(mapping::sensor_flag_state(detected)),
        ),
        SensorSetting::CarbonMonoxide(detected) => (
            HapType::CarbonMonoxideDetected,
            Value::from(mapping::sensor_flag_state(detected)),
        ),
        SensorSetting::CarbonDioxideDetected(detected) => (
            HapType::CarbonDioxideDetected,
            Value::from(mapping::sensor_flag_state(detected)),
        ),
        SensorSetting::CarbonDioxideLevel(value) => {
            (HapType::CarbonDioxideLevel, f32_value(value as f32))
        }
        SensorSetting::AirQuality(category) => (HapType::CurrentAirQuality, Value::from(category)),
        SensorSetting::Pm2_5(value) => (HapType::Pm2_5Density, f32_value(value as f32)),
        SensorSetting::Pm10(value) => (HapType::Pm10Density, f32_value(value as f32)),
        SensorSetting::Voc(value) => (
            HapType::VolatileOrganicCompoundDensity,
            f32_value(value as f32),
        ),
        SensorSetting::Battery(level) => (HapType::BatteryLevel, Value::from(level)),
        SensorSetting::BatteryLow(low) => (
            HapType::StatusLowBattery,
            Value::from(mapping::sensor_flag_state(low)),
        ),
        SensorSetting::Tamper(tampered) => (
            HapType::StatusTampered,
            Value::from(mapping::sensor_flag_state(tampered)),
        ),
        SensorSetting::Fault(fault) => (
            HapType::StatusFault,
            Value::from(mapping::sensor_flag_state(fault)),
        ),
    }
}

impl HapBridge {
    /// Loads (or creates) the HAP identity in `[hap].storage_dir`, starts the
    /// HAP server and adds the bridge and one accessory per configured device.
    ///
    /// Controller-originated characteristic changes arrive on the returned
    /// receiver; changes applied by [`HapBridge::apply`] do not.
    pub async fn start(
        config: &Config,
        device_list: &[DeviceConfig],
    ) -> Result<(Self, mpsc::UnboundedReceiver<Change>)> {
        let (events_tx, events_rx) = mpsc::unbounded_channel();

        let storage_dir = &config.hap.storage_dir;
        let mut storage = FileStorage::new(storage_dir)
            .await
            .with_context(|| format!("opening HAP storage {}", storage_dir.display()))?;
        let paired = storage
            .count_pairings()
            .await
            .context("counting HAP pairings")?
            > 0;

        let identity_path = storage_dir.join("config.json");
        let mut hap_config: HapConfig = if identity_path.exists() {
            let stored = storage.load_config().await.with_context(|| {
                format!("loading HAP identity from {}", identity_path.display())
            })?;
            if stored.name != config.hap.name {
                log::warn!(
                    "[hap].name '{}' differs from stored HAP name '{}'; keeping the stored identity (renaming breaks pairing)",
                    config.hap.name,
                    stored.name
                );
            }
            stored
        } else {
            let pin: [u8; 8] = config.hap.pin_digits().context("invalid [hap].pin")?;
            let created = HapConfig {
                pin: Pin::new(pin).context("creating HAP PIN")?,
                name: config.hap.name.clone(),
                category: AccessoryCategory::Bridge,
                port: config.hap.port,
                ..Default::default()
            };
            storage
                .save_config(&created)
                .await
                .context("saving new HAP identity")?;
            log::info!(
                "created HAP identity '{}' in {} (PIN {})",
                created.name,
                storage_dir.display(),
                config.hap.pin
            );
            created
        };

        hap_config.port = config.hap.port;
        if let Some(host) = config.hap.host {
            hap_config.host = host;
        } else {
            hap_config.redetermine_local_ip();
        }

        log::info!(
            "HAP bridge '{}' on {}:{} with {} device(s)",
            hap_config.name,
            hap_config.host,
            hap_config.port,
            device_list.len()
        );

        let setup_id = load_or_create_setup_id(storage_dir)?;
        hap_config.set_setup_id(&setup_id);
        let setup_uri = build_setup_uri(
            &hap_config.pin.to_string(),
            &setup_id,
            hap_config.category as u8,
        )
        .context("building HomeKit setup URI")?;
        let pairing = PairingInfo {
            name: hap_config.name.clone(),
            code: hap_config.pin.to_string(),
            setup_uri,
            host: hap_config.host.to_string(),
            port: hap_config.port,
            paired,
        };

        // Bump the configuration number on every start: Apple Home re-reads
        // /accessories when c# changes, which is how renamed accessories (and
        // Discovery changes) reach the controller.
        hap_config.configuration_number = hap_config.configuration_number.saturating_add(1);
        storage
            .save_config(&hap_config)
            .await
            .context("saving HAP configuration number")?;

        let aid_map_path = storage_dir.join("aid_map.json");
        let mut aid_map = load_aid_map(&aid_map_path, &config.devices)?;

        let bridge = BridgeAccessory::new(
            1,
            info(&hap_config.name, "homed-homekit", "bridge", "bridge"),
        )?;
        let server = IpServer::new(hap_config, storage)
            .await
            .context("starting HAP server")?;
        let _bridge = server.add_accessory(bridge).await?;

        let mut devices = HashMap::new();
        for device in device_list {
            let Some(aid) = aid_map.aid(&device.endpoint) else {
                log::warn!(
                    "no free HAP accessory id for {} (limit {MAX_DEVICES} devices); skipping",
                    device.endpoint
                );
                continue;
            };
            let endpoint = device.endpoint.clone();
            let endpoint_text = endpoint.to_string();
            let accessory_info = || info(&device.name, "HOMEd", &endpoint_text, &endpoint_text);
            let suppress_brightness = Arc::new(AtomicBool::new(false));
            let suppress_hue = Arc::new(AtomicBool::new(false));
            let suppress_saturation = Arc::new(AtomicBool::new(false));
            let suppress_color_temperature = Arc::new(AtomicBool::new(false));
            let suppress_sensor = Arc::new(AtomicBool::new(false));
            let suppress_thermostat = Arc::new(AtomicBool::new(false));
            let suppress_cover = Arc::new(AtomicBool::new(false));
            match device.kind {
                DeviceKind::Light => {
                    let brightness = device.brightness_enabled();
                    let color = device.color_enabled();
                    let color_temperature = device.color_temperature_enabled();
                    let mut accessory = LightbulbAccessory::new(aid, accessory_info())?;
                    accessory.lightbulb.name = None;
                    if !brightness {
                        accessory.lightbulb.brightness = None;
                    }
                    if !color {
                        accessory.lightbulb.hue = None;
                        accessory.lightbulb.saturation = None;
                    }
                    if !color_temperature {
                        accessory.lightbulb.color_temperature = None;
                    } else if let Some(color_temperature_characteristic) =
                        accessory.lightbulb.color_temperature.as_mut()
                    {
                        configure_color_temperature(color_temperature_characteristic).await?;
                    }
                    let suppress_on = Arc::new(AtomicBool::new(false));
                    wire_on(
                        &mut accessory.lightbulb.power_state,
                        device.name.clone(),
                        endpoint.clone(),
                        events_tx.clone(),
                        Arc::clone(&suppress_on),
                    );
                    if let Some(brightness_characteristic) = accessory.lightbulb.brightness.as_mut()
                    {
                        wire_brightness(
                            brightness_characteristic,
                            device.name.clone(),
                            endpoint.clone(),
                            events_tx.clone(),
                            Arc::clone(&suppress_brightness),
                        );
                    }
                    if let Some(hue_characteristic) = accessory.lightbulb.hue.as_mut() {
                        wire_hue(
                            hue_characteristic,
                            device.name.clone(),
                            endpoint.clone(),
                            events_tx.clone(),
                            Arc::clone(&suppress_hue),
                        );
                    }
                    if let Some(saturation_characteristic) = accessory.lightbulb.saturation.as_mut()
                    {
                        wire_saturation(
                            saturation_characteristic,
                            device.name.clone(),
                            endpoint.clone(),
                            events_tx.clone(),
                            Arc::clone(&suppress_saturation),
                        );
                    }
                    if let Some(color_temperature_characteristic) =
                        accessory.lightbulb.color_temperature.as_mut()
                    {
                        wire_color_temperature(
                            color_temperature_characteristic,
                            device.name.clone(),
                            endpoint.clone(),
                            events_tx.clone(),
                            Arc::clone(&suppress_color_temperature),
                        );
                    }
                    let accessory = server.add_accessory(accessory).await?;
                    devices.insert(
                        endpoint,
                        DeviceHandle {
                            accessory,
                            kind: DeviceKind::Light,
                            brightness,
                            color,
                            color_temperature,
                            suppress_on,
                            suppress_brightness,
                            suppress_hue,
                            suppress_saturation,
                            suppress_color_temperature,
                            suppress_sensor,
                            suppress_thermostat,
                            suppress_cover,
                        },
                    );
                }
                DeviceKind::Switch => {
                    let suppress_on = Arc::new(AtomicBool::new(false));
                    let accessory = match device.effective_switch_kind() {
                        Some(SwitchKind::Outlet) => {
                            let mut accessory = OutletAccessory::new(aid, accessory_info())?;
                            wire_on(
                                &mut accessory.outlet.power_state,
                                device.name.clone(),
                                endpoint.clone(),
                                events_tx.clone(),
                                Arc::clone(&suppress_on),
                            );
                            server.add_accessory(accessory).await?
                        }
                        Some(SwitchKind::Switch) | None => {
                            let mut accessory = SwitchAccessory::new(aid, accessory_info())?;
                            wire_on(
                                &mut accessory.switch.power_state,
                                device.name.clone(),
                                endpoint.clone(),
                                events_tx.clone(),
                                Arc::clone(&suppress_on),
                            );
                            server.add_accessory(accessory).await?
                        }
                    };
                    devices.insert(
                        endpoint,
                        DeviceHandle {
                            accessory,
                            kind: DeviceKind::Switch,
                            brightness: false,
                            color: false,
                            color_temperature: false,
                            suppress_on,
                            suppress_brightness,
                            suppress_hue,
                            suppress_saturation,
                            suppress_color_temperature,
                            suppress_sensor,
                            suppress_thermostat,
                            suppress_cover,
                        },
                    );
                }
                DeviceKind::Sensor => {
                    let suppress_on = Arc::new(AtomicBool::new(false));
                    let accessory = build_sensor_accessory(aid, accessory_info(), device)?;
                    let accessory = server.add_accessory(accessory).await?;
                    devices.insert(
                        endpoint,
                        DeviceHandle {
                            accessory,
                            kind: DeviceKind::Sensor,
                            brightness: false,
                            color: false,
                            color_temperature: false,
                            suppress_on,
                            suppress_brightness,
                            suppress_hue,
                            suppress_saturation,
                            suppress_color_temperature,
                            suppress_sensor,
                            suppress_thermostat,
                            suppress_cover,
                        },
                    );
                }
                DeviceKind::Thermostat => {
                    let suppress_on = Arc::new(AtomicBool::new(false));
                    let mut accessory = ThermostatAccessory::new(aid, accessory_info(), device)?;
                    wire_target_temperature(
                        &mut accessory.thermostat.target_temperature,
                        device.name.clone(),
                        endpoint.clone(),
                        events_tx.clone(),
                        Arc::clone(&suppress_thermostat),
                    );
                    wire_target_heating_cooling_state(
                        &mut accessory.thermostat.target_heating_cooling_state,
                        device.name.clone(),
                        endpoint.clone(),
                        events_tx.clone(),
                        Arc::clone(&suppress_thermostat),
                    );
                    let accessory = server.add_accessory(accessory).await?;
                    devices.insert(
                        endpoint,
                        DeviceHandle {
                            accessory,
                            kind: DeviceKind::Thermostat,
                            brightness: false,
                            color: false,
                            color_temperature: false,
                            suppress_on,
                            suppress_brightness,
                            suppress_hue,
                            suppress_saturation,
                            suppress_color_temperature,
                            suppress_sensor,
                            suppress_thermostat,
                            suppress_cover,
                        },
                    );
                }
                DeviceKind::Cover => {
                    let suppress_on = Arc::new(AtomicBool::new(false));
                    let mut accessory = CoverAccessory::new(aid, accessory_info(), device)?;
                    if let Some(window_covering) = accessory.window_covering.as_mut() {
                        wire_cover_target_position(
                            &mut window_covering.target_position,
                            device.name.clone(),
                            endpoint.clone(),
                            events_tx.clone(),
                            Arc::clone(&suppress_cover),
                        );
                        if let Some(hold_position) = window_covering.hold_position.as_mut() {
                            wire_cover_hold_position(
                                hold_position,
                                device.name.clone(),
                                endpoint.clone(),
                                events_tx.clone(),
                                Arc::clone(&suppress_cover),
                            );
                        }
                    }
                    if let Some(garage) = accessory.garage_door_opener.as_mut() {
                        wire_cover_target_door_state(
                            &mut garage.target_door_state,
                            device.name.clone(),
                            endpoint.clone(),
                            events_tx.clone(),
                            Arc::clone(&suppress_cover),
                        );
                    }
                    let accessory = server.add_accessory(accessory).await?;
                    devices.insert(
                        endpoint,
                        DeviceHandle {
                            accessory,
                            kind: DeviceKind::Cover,
                            brightness: false,
                            color: false,
                            color_temperature: false,
                            suppress_on,
                            suppress_brightness,
                            suppress_hue,
                            suppress_saturation,
                            suppress_color_temperature,
                            suppress_sensor,
                            suppress_thermostat,
                            suppress_cover,
                        },
                    );
                }
                DeviceKind::Button => {
                    let suppress_on = Arc::new(AtomicBool::new(false));
                    let button_count = if device.buttons.is_empty() {
                        1
                    } else {
                        device.buttons.len()
                    };
                    let accessory =
                        ButtonAccessory::new(aid, accessory_info(), button_count).await?;
                    let accessory = server.add_accessory(accessory).await?;
                    devices.insert(
                        endpoint,
                        DeviceHandle {
                            accessory,
                            kind: DeviceKind::Button,
                            brightness: false,
                            color: false,
                            color_temperature: false,
                            suppress_on,
                            suppress_brightness,
                            suppress_hue,
                            suppress_saturation,
                            suppress_color_temperature,
                            suppress_sensor,
                            suppress_thermostat,
                            suppress_cover,
                        },
                    );
                }
                DeviceKind::IrButton => {
                    let suppress_on = Arc::new(AtomicBool::new(false));
                    let mut accessory = SwitchAccessory::new(aid, accessory_info())?;
                    wire_on(
                        &mut accessory.switch.power_state,
                        device.name.clone(),
                        endpoint.clone(),
                        events_tx.clone(),
                        Arc::clone(&suppress_on),
                    );
                    let accessory = server.add_accessory(accessory).await?;
                    devices.insert(
                        endpoint,
                        DeviceHandle {
                            accessory,
                            kind: DeviceKind::IrButton,
                            brightness: false,
                            color: false,
                            color_temperature: false,
                            suppress_on,
                            suppress_brightness,
                            suppress_hue,
                            suppress_saturation,
                            suppress_color_temperature,
                            suppress_sensor,
                            suppress_thermostat,
                            suppress_cover,
                        },
                    );
                }
            }
        }
        save_aid_map(&aid_map_path, &aid_map)?;
        log::info!(
            "HAP device map {}: {} endpoint(s), next aid {}",
            aid_map_path.display(),
            devices.len(),
            aid_map.next_aid()
        );
        log::info!("{} accessory(ies) added", devices.len());

        Ok((
            Self {
                server,
                devices,
                pairing,
            },
            events_rx,
        ))
    }

    /// Pairing code and address of the running HAP identity (stored identity wins).
    pub fn pairing_info(&self) -> &PairingInfo {
        &self.pairing
    }

    /// Future driving the HAP server (TCP listener and mDNS responder).
    pub fn run_handle(&self) -> hap::futures::future::BoxFuture<'static, hap::Result<()>> {
        let server = self.server.clone();
        async move { server.run_handle().await }.boxed()
    }

    /// Applies a HOMEd-originated change to the HAP characteristic. Skips the
    /// write when the characteristic already has the value, and suppresses the
    /// characteristic callback while writing so the change is not echoed back
    /// to HOMEd.
    pub async fn apply(&self, change: &Change) -> Result<()> {
        let Some(device) = self.devices.get(&change.endpoint) else {
            log::warn!(
                "ignoring HAP update for unknown endpoint {}",
                change.endpoint
            );
            return Ok(());
        };
        if let Setting::Button { index, event } = change.setting {
            if device.kind != DeviceKind::Button {
                log::warn!(
                    "ignoring button update for {} (not a button)",
                    change.endpoint
                );
                return Ok(());
            }
            let mut accessory = device.accessory.lock().await;
            let mut target_iid = None;
            {
                let services = accessory.get_mut_services();
                for service in services {
                    if service.get_type() != HapType::StatelessProgrammableSwitch {
                        continue;
                    }
                    if index == 0 {
                        target_iid = Some(service.get_id());
                        break;
                    }
                    let matches = match service.get_mut_characteristic(HapType::LabelIndex) {
                        Some(label_index) => match label_index.get_value().await {
                            Ok(Value::Number(number)) => number.as_u64() == Some(u64::from(index)),
                            _ => false,
                        },
                        None => false,
                    };
                    if matches {
                        target_iid = Some(service.get_id());
                        break;
                    }
                }
            }
            let Some(target_iid) = target_iid else {
                anyhow::bail!(
                    "HAP button service {} missing for {}",
                    index,
                    change.endpoint
                );
            };
            let services = accessory.get_mut_services();
            let Some(service) = services
                .into_iter()
                .find(|service| service.get_id() == target_iid)
            else {
                anyhow::bail!(
                    "HAP button service iid {} missing for {}",
                    target_iid,
                    change.endpoint
                );
            };
            let Some(characteristic) =
                service.get_mut_characteristic(HapType::ProgrammableSwitchEvent)
            else {
                anyhow::bail!(
                    "HAP characteristic ProgrammableSwitchEvent missing for {}",
                    change.endpoint
                );
            };
            // A button event is momentary: always write it so repeated clicks
            // with the same code still emit a HAP event notification.
            return characteristic
                .set_value(Value::from(event.hap_code()))
                .await
                .map_err(|error| {
                    anyhow::anyhow!(
                        "setting ProgrammableSwitchEvent for {} in HAP: {error}",
                        change.endpoint
                    )
                });
        }
        let (hap_type, desired, suppress) = match change.setting {
            Setting::On(on) => {
                if matches!(
                    device.kind,
                    DeviceKind::Sensor | DeviceKind::Thermostat | DeviceKind::Cover
                ) {
                    log::warn!(
                        "ignoring On update for {} (read-only device)",
                        change.endpoint
                    );
                    return Ok(());
                }
                (
                    HapType::PowerState,
                    Value::Bool(on),
                    Arc::clone(&device.suppress_on),
                )
            }
            Setting::Brightness(percent) => {
                if device.kind != DeviceKind::Light || !device.brightness {
                    log::warn!(
                        "ignoring Brightness update for {} (not a light with brightness)",
                        change.endpoint
                    );
                    return Ok(());
                }
                (
                    HapType::Brightness,
                    Value::from(i32::from(percent)),
                    Arc::clone(&device.suppress_brightness),
                )
            }
            Setting::Hue(hue) => {
                if device.kind != DeviceKind::Light || !device.color {
                    log::warn!(
                        "ignoring Hue update for {} (not a light with colour)",
                        change.endpoint
                    );
                    return Ok(());
                }
                (
                    HapType::Hue,
                    Value::from(f64::from(hue)),
                    Arc::clone(&device.suppress_hue),
                )
            }
            Setting::Saturation(saturation) => {
                if device.kind != DeviceKind::Light || !device.color {
                    log::warn!(
                        "ignoring Saturation update for {} (not a light with colour)",
                        change.endpoint
                    );
                    return Ok(());
                }
                (
                    HapType::Saturation,
                    Value::from(f64::from(saturation)),
                    Arc::clone(&device.suppress_saturation),
                )
            }
            Setting::ColorTemperature(mired) => {
                if device.kind != DeviceKind::Light || !device.color_temperature {
                    log::warn!(
                        "ignoring ColorTemperature update for {} (not a light with colour temperature)",
                        change.endpoint
                    );
                    return Ok(());
                }
                (
                    HapType::ColorTemperature,
                    Value::from(i32::from(mired)),
                    Arc::clone(&device.suppress_color_temperature),
                )
            }
            Setting::Sensor(setting) => {
                let accessory_setting = matches!(
                    &setting,
                    SensorSetting::Battery(_)
                        | SensorSetting::BatteryLow(_)
                        | SensorSetting::Tamper(_)
                        | SensorSetting::Fault(_)
                );
                if device.kind != DeviceKind::Sensor
                    && !(device.kind == DeviceKind::Thermostat && accessory_setting)
                {
                    log::warn!(
                        "ignoring sensor update for {} (not a sensor)",
                        change.endpoint
                    );
                    return Ok(());
                }
                let (hap_type, value) = sensor_hap_value(setting);
                (hap_type, value, Arc::clone(&device.suppress_sensor))
            }
            Setting::Thermostat(setting) => {
                if device.kind != DeviceKind::Thermostat {
                    log::warn!(
                        "ignoring thermostat update for {} (not a thermostat)",
                        change.endpoint
                    );
                    return Ok(());
                }
                let (hap_type, value) = thermostat_hap_value(setting);
                (hap_type, value, Arc::clone(&device.suppress_thermostat))
            }
            Setting::Cover(setting) => {
                if device.kind != DeviceKind::Cover {
                    log::warn!(
                        "ignoring cover update for {} (not a cover)",
                        change.endpoint
                    );
                    return Ok(());
                }
                let Some((hap_type, value)) = cover_hap_value(setting) else {
                    return Ok(());
                };
                (hap_type, value, Arc::clone(&device.suppress_cover))
            }
            Setting::Button { .. } => return Ok(()),
        };

        let mut accessory = device.accessory.lock().await;
        let mut found = None;
        for service in accessory.get_mut_services() {
            if let Some(characteristic) = service.get_mut_characteristic(hap_type) {
                found = Some(characteristic);
                break;
            }
        }
        let Some(characteristic) = found else {
            anyhow::bail!(
                "HAP characteristic {:?} missing for {}",
                hap_type,
                change.endpoint
            );
        };
        let current = characteristic.get_value().await.map_err(|error| {
            anyhow::anyhow!("reading {:?} for {}: {error}", hap_type, change.endpoint)
        })?;
        if current == desired {
            return Ok(());
        }

        suppress.store(true, Ordering::SeqCst);
        let result = characteristic.set_value(desired).await;
        suppress.store(false, Ordering::SeqCst);
        result.map_err(|error| {
            anyhow::anyhow!(
                "setting {:?} for {} in HAP: {error}",
                hap_type,
                change.endpoint
            )
        })
    }
}

/// Whether HAP storage currently has at least one controller pairing file.
pub fn is_paired(config: &Config) -> bool {
    is_paired_in(&config.hap.storage_dir)
}

fn is_paired_in(storage_dir: &Path) -> bool {
    std::fs::read_dir(storage_dir.join("pairings"))
        .map(|entries| {
            entries
                .filter_map(|entry| entry.ok())
                .any(|entry| entry.path().is_file())
        })
        .unwrap_or(false)
}

/// Removes all controller pairings from HAP storage (factory reset of the
/// pairing only: bridge name, PIN, device id, setup id, aid map and config stay).
/// The running HAP server keeps its in-memory pairings, so callers must restart
/// the service afterwards; on startup hap-rs then advertises `sf=1`.
pub fn reset_pairings(config: &Config) -> Result<usize> {
    reset_pairings_in(&config.hap.storage_dir)
}

fn reset_pairings_in(storage_dir: &Path) -> Result<usize> {
    let pairings_dir = storage_dir.join("pairings");
    if !pairings_dir.exists() {
        return Ok(0);
    }
    let mut removed = 0;
    for entry in std::fs::read_dir(&pairings_dir)
        .with_context(|| format!("reading HAP pairings {}", pairings_dir.display()))?
    {
        let entry =
            entry.with_context(|| format!("reading HAP pairings {}", pairings_dir.display()))?;
        let path = entry.path();
        if path.is_file() {
            std::fs::remove_file(&path)
                .with_context(|| format!("removing HAP pairing {}", path.display()))?;
            removed += 1;
        }
    }
    Ok(removed)
}

/// Loads the stored 4-character HomeKit Setup ID or creates it once with
/// random bytes. The Setup ID is part of the QR label identity (not a secret)
/// and stays stable across restarts.
fn load_or_create_setup_id(storage_dir: &Path) -> Result<String> {
    let path = storage_dir.join("setup_id");
    if path.exists() {
        let raw = std::fs::read_to_string(&path)
            .with_context(|| format!("reading HAP setup id {}", path.display()))?;
        let setup_id = raw.trim().to_string();
        validate_setup_id(&setup_id)
            .map_err(|error| anyhow::anyhow!("invalid HAP setup id {}: {error}", path.display()))?;
        return Ok(setup_id);
    }

    let mut bytes = [0u8; 4];
    std::fs::File::open("/dev/urandom")
        .context("opening /dev/urandom for HAP setup id")?
        .read_exact(&mut bytes)
        .context("reading /dev/urandom for HAP setup id")?;
    let setup_id = setup_id_from_bytes(&bytes).context("generating HAP setup id")?;
    std::fs::write(&path, &setup_id)
        .with_context(|| format!("writing HAP setup id {}", path.display()))?;
    log::info!("created HAP setup id {setup_id} in {}", path.display());
    Ok(setup_id)
}

/// HOMEd services referenced by endpoints known from `aid_map.json`.
/// Discovery waits for their retained status after boot so a paired bridge is
/// not started with a partial device list while HOMEd services are still starting.
pub fn known_services(storage_dir: &Path) -> Vec<String> {
    let path = storage_dir.join("aid_map.json");
    let Ok(raw) = std::fs::read_to_string(&path) else {
        return Vec::new();
    };
    let Ok(map) = serde_json::from_str::<AidMap>(&raw) else {
        return Vec::new();
    };
    let mut services = BTreeSet::new();
    for key in map.endpoint_keys() {
        if let Ok(endpoint) = Endpoint::parse(key) {
            if !zigbee::is_permit_join_endpoint(&endpoint) {
                services.insert(endpoint.service().to_string());
            }
        }
    }
    services.into_iter().collect()
}

/// Loads the endpoint -> aid map, seeding it from the explicit `[[device]]`
/// order on first run (that keeps the aids of an existing paired setup).
fn load_aid_map(path: &Path, seed_devices: &[DeviceConfig]) -> Result<AidMap> {
    if path.exists() {
        let raw = std::fs::read_to_string(path)
            .with_context(|| format!("reading HAP device map {}", path.display()))?;
        let map: AidMap = serde_json::from_str(&raw)
            .with_context(|| format!("parsing HAP device map {}", path.display()))?;
        map.normalize()
            .map_err(|error| anyhow::anyhow!("invalid HAP device map {}: {error}", path.display()))
    } else {
        let seed: Vec<_> = seed_devices
            .iter()
            .map(|device| device.endpoint.clone())
            .collect();
        Ok(AidMap::seeded(&seed))
    }
}

fn save_aid_map(path: &Path, map: &AidMap) -> Result<()> {
    let temporary = path.with_extension("json.tmp");
    let raw = serde_json::to_vec_pretty(map).context("serializing HAP device map")?;
    std::fs::write(&temporary, raw)
        .with_context(|| format!("writing HAP device map {}", temporary.display()))?;
    std::fs::rename(&temporary, path)
        .with_context(|| format!("saving HAP device map {}", path.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn button_accessory_has_single_stateless_switch_with_null_event_value() {
        let mut accessory = ButtonAccessory::new(
            8,
            info("Пульт 1", "HOMEd", "zigbee/remote/1", "zigbee/remote/1"),
            1,
        )
        .await
        .expect("accessory");
        let json = serde_json::to_value(&accessory).expect("serialize accessory");
        let services = json["services"].as_array().expect("services");
        let types: Vec<&str> = services
            .iter()
            .filter_map(|service| service["type"].as_str())
            .collect();
        assert_eq!(types, vec!["3E", "89"]);
        let characteristics = services[1]["characteristics"]
            .as_array()
            .expect("characteristics");
        assert_eq!(characteristics.len(), 2);
        let name = characteristics
            .iter()
            .find(|characteristic| characteristic["type"] == "23")
            .expect("name");
        assert_eq!(name["value"], Value::from("Пульт 1"));
        let event = characteristics
            .iter()
            .find(|characteristic| characteristic["type"] == "73")
            .expect("event");
        assert_eq!(event["value"], Value::Null);
        let perms: Vec<&str> = event["perms"]
            .as_array()
            .expect("perms")
            .iter()
            .filter_map(Value::as_str)
            .collect();
        assert!(perms.contains(&"ev"));
        assert!(perms.contains(&"pr"));
        assert!(!perms.contains(&"pw"));

        let event_characteristic = &mut accessory.buttons[0].programmable_switch_event;
        event_characteristic
            .set_value(Value::from(0u8))
            .await
            .expect("button event");
        assert_eq!(
            event_characteristic.get_value().await.expect("read"),
            Value::Null
        );
    }

    #[tokio::test]
    async fn multi_button_accessory_has_service_label_linked_to_four_buttons() {
        let accessory = ButtonAccessory::new(
            7,
            info(
                "Пульт",
                "HOMEd",
                "zigbee/remote/buttons",
                "zigbee/remote/buttons",
            ),
            4,
        )
        .await
        .expect("accessory");
        let json = serde_json::to_value(&accessory).expect("serialize accessory");
        let services = json["services"].as_array().expect("services");
        let types: Vec<&str> = services
            .iter()
            .filter_map(|service| service["type"].as_str())
            .collect();
        assert_eq!(types, vec!["3E", "CC", "89", "89", "89", "89"]);
        let label = &services[1];
        assert_eq!(label["primary"], true);
        let label_iid = label["iid"].as_u64().expect("label iid");
        let switch_iids: Vec<u64> = services[2..]
            .iter()
            .filter_map(|service| service["iid"].as_u64())
            .collect();
        let linked: Vec<u64> = label["linked"]
            .as_array()
            .expect("linked")
            .iter()
            .filter_map(Value::as_u64)
            .collect();
        assert_eq!(linked, switch_iids);
        assert!(!linked.contains(&label_iid));
        let namespace = &label["characteristics"][0];
        assert_eq!(namespace["type"], "CD");
        assert_eq!(namespace["value"], Value::from(1u8));

        let mut all_iids = Vec::new();
        for service in services {
            all_iids.push(service["iid"].as_u64().expect("service iid"));
            for characteristic in service["characteristics"]
                .as_array()
                .expect("characteristics")
            {
                all_iids.push(characteristic["iid"].as_u64().expect("characteristic iid"));
            }
        }
        let unique: std::collections::HashSet<u64> = all_iids.iter().copied().collect();
        assert_eq!(
            unique.len(),
            all_iids.len(),
            "iids must be unique: {all_iids:?}"
        );

        for (offset, service) in services[2..].iter().enumerate() {
            let characteristics = service["characteristics"]
                .as_array()
                .expect("characteristics");
            let label_index = characteristics
                .iter()
                .find(|characteristic| characteristic["type"] == "CB")
                .expect("label index");
            assert_eq!(label_index["value"], Value::from((offset + 1) as u8));
            let event = characteristics
                .iter()
                .find(|characteristic| characteristic["type"] == "73")
                .expect("event");
            assert_eq!(event["value"], Value::Null);
            let name = characteristics
                .iter()
                .find(|characteristic| characteristic["type"] == "23")
                .expect("name");
            assert_eq!(name["value"], Value::from(format!("Кнопка {}", offset + 1)));
        }
    }

    #[test]
    fn cover_hap_values_map_to_characteristics() {
        assert_eq!(
            cover_hap_value(CoverSetting::CurrentPosition(40)),
            Some((HapType::CurrentPosition, Value::from(40u8)))
        );
        assert_eq!(
            cover_hap_value(CoverSetting::TargetPosition(70)),
            Some((HapType::TargetPosition, Value::from(70u8)))
        );
        assert_eq!(
            cover_hap_value(CoverSetting::PositionState(1)),
            Some((HapType::PositionState, Value::from(1u8)))
        );
        assert_eq!(
            cover_hap_value(CoverSetting::CurrentDoorState(2)),
            Some((HapType::CurrentDoorState, Value::from(2u8)))
        );
        assert_eq!(
            cover_hap_value(CoverSetting::TargetDoorState(0)),
            Some((HapType::TargetDoorState, Value::from(0u8)))
        );
        assert_eq!(cover_hap_value(CoverSetting::HoldPosition), None);
    }

    #[test]
    fn thermostat_hap_values_map_to_characteristics() {
        assert_eq!(
            thermostat_hap_value(ThermostatSetting::CurrentTemperature(23.8)).0,
            HapType::CurrentTemperature
        );
        assert_eq!(
            thermostat_hap_value(ThermostatSetting::TargetTemperature(24.5)).0,
            HapType::TargetTemperature
        );
        assert_eq!(
            thermostat_hap_value(ThermostatSetting::CurrentHeatingCoolingState(1)),
            (HapType::CurrentHeatingCoolingState, Value::from(1u8))
        );
        assert_eq!(
            thermostat_hap_value(ThermostatSetting::TargetHeatingCoolingState(
                ThermostatMode::Auto
            )),
            (HapType::TargetHeatingCoolingState, Value::from(3u8))
        );
    }

    #[test]
    fn setup_hash_matches_reference() {
        let mut config = HapConfig {
            device_id: hap::MacAddress::from([0x02, 0x48, 0x4d, 0x45, 0x44, 0x01]),
            ..Default::default()
        };
        config.set_setup_id("KCJO");
        assert_eq!(config.setup_hash.as_deref(), Some("aVdwMA=="));
    }

    #[test]
    fn sensor_hap_values_map_to_read_only_characteristics() {
        assert_eq!(
            sensor_hap_value(SensorSetting::Contact(true)),
            (HapType::ContactSensorState, Value::from(1u8))
        );
        assert_eq!(
            sensor_hap_value(SensorSetting::Contact(false)),
            (HapType::ContactSensorState, Value::from(0u8))
        );
        // MotionDetected is the only sensor flag whose HAP format is `bool`.
        assert_eq!(
            sensor_hap_value(SensorSetting::Motion(true)),
            (HapType::MotionDetected, Value::from(true))
        );
        assert_eq!(
            sensor_hap_value(SensorSetting::Motion(false)),
            (HapType::MotionDetected, Value::from(false))
        );
        assert_eq!(
            sensor_hap_value(SensorSetting::Battery(15)),
            (HapType::BatteryLevel, Value::from(15u8))
        );
        assert_eq!(
            sensor_hap_value(SensorSetting::BatteryLow(true)).0,
            HapType::StatusLowBattery
        );
        assert_eq!(
            sensor_hap_value(SensorSetting::Tamper(true)),
            (HapType::StatusTampered, Value::from(1u8))
        );
        assert_eq!(
            sensor_hap_value(SensorSetting::Fault(true)),
            (HapType::StatusFault, Value::from(1u8))
        );
        let (hap_type, value) = sensor_hap_value(SensorSetting::Temperature(24.5));
        assert_eq!(hap_type, HapType::CurrentTemperature);
        assert_eq!(value, serde_json::to_value(24.5f32).expect("f32 value"));
        assert_eq!(
            sensor_hap_value(SensorSetting::CarbonDioxideDetected(true)),
            (HapType::CarbonDioxideDetected, Value::from(1u8))
        );
        assert_eq!(
            sensor_hap_value(SensorSetting::AirQuality(2)),
            (HapType::CurrentAirQuality, Value::from(2u8))
        );
        assert_eq!(
            sensor_hap_value(SensorSetting::Pm2_5(12.5)).0,
            HapType::Pm2_5Density
        );
        assert_eq!(
            sensor_hap_value(SensorSetting::Pm10(35.0)).0,
            HapType::Pm10Density
        );
        assert_eq!(
            sensor_hap_value(SensorSetting::Voc(180.0)).0,
            HapType::VolatileOrganicCompoundDensity
        );
    }

    #[test]
    fn lightbulb_colour_metadata_is_sane() {
        let mut accessory =
            LightbulbAccessory::new(2, info("test", "HOMEd", "custom/test", "custom/test"))
                .expect("accessory");
        accessory
            .lightbulb
            .color_temperature
            .as_mut()
            .expect("colour temperature")
            .set_min_value(Some(Value::from(i32::from(MIN_MIRED))))
            .expect("set min");
        accessory
            .lightbulb
            .color_temperature
            .as_mut()
            .expect("colour temperature")
            .set_max_value(Some(Value::from(i32::from(MAX_MIRED))))
            .expect("set max");
        let json = serde_json::to_value(&accessory).expect("serialize accessory");
        let services = json["services"].as_array().expect("services");
        let lightbulb = services
            .iter()
            .find(|service| service["type"] == "43")
            .expect("lightbulb service");
        let characteristics = lightbulb["characteristics"]
            .as_array()
            .expect("characteristics");
        let characteristic = |hap_type: &str| {
            characteristics
                .iter()
                .find(|characteristic| characteristic["type"] == hap_type)
                .unwrap_or_else(|| panic!("missing characteristic {hap_type}"))
        };
        let hue = characteristic("13");
        assert_eq!(hue["minValue"], 0.0);
        assert_eq!(hue["maxValue"], 360.0);
        assert_eq!(hue["minStep"], 1.0);
        let saturation = characteristic("2F");
        assert_eq!(saturation["minValue"], 0.0);
        assert_eq!(saturation["maxValue"], 100.0);
        let color_temperature = characteristic("CE");
        assert_eq!(color_temperature["minValue"], 153);
        assert_eq!(color_temperature["maxValue"], 370);
        assert_eq!(color_temperature["minStep"], 1);
    }

    #[tokio::test]
    async fn color_temperature_initial_value_is_clamped_to_configured_range() {
        let mut accessory =
            LightbulbAccessory::new(2, info("test", "HOMEd", "custom/test", "custom/test"))
                .expect("accessory");
        let characteristic = accessory
            .lightbulb
            .color_temperature
            .as_mut()
            .expect("colour temperature");
        configure_color_temperature(characteristic)
            .await
            .expect("configure color temperature");
        let json = serde_json::to_value(&accessory).expect("serialize accessory");
        let lightbulb = json["services"]
            .as_array()
            .expect("services")
            .iter()
            .find(|service| service["type"] == "43")
            .expect("lightbulb service");
        let color_temperature = lightbulb["characteristics"]
            .as_array()
            .expect("characteristics")
            .iter()
            .find(|characteristic| characteristic["type"] == "CE")
            .expect("color temperature");
        assert_eq!(color_temperature["minValue"], 153);
        assert_eq!(color_temperature["maxValue"], 370);
        assert_eq!(color_temperature["value"], 153);
    }

    #[test]
    fn reset_pairings_removes_only_pairing_files() {
        let dir =
            std::env::temp_dir().join(format!("homed-homekit-reset-test-{}", std::process::id()));
        let pairings = dir.join("pairings");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&pairings).expect("create pairings dir");
        std::fs::write(pairings.join("a.json"), "{}").expect("write pairing a");
        std::fs::write(pairings.join("b.json"), "{}").expect("write pairing b");
        std::fs::write(dir.join("aid_map.json"), "{}").expect("write aid map");

        assert!(is_paired_in(&dir));
        assert_eq!(reset_pairings_in(&dir).expect("reset pairings"), 2);
        assert!(!is_paired_in(&dir));
        assert!(std::fs::read_dir(&pairings)
            .expect("read pairings")
            .next()
            .is_none());
        assert!(dir.join("aid_map.json").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
