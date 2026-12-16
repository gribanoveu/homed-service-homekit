//! Built-in HomeKit switch for HOMEd's Zigbee permit-join (pairing) mode.
//!
//! It is not a HOMEd device: the synthetic endpoint `zigbee/permit-join` maps
//! to the top-level `permitJoin` flag of retained `{prefix}/status/zigbee` and
//! writes `{"action":"setPermitJoin","enabled":...}` to
//! `{prefix}/command/zigbee`.

use serde_json::{json, Value};

use crate::domain::config::{DeviceConfig, DeviceKind, MAX_DEVICES};
use crate::domain::endpoint::Endpoint;

pub const PERMIT_JOIN_ENDPOINT: &str = "zigbee/permit-join";
pub const PERMIT_JOIN_NAME: &str = "Сопряжение Zigbee";

pub fn is_permit_join_endpoint(endpoint: &Endpoint) -> bool {
    endpoint.service() == "zigbee" && endpoint.device() == "permit-join" && endpoint.sub().is_none()
}

pub fn permit_join_device() -> DeviceConfig {
    DeviceConfig {
        name: PERMIT_JOIN_NAME.to_string(),
        endpoint: Endpoint::parse(PERMIT_JOIN_ENDPOINT).expect("valid permit-join endpoint"),
        kind: DeviceKind::Switch,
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
    }
}

/// Always-available built-in switch: appends it unless the list already carries
/// it or has reached the HAP device limit. Returns whether it was appended.
pub fn add_permit_join_device(devices: &mut Vec<DeviceConfig>) -> bool {
    if devices
        .iter()
        .any(|device| is_permit_join_endpoint(&device.endpoint))
    {
        return false;
    }
    if devices.len() >= MAX_DEVICES {
        return false;
    }
    let mut device = permit_join_device();
    let base = device.name.clone();
    let mut suffix = 2;
    while devices.iter().any(|existing| existing.name == device.name) {
        device.name = format!("{base} {suffix}");
        suffix += 1;
    }
    devices.push(device);
    true
}

pub fn parse_permit_join_status(payload: &[u8]) -> Option<bool> {
    let value: Value = serde_json::from_slice(payload).ok()?;
    value.get("permitJoin")?.as_bool()
}

pub fn permit_join_command(enabled: bool) -> Value {
    json!({ "action": "setPermitJoin", "enabled": enabled })
}

pub fn status_topic(prefix: &str) -> String {
    format!("{prefix}/status/zigbee")
}

pub fn is_status_topic(prefix: &str, topic: &str) -> bool {
    topic
        .strip_prefix(prefix)
        .and_then(|rest| rest.strip_prefix("/status/"))
        == Some("zigbee")
}

pub fn command_topic(prefix: &str) -> String {
    Endpoint::command_topic(prefix, "zigbee")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognises_the_builtin_endpoint() {
        let endpoint = Endpoint::parse(PERMIT_JOIN_ENDPOINT).expect("endpoint");
        assert!(is_permit_join_endpoint(&endpoint));
        assert!(!is_permit_join_endpoint(
            &Endpoint::parse("zigbee/aa").expect("endpoint")
        ));
        assert!(!is_permit_join_endpoint(
            &Endpoint::parse("custom/permit-join").expect("endpoint")
        ));
        assert!(!is_permit_join_endpoint(
            &Endpoint::parse("zigbee/permit-join/1").expect("endpoint")
        ));
    }

    #[test]
    fn maps_permit_join_command_and_status() {
        assert_eq!(
            permit_join_command(true),
            json!({ "action": "setPermitJoin", "enabled": true })
        );
        assert_eq!(
            permit_join_command(false),
            json!({ "action": "setPermitJoin", "enabled": false })
        );
        assert_eq!(
            parse_permit_join_status(br#"{"permitJoin":true,"devices":[]}"#),
            Some(true)
        );
        assert_eq!(
            parse_permit_join_status(br#"{"permitJoin":false,"devices":[]}"#),
            Some(false)
        );
        assert_eq!(parse_permit_join_status(br#"{"devices":[]}"#), None);
        assert_eq!(parse_permit_join_status(b"not json"), None);
        assert!(is_status_topic("homed", "homed/status/zigbee"));
        assert!(!is_status_topic("homed", "homed/status/custom"));
        assert!(!is_status_topic("other", "homed/status/zigbee"));
        assert_eq!(status_topic("homed"), "homed/status/zigbee");
        assert_eq!(command_topic("homed"), "homed/command/zigbee");
    }

    #[test]
    fn adds_the_switch_always_with_a_unique_name() {
        let mut devices = Vec::new();
        assert!(add_permit_join_device(&mut devices));
        assert_eq!(devices.len(), 1);
        assert_eq!(devices[0].name, PERMIT_JOIN_NAME);
        assert!(!add_permit_join_device(&mut devices));
        assert_eq!(devices.len(), 1);

        let mut devices = vec![DeviceConfig {
            name: PERMIT_JOIN_NAME.to_string(),
            ..permit_join_device()
        }];
        devices[0].endpoint = Endpoint::parse("custom/other").expect("endpoint");
        assert!(add_permit_join_device(&mut devices));
        assert_eq!(devices.len(), 2);
        assert_eq!(devices[1].name, format!("{PERMIT_JOIN_NAME} 2"));
        assert!(is_permit_join_endpoint(&devices[1].endpoint));
    }
}
