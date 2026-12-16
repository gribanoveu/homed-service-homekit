//! MQTT transport: subscribes to HOMEd `fd` topics, requests properties on
//! every connect, publishes `td` commands, and hands `fd` messages to the
//! service loop.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use rumqttc::{AsyncClient, Event as MqttEvent, LastWill, MqttOptions, Packet, QoS};
use serde_json::{json, Value};
use tokio::sync::{mpsc, watch};

use crate::domain::command::Command;
use crate::domain::config::{Config, DeviceConfig, MqttConfig};
use crate::domain::discovery::Discovery;
use crate::domain::endpoint::Endpoint;
use crate::domain::name::normalize_homekit_name;
use crate::domain::status::{MQTT_SERVICE_NAME, SERVICE_OFFLINE_PAYLOAD, SERVICE_ONLINE_PAYLOAD};
use crate::domain::zigbee;

/// Events the service loop consumes from the MQTT side.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// A message on a subscribed `fd/...` topic.
    Message { topic: String, payload: Vec<u8> },
    /// A `resetPairing` command on `{prefix}/command/homekit`.
    ResetPairing,
    /// A `restart` command on `{prefix}/command/homekit`: exit with the
    /// restart status without touching pairings so the init script starts
    /// the service again (re-reads Discovery, reconnects MQTT/HAP).
    Restart,
    /// A `renameDevice` command on `{prefix}/command/homekit`: persist a new
    /// HomeKit display name for one endpoint and restart so HAP advertises it.
    RenameDevice { endpoint: Endpoint, name: String },
    /// A `setLogging` command on `{prefix}/command/homekit`: persist the
    /// logging switch and restart so the init script redirects output.
    SetLogging(bool),
    /// A `clearLogs` command on `{prefix}/command/homekit`: truncate the active
    /// log file and delete rotated ones.
    ClearLogs,
}

/// Handle to the MQTT tasks: commands go in through [`MqttHandle::sender`],
/// `fd` messages come out through [`MqttHandle::next_event`].
pub struct MqttHandle {
    commands: mpsc::UnboundedSender<Command>,
    events: mpsc::UnboundedReceiver<Event>,
    status: StatusUpdater,
}

/// Cloneable publisher for retained `status/homekit` updates (pairing state
/// changes without restarting the service).
#[derive(Clone)]
pub struct StatusUpdater {
    status_tx: Arc<watch::Sender<Value>>,
    client: AsyncClient,
    prefix: String,
}

impl StatusUpdater {
    /// Stores the new status for future MQTT reconnects and publishes it now.
    pub async fn publish(&self, status: Value) {
        if self.status_tx.send(status.clone()).is_err() {
            log::warn!("status watcher is gone; publishing a one-off status anyway");
        }
        publish_status(&self.client, &self.prefix, &status).await;
    }
}

impl MqttHandle {
    /// Connects to the broker, subscribes to the configured services and
    /// requests the properties of every configured device. A failed connection
    /// is retried by the event loop; every reconnect repeats the subscriptions
    /// and the `getProperties` requests.
    ///
    /// Also publishes retained `service/homekit` (online, with an offline
    /// last-will) and `status/homekit` (the `status` payload shown by the
    /// homed-web plugin).
    pub fn start(config: &Config, device_list: &[DeviceConfig], status: Value) -> Self {
        let (commands_tx, mut commands_rx) = mpsc::unbounded_channel::<Command>();
        let (events_tx, events_rx) = mpsc::unbounded_channel::<Event>();
        let (status_tx, status_rx) = watch::channel(status);
        let status_tx = Arc::new(status_tx);

        let mqtt = &config.mqtt;
        let prefix = mqtt.prefix.clone();
        let mut options = base_options(mqtt, mqtt.client_id.clone());
        options.set_last_will(LastWill::new(
            format!("{prefix}/service/{MQTT_SERVICE_NAME}"),
            SERVICE_OFFLINE_PAYLOAD.as_bytes().to_vec(),
            QoS::AtLeastOnce,
            true,
        ));
        let (client, mut eventloop) = AsyncClient::new(options, 64);

        let broker = format!("{}:{}", mqtt.host, mqtt.port);
        let permit_join = device_list
            .iter()
            .any(|device| zigbee::is_permit_join_endpoint(&device.endpoint));
        let endpoints: Vec<Endpoint> = device_list
            .iter()
            .filter(|device| !zigbee::is_permit_join_endpoint(&device.endpoint))
            .map(|device| device.endpoint.clone())
            .collect();
        let services: Vec<String> = endpoints
            .iter()
            .map(|endpoint| endpoint.service().to_string())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();

        // Publisher task: drains HAP-originated commands onto `td` topics.
        let publish_client = client.clone();
        let publish_prefix = prefix.clone();
        tokio::spawn(async move {
            while let Some(command) = commands_rx.recv().await {
                let payload = match serde_json::to_vec(&command.payload) {
                    Ok(payload) => payload,
                    Err(error) => {
                        log::error!("serializing MQTT command for {}: {error}", command.endpoint);
                        continue;
                    }
                };
                let topic = if zigbee::is_permit_join_endpoint(&command.endpoint) {
                    zigbee::command_topic(&publish_prefix)
                } else {
                    command.endpoint.td_topic(&publish_prefix)
                };
                if let Err(error) = publish_client
                    .publish(topic.clone(), QoS::AtLeastOnce, false, payload)
                    .await
                {
                    log::warn!("queueing MQTT command on {topic}: {error}");
                }
            }
        });

        // Event loop task: owns the connection. `poll` reconnects after a
        // disconnection; a `ConnAck` marks every (re)connect.
        let loop_client = client.clone();
        let status_prefix = prefix.clone();
        tokio::spawn(async move {
            loop {
                match eventloop.poll().await {
                    Ok(MqttEvent::Incoming(Packet::ConnAck(_))) => {
                        log::info!("MQTT connected to {broker}");
                        subscribe_all(&loop_client, &prefix, &services, permit_join).await;
                        let status = status_rx.borrow().clone();
                        publish_service_status(&loop_client, &prefix, &status).await;
                        for endpoint in &endpoints {
                            request_properties(&loop_client, &prefix, endpoint).await;
                        }
                    }
                    Ok(MqttEvent::Incoming(Packet::Publish(publish))) => {
                        handle_publish(
                            &loop_client,
                            &prefix,
                            &endpoints,
                            &events_tx,
                            &publish.topic,
                            &publish.payload,
                            permit_join,
                        )
                        .await;
                    }
                    Ok(_) => {}
                    Err(error) => {
                        log::warn!("MQTT connection error: {error}");
                        // `poll` reconnects on the next call; the pause keeps a
                        // dead broker from spinning this task.
                        tokio::time::sleep(Duration::from_secs(1)).await;
                    }
                }
            }
        });

        Self {
            commands: commands_tx,
            events: events_rx,
            status: StatusUpdater {
                status_tx,
                client,
                prefix: status_prefix,
            },
        }
    }

    /// A cloneable publisher for retained `status/homekit` updates.
    pub fn status_updater(&self) -> StatusUpdater {
        self.status.clone()
    }

    /// A sender for HAP-originated commands (one channel, one publisher task).
    pub fn sender(&self) -> mpsc::UnboundedSender<Command> {
        self.commands.clone()
    }

    pub async fn next_event(&mut self) -> Option<Event> {
        self.events.recv().await
    }
}

/// MQTT connection options shared by the runtime client and the discovery
/// client (keep-alive, clean session, optional credentials).
fn base_options(mqtt: &MqttConfig, client_id: String) -> MqttOptions {
    let mut options = MqttOptions::new(client_id, mqtt.host.clone(), mqtt.port);
    options.set_keep_alive(Duration::from_secs(30));
    options.set_clean_session(true);
    if let Some(username) = &mqtt.username {
        options.set_credentials(username.clone(), mqtt.password.clone().unwrap_or_default());
    }
    options
}

/// Connects with a temporary client id, reads the retained `status/+` and
/// `expose/#` messages and returns them as a [`Discovery`] snapshot.
///
/// HOMEd services publish those topics with `retain = true`; the function
/// returns after a short quiet period once retained messages stop arriving.
/// In discovery mode this runs before the HAP bridge is built.
pub async fn discover(config: &Config, expected_services: &[String]) -> Result<Discovery> {
    let mqtt = &config.mqtt;
    let prefix = mqtt.prefix.clone();
    let status_prefix = format!("{prefix}/status/");
    let broker = format!("{}:{}", mqtt.host, mqtt.port);
    let options = base_options(mqtt, format!("{}-discovery", mqtt.client_id));
    let (client, mut eventloop) = AsyncClient::new(options, 64);
    let mut discovery = Discovery::default();
    let mut connected = false;
    let mut subscribed = false;
    let mut seen_services = BTreeSet::new();
    let expected: BTreeSet<&str> = expected_services.iter().map(String::as_str).collect();
    if !expected.is_empty() {
        log::info!(
            "MQTT discovery waiting for HOMEd service status: {}",
            expected_services.join(", ")
        );
    }
    let quiet_duration = Duration::from_millis(300);
    // HOMEd services may start after this daemon at router boot and publish
    // retained status late; wait for the services known from aid_map.json /
    // config / device_names.json before finishing so a paired bridge never
    // starts with a partial accessory list.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let quiet = tokio::time::sleep(Duration::from_secs(3600));
    tokio::pin!(quiet);

    loop {
        let expected_met = expected
            .iter()
            .all(|service| seen_services.contains(*service));
        tokio::select! {
            _ = tokio::time::sleep_until(deadline) => {
                if !connected {
                    anyhow::bail!("MQTT discovery: cannot connect to {broker}");
                }
                if !expected_met {
                    let missing: Vec<&str> = expected
                        .iter()
                        .copied()
                        .filter(|service| !seen_services.contains(*service))
                        .collect();
                    log::warn!(
                        "MQTT discovery deadline reached; no status from HOMEd service(s): {}",
                        missing.join(", ")
                    );
                }
                break;
            }
            _ = &mut quiet, if subscribed && expected_met => break,
            event = eventloop.poll() => match event {
                Ok(MqttEvent::Incoming(Packet::ConnAck(_))) => {
                    log::info!("MQTT discovery connected to {broker}");
                    connected = true;
                    for topic in [format!("{prefix}/status/+"), format!("{prefix}/expose/#")] {
                        client
                            .subscribe(topic.clone(), QoS::AtLeastOnce)
                            .await
                            .map_err(|error| {
                                anyhow::anyhow!("MQTT discovery subscribing to {topic}: {error}")
                            })?;
                    }
                    subscribed = true;
                    quiet.as_mut().reset(tokio::time::Instant::now() + quiet_duration);
                }
                Ok(MqttEvent::Incoming(Packet::Publish(publish))) => {
                    let relevant = discovery.apply(&prefix, &publish.topic, &publish.payload);
                    if relevant {
                        if let Some(service) = publish.topic.strip_prefix(&status_prefix) {
                            if !service.is_empty() && !service.contains('/') {
                                seen_services.insert(service.to_string());
                            }
                        }
                        quiet.as_mut().reset(tokio::time::Instant::now() + quiet_duration);
                    }
                }
                Ok(_) => {}
                Err(error) => {
                    log::warn!("MQTT discovery connection error: {error}");
                    tokio::time::sleep(Duration::from_millis(500)).await;
                }
            }
        }
    }
    drop(client);
    Ok(discovery)
}

async fn publish_status(client: &AsyncClient, prefix: &str, status: &Value) {
    let status_topic = format!("{prefix}/status/{MQTT_SERVICE_NAME}");
    let payload = match serde_json::to_vec(status) {
        Ok(payload) => payload,
        Err(error) => {
            log::error!("serializing service status: {error}");
            return;
        }
    };
    if let Err(error) = client
        .publish(status_topic.clone(), QoS::AtLeastOnce, true, payload)
        .await
    {
        log::warn!("publishing status on {status_topic}: {error}");
    }
}

async fn publish_service_status(client: &AsyncClient, prefix: &str, status: &Value) {
    publish_status(client, prefix, status).await;
    let service_topic = format!("{prefix}/service/{MQTT_SERVICE_NAME}");
    if let Err(error) = client
        .publish(
            service_topic.clone(),
            QoS::AtLeastOnce,
            true,
            SERVICE_ONLINE_PAYLOAD.as_bytes().to_vec(),
        )
        .await
    {
        log::warn!("publishing online on {service_topic}: {error}");
    }
}

async fn subscribe_all(client: &AsyncClient, prefix: &str, services: &[String], permit_join: bool) {
    for service in services {
        let topic = format!("{prefix}/fd/{service}/#");
        if let Err(error) = client.subscribe(topic.clone(), QoS::AtLeastOnce).await {
            log::warn!("subscribing to {topic}: {error}");
        }
    }
    if permit_join {
        let topic = zigbee::status_topic(prefix);
        if let Err(error) = client.subscribe(topic.clone(), QoS::AtLeastOnce).await {
            log::warn!("subscribing to {topic}: {error}");
        }
    }
    for topic in [
        format!("{prefix}/service/+"),
        Endpoint::command_topic(prefix, MQTT_SERVICE_NAME),
    ] {
        if let Err(error) = client.subscribe(topic.clone(), QoS::AtLeastOnce).await {
            log::warn!("subscribing to {topic}: {error}");
        }
    }
}

async fn request_properties(client: &AsyncClient, prefix: &str, endpoint: &Endpoint) {
    let topic = Endpoint::command_topic(prefix, endpoint.service());
    let payload = match serde_json::to_vec(&properties_request(endpoint)) {
        Ok(payload) => payload,
        Err(error) => {
            log::error!("serializing getProperties for {}: {error}", endpoint);
            return;
        }
    };
    if let Err(error) = client
        .publish(topic.clone(), QoS::AtLeastOnce, false, payload)
        .await
    {
        log::warn!("publishing getProperties on {topic}: {error}");
    }
}

async fn handle_publish(
    client: &AsyncClient,
    prefix: &str,
    endpoints: &[Endpoint],
    events: &mpsc::UnboundedSender<Event>,
    topic: &str,
    payload: &[u8],
    permit_join: bool,
) {
    if permit_join && zigbee::is_status_topic(prefix, topic) {
        let event = Event::Message {
            topic: topic.to_string(),
            payload: payload.to_vec(),
        };
        if events.send(event).is_err() {
            log::debug!("service loop is gone; dropping message on {topic}");
        }
        return;
    }
    if topic == Endpoint::command_topic(prefix, MQTT_SERVICE_NAME) {
        match requested_action(payload).as_deref() {
            Some("resetPairing") => {
                log::info!("pairing reset requested on {topic}");
                if events.send(Event::ResetPairing).is_err() {
                    log::warn!("service loop is gone; dropping pairing reset request");
                }
            }
            Some("restart") => {
                log::info!("restart requested on {topic}");
                if events.send(Event::Restart).is_err() {
                    log::warn!("service loop is gone; dropping restart request");
                }
            }
            Some("renameDevice") => match rename_request(payload) {
                Ok((endpoint, name)) => {
                    log::info!("rename requested on {topic}: {endpoint} -> '{name}'");
                    if events.send(Event::RenameDevice { endpoint, name }).is_err() {
                        log::warn!("service loop is gone; dropping rename request");
                    }
                }
                Err(error) => log::warn!("ignoring renameDevice command on {topic}: {error}"),
            },
            Some("setLogging") => match logging_request(payload) {
                Ok(enabled) => {
                    log::info!(
                        "logging {} requested on {topic}",
                        if enabled { "enable" } else { "disable" }
                    );
                    if events.send(Event::SetLogging(enabled)).is_err() {
                        log::warn!("service loop is gone; dropping logging change request");
                    }
                }
                Err(error) => log::warn!("ignoring setLogging command on {topic}: {error}"),
            },
            Some("clearLogs") => {
                log::info!("clear logs requested on {topic}");
                if events.send(Event::ClearLogs).is_err() {
                    log::warn!("service loop is gone; dropping clear logs request");
                }
            }
            _ => log::warn!("ignoring unknown command on {topic}"),
        }
        return;
    }
    if Endpoint::parse_fd_topic(prefix, topic).is_some() {
        let event = Event::Message {
            topic: topic.to_string(),
            payload: payload.to_vec(),
        };
        if events.send(event).is_err() {
            log::debug!("service loop is gone; dropping message on {topic}");
        }
        return;
    }
    if let Some(service) = service_online(prefix, topic, payload) {
        for endpoint in endpoints
            .iter()
            .filter(|endpoint| endpoint.service() == service)
        {
            request_properties(client, prefix, endpoint).await;
        }
    }
}

/// Action of a `{prefix}/command/homekit` command, e.g. `resetPairing`, `restart` or `renameDevice`.
fn requested_action(payload: &[u8]) -> Option<String> {
    serde_json::from_slice::<Value>(payload)
        .ok()?
        .get("action")?
        .as_str()
        .map(str::to_string)
}

/// Parses `{ "action": "renameDevice", "endpoint": "...", "name": "..." }`.
fn rename_request(payload: &[u8]) -> Result<(Endpoint, String), String> {
    let value: Value = serde_json::from_slice(payload).map_err(|error| error.to_string())?;
    let endpoint = value
        .get("endpoint")
        .and_then(Value::as_str)
        .ok_or_else(|| "missing endpoint".to_string())?;
    let endpoint = Endpoint::parse(endpoint).map_err(|error| error.to_string())?;
    let raw_name = value
        .get("name")
        .and_then(Value::as_str)
        .ok_or_else(|| "missing name".to_string())?;
    let name = normalize_homekit_name(raw_name).map_err(|error| error.to_string())?;
    Ok((endpoint, name))
}

/// Parses `{ "action": "setLogging", "enabled": true|false }`.
fn logging_request(payload: &[u8]) -> Result<bool, String> {
    let value: Value = serde_json::from_slice(payload).map_err(|error| error.to_string())?;
    value
        .get("enabled")
        .and_then(Value::as_bool)
        .ok_or_else(|| "missing enabled boolean".to_string())
}

/// `{prefix}/service/{service}` with `{"status":"online"}`.
fn service_online<'a>(prefix: &str, topic: &'a str, payload: &[u8]) -> Option<&'a str> {
    let service = topic.strip_prefix(prefix)?.strip_prefix("/service/")?;
    if service.is_empty() || service.contains('/') {
        return None;
    }
    let value: Value = serde_json::from_slice(payload).ok()?;
    if value.get("status")?.as_str()? == "online" {
        Some(service)
    } else {
        None
    }
}

/// `getProperties` request payload. Sub-endpoints are requested through their
/// device id; HOMEd answers on `fd/{service}/{device}[/{sub}]`.
fn properties_request(endpoint: &Endpoint) -> Value {
    json!({
        "action": "getProperties",
        "device": endpoint.device(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognises_service_online_messages() {
        assert_eq!(
            service_online("homed", "homed/service/zigbee", br#"{"status":"online"}"#),
            Some("zigbee")
        );
        assert_eq!(
            service_online("homed", "homed/service/custom", br#"{"status":"offline"}"#),
            None
        );
        assert_eq!(
            service_online("homed", "homed/service/custom", b"not json"),
            None
        );
        assert_eq!(
            service_online(
                "homed",
                "homed/service/custom/extra",
                br#"{"status":"online"}"#
            ),
            None
        );
        assert_eq!(
            service_online("other", "homed/service/zigbee", br#"{"status":"online"}"#),
            None
        );
        assert_eq!(
            service_online("homed", "homed/fd/zigbee/aa", br#"{"status":"online"}"#),
            None
        );
    }

    #[test]
    fn recognises_service_commands() {
        assert_eq!(
            requested_action(br#"{"action":"resetPairing"}"#).as_deref(),
            Some("resetPairing")
        );
        assert_eq!(
            requested_action(br#"{"action":"restart"}"#).as_deref(),
            Some("restart")
        );
        assert_eq!(
            requested_action(br#"{"action":"getProperties"}"#).as_deref(),
            Some("getProperties")
        );
        assert_eq!(requested_action(b"not json"), None);
        assert_eq!(requested_action(b"{}"), None);
    }

    #[test]
    fn parses_set_logging_command() {
        assert_eq!(
            logging_request(br#"{"action":"setLogging","enabled":false}"#),
            Ok(false)
        );
        assert_eq!(
            logging_request(br#"{"action":"setLogging","enabled":true}"#),
            Ok(true)
        );
        assert!(logging_request(br#"{"action":"setLogging"}"#).is_err());
        assert!(logging_request(br#"{"action":"setLogging","enabled":"off"}"#).is_err());
    }

    #[test]
    fn parses_rename_device_command() {
        let parsed = rename_request(
            br#"{"action":"renameDevice","endpoint":"zigbee/aa/1","name":"  Kitchens left  "}"#,
        )
        .expect("valid rename");
        assert_eq!(
            parsed.0,
            Endpoint::parse("zigbee/aa/1").expect("valid endpoint")
        );
        assert_eq!(parsed.1, "Kitchens left");
        assert!(
            rename_request(br#"{"action":"renameDevice","endpoint":"bad","name":"A"}"#).is_err()
        );
        assert!(rename_request(
            br#"{"action":"renameDevice","endpoint":"zigbee/aa","name":"A (B)"}"#
        )
        .is_err());
        assert!(rename_request(br#"{"action":"renameDevice","endpoint":"zigbee/aa"}"#).is_err());
    }

    #[test]
    fn builds_get_properties_payload() {
        let endpoint = Endpoint::parse("custom/yeelight-device-1").expect("valid endpoint");
        assert_eq!(
            properties_request(&endpoint),
            json!({ "action": "getProperties", "device": "yeelight-device-1" })
        );
        let endpoint = Endpoint::parse("zigbee/54:ef:44:10:01:6e:d5:d6").expect("valid endpoint");
        assert_eq!(
            properties_request(&endpoint),
            json!({ "action": "getProperties", "device": "54:ef:44:10:01:6e:d5:d6" })
        );
    }
}
