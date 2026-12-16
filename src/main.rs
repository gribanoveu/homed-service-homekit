use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, Result};
use homed_homekit::{
    domain::{
        command::{Change, Setting},
        config::{Config, DeviceConfig, DeviceKind, DeviceSource, MAX_DEVICES},
        status::ServiceStatus,
        zigbee,
    },
    infra,
    infra::hap::HapBridge,
    infra::mqtt::MqttHandle,
    services::sync::SyncState,
};

fn config_path() -> PathBuf {
    if let Some(arg) = std::env::args().nth(1) {
        return PathBuf::from(arg);
    }
    if let Some(env_path) = std::env::var_os("HOMED_HOMEKIT_CONFIG") {
        return PathBuf::from(env_path);
    }
    PathBuf::from("config.toml")
}

#[tokio::main]
async fn main() -> Result<()> {
    let config = infra::config_file::load(&config_path())?;
    if infra::logging::logging_enabled(&config.hap.storage_dir) {
        env_logger::Builder::from_env(
            env_logger::Env::default().default_filter_or("homed_homekit=info,hap=info"),
        )
        .init();
    } else {
        env_logger::Builder::new()
            .filter_level(log::LevelFilter::Off)
            .init();
    }
    run(config).await
}

fn log_file_path() -> PathBuf {
    std::env::var_os("HOMED_HOMEKIT_LOG_FILE")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/opt/var/log/homed-homekit.log"))
}

/// Exit status that tells `/opt/etc/init.d/S99homed-homekit` to start the
/// service again (used after a pairing reset requested from homed-web).
const RESTART_EXIT_CODE: i32 = 75;

async fn run(config: Config) -> Result<()> {
    let (mut devices, original_names) = resolve_devices(&config).await?;
    match infra::device_names::load(&config.hap.storage_dir) {
        Ok(names) => {
            if !names.is_empty() {
                infra::device_names::apply(&mut devices, &names);
                log::info!(
                    "applied {} stored HomeKit device name override(s) from device_names.json",
                    names.len()
                );
            }
        }
        Err(error) => log::warn!("reading stored device names: {error:#}"),
    }
    log::info!(
        "exposing {} device(s): {}",
        devices.len(),
        devices
            .iter()
            .map(|device| device.endpoint.to_string())
            .collect::<Vec<_>>()
            .join(", ")
    );
    let (bridge, mut hap_events) = HapBridge::start(&config, &devices).await?;
    let mut logging_enabled = infra::logging::logging_enabled(&config.hap.storage_dir);
    let status = ServiceStatus::new(
        bridge.pairing_info(),
        &devices,
        &original_names,
        logging_enabled,
    );
    let mut mqtt = MqttHandle::start(&config, &devices, status.payload());
    let mqtt_commands = mqtt.sender();
    let status_updater = mqtt.status_updater();
    let mut sync = SyncState::new(&config.mqtt.prefix, &devices);
    let hap_handle = bridge.run_handle();
    let mut paired = infra::hap::is_paired(&config);
    let mut pairing_check = tokio::time::interval(Duration::from_secs(2));
    pairing_check.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    let service_loop = async {
        loop {
            tokio::select! {
                Some(change) = hap_events.recv() => {
                    let ir_button = devices.iter().any(|device| {
                        device.endpoint == change.endpoint && device.kind == DeviceKind::IrButton
                    });
                    let ir_on = ir_button && matches!(change.setting, Setting::On(true));
                    if let Some(command) = sync.from_hap(&change) {
                        log::debug!("HAP -> HOMEd {}: {}", command.endpoint, command.payload);
                        if mqtt_commands.send(command).is_err() {
                            log::warn!("MQTT publisher is gone; dropping a HAP command");
                        }
                    }
                    if ir_on {
                        let reset = Change {
                            endpoint: change.endpoint.clone(),
                            setting: Setting::On(false),
                        };
                        if let Err(error) = bridge.apply(&reset).await {
                            log::error!(
                                "resetting IR button {} to off: {error:#}",
                                change.endpoint
                            );
                        }
                    }
                }
                Some(event) = mqtt.next_event() => match event {
                    infra::mqtt::Event::Message { topic, payload } => {
                        for change in sync.from_mqtt(&topic, &payload) {
                            log::info!("HOMEd -> HAP {}: {:?}", change.endpoint, change.setting);
                            if let Err(error) = bridge.apply(&change).await {
                                log::error!(
                                    "applying HOMEd update for {}: {error:#}",
                                    change.endpoint
                                );
                            }
                        }
                    }
                    infra::mqtt::Event::ResetPairing => {
                        match infra::hap::reset_pairings(&config) {
                            Ok(removed) => {
                                log::info!(
                                    "pairing reset requested: removed {removed} pairing(s); restarting to become discoverable"
                                );
                                std::process::exit(RESTART_EXIT_CODE);
                            }
                            Err(error) => {
                                log::error!("resetting HomeKit pairings: {error:#}");
                            }
                        }
                    }
                    infra::mqtt::Event::Restart => {
                        log::info!("restart requested; exiting so the init script starts the service again");
                        std::process::exit(RESTART_EXIT_CODE);
                    }
                    infra::mqtt::Event::RenameDevice { endpoint, name } => {
                        if !devices.iter().any(|device| device.endpoint == endpoint) {
                            log::warn!("ignoring rename for unknown endpoint {endpoint}");
                            continue;
                        }
                        if devices
                            .iter()
                            .any(|device| device.endpoint != endpoint && device.name == name)
                        {
                            log::warn!("ignoring rename for {endpoint}: duplicate device name '{name}'");
                            continue;
                        }
                        match infra::device_names::save_name(
                            &config.hap.storage_dir,
                            &endpoint,
                            &name,
                        ) {
                            Ok(name) => {
                                log::info!(
                                    "renaming {endpoint} to '{name}' for HomeKit; restarting to refresh Apple Home"
                                );
                                std::process::exit(RESTART_EXIT_CODE);
                            }
                            Err(error) => {
                                log::error!("saving device name for {endpoint}: {error:#}");
                            }
                        }
                    }
                    infra::mqtt::Event::SetLogging(enabled) => {
                        match infra::logging::set_logging_enabled(
                            &config.hap.storage_dir,
                            enabled,
                        ) {
                            Ok(()) => {
                                log::info!(
                                    "logging {}; restarting to apply the log redirection",
                                    if enabled { "enabled" } else { "disabled" }
                                );
                                std::process::exit(RESTART_EXIT_CODE);
                            }
                            Err(error) => {
                                log::error!("saving logging switch: {error:#}");
                            }
                        }
                    }
                    infra::mqtt::Event::ClearLogs => {
                        match infra::logging::clear_logs(&log_file_path()) {
                            Ok(cleared) => {
                                log::info!("cleared {cleared} log file(s)");
                            }
                            Err(error) => log::error!("clearing logs: {error:#}"),
                        }
                    }
                },
                _ = pairing_check.tick() => {
                    let now_paired = infra::hap::is_paired(&config);
                    if now_paired != paired {
                        paired = now_paired;
                        log::info!(
                            "HomeKit pairing state changed: {}",
                            if paired { "paired" } else { "not paired" }
                        );
                        let mut pairing = bridge.pairing_info().clone();
                        pairing.paired = paired;
                        logging_enabled = infra::logging::logging_enabled(&config.hap.storage_dir);
                        let status = ServiceStatus::new(
                            &pairing,
                            &devices,
                            &original_names,
                            logging_enabled,
                        );
                        status_updater.publish(status.payload()).await;
                    }
                },
                else => break,
            }
        }
    };

    tokio::select! {
        result = hap_handle => { result.context("HAP server stopped")?; }
        _ = service_loop => { log::warn!("service loop stopped"); }
        _ = tokio::signal::ctrl_c() => { log::info!("shutting down"); }
    }
    Ok(())
}

/// HOMEd services we know about from config overrides, web name overrides and
/// the persisted aid map; discovery waits for their status after boot.
fn expected_discovery_services(config: &Config) -> Vec<String> {
    let mut services = BTreeSet::new();
    for device in &config.devices {
        if !zigbee::is_permit_join_endpoint(&device.endpoint) {
            services.insert(device.endpoint.service().to_string());
        }
    }
    if let Ok(names) = infra::device_names::load(&config.hap.storage_dir) {
        for endpoint in names.keys() {
            if !zigbee::is_permit_join_endpoint(endpoint) {
                services.insert(endpoint.service().to_string());
            }
        }
    }
    for service in infra::hap::known_services(&config.hap.storage_dir) {
        services.insert(service);
    }
    services.into_iter().collect()
}

/// Explicit `[[device]]` entries, or HOMEd devices with `discovery = true`.
/// Also returns the original names (HOMEd discovery names before `[[device]]`
/// overrides, or config names) keyed by endpoint string for the web UI.
async fn resolve_devices(config: &Config) -> Result<(Vec<DeviceConfig>, HashMap<String, String>)> {
    match config.device_source.source {
        DeviceSource::Config => {
            let mut devices = config.devices.clone();
            let mut original_names = devices
                .iter()
                .map(|device| (device.endpoint.to_string(), device.name.clone()))
                .collect();
            append_builtin_zigbee(&mut devices, &mut original_names);
            Ok((devices, original_names))
        }
        DeviceSource::Discovery => {
            let expected_services = expected_discovery_services(config);
            let discovery = infra::mqtt::discover(config, &expected_services)
                .await
                .context("reading retained HOMEd device status from MQTT")?;
            for service in discovery.named_services() {
                log::warn!(
                    "HOMEd service '{service}' publishes names = true; its devices are skipped in discovery mode (set names = false for stable device ids)"
                );
            }
            let mut original_names: HashMap<String, String> = discovery
                .devices()
                .into_iter()
                .map(|device| (device.endpoint.to_string(), device.name))
                .collect();
            let overrides: Vec<DeviceConfig> = config
                .devices
                .iter()
                .filter(|device| device.kind != DeviceKind::IrButton)
                .cloned()
                .collect();
            let mut devices = discovery.devices_with_overrides(&overrides);
            if devices.len() > MAX_DEVICES {
                log::warn!(
                    "HOMEd discovery found {} devices; only the first {MAX_DEVICES} are exposed",
                    devices.len()
                );
                devices.truncate(MAX_DEVICES);
            }
            for device in config
                .devices
                .iter()
                .filter(|device| device.kind == DeviceKind::IrButton)
            {
                if devices.len() >= MAX_DEVICES {
                    log::warn!(
                        "device limit {MAX_DEVICES} reached; skipping IR button '{}'",
                        device.name
                    );
                    continue;
                }
                if devices
                    .iter()
                    .any(|existing| existing.endpoint == device.endpoint)
                {
                    log::warn!(
                        "IR button endpoint {} duplicates a discovered device; skipping '{}'",
                        device.endpoint,
                        device.name
                    );
                    continue;
                }
                original_names
                    .entry(device.endpoint.to_string())
                    .or_insert_with(|| device.name.clone());
                devices.push(device.clone());
            }
            if devices.is_empty() {
                log::warn!(
                    "HOMEd discovery found no devices with discovery = true and a supported light/switch expose; enable Discovery on devices in HOMEd Web and restart the service"
                );
            }
            append_builtin_zigbee(&mut devices, &mut original_names);
            Ok((devices, original_names))
        }
    }
}

/// Adds the built-in Zigbee pairing switch to every resolved device list.
fn append_builtin_zigbee(
    devices: &mut Vec<DeviceConfig>,
    original_names: &mut HashMap<String, String>,
) {
    if zigbee::add_permit_join_device(devices) {
        if let Some(device) = devices.last() {
            original_names.insert(device.endpoint.to_string(), device.name.clone());
        }
    } else if devices.len() >= MAX_DEVICES
        && !devices
            .iter()
            .any(|device| zigbee::is_permit_join_endpoint(&device.endpoint))
    {
        log::warn!(
            "device limit {MAX_DEVICES} reached; skipping built-in '{}' switch",
            zigbee::PERMIT_JOIN_NAME
        );
    }
}
