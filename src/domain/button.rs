//! Synthetic endpoints for `action` exposes that share a HOMEd endpoint with
//! another device kind (for example a wall switch with a physical button).
//!
//! A button endpoint created here is not a HOMEd endpoint itself: it reads the
//! `action` field from its source endpoint's `fd` topic. Real HOMEd action
//! sub-endpoints (remote buttons `1`..`4`, wall switch actions `41`/`42`/`51`)
//! are used directly and are their own source.

use crate::domain::endpoint::Endpoint;

/// Endpoint of a grouped multi-button accessory for a HOMEd device:
/// `service/device` -> `service/device/buttons`.
pub fn group_endpoint(endpoint: &Endpoint) -> Endpoint {
    Endpoint::parse(&format!(
        "{}/{}/buttons",
        endpoint.service(),
        endpoint.device()
    ))
    .expect("button group endpoint is valid")
}

/// Extra endpoint for an `action` exposed on an endpoint that already carries
/// another kind: `service/device` -> `service/device/button`,
/// `service/device/41` -> `service/device/41-button`.
pub fn extra_endpoint(endpoint: &Endpoint) -> Endpoint {
    let raw = match endpoint.sub() {
        None => format!("{}/{}/button", endpoint.service(), endpoint.device()),
        Some(sub) => format!(
            "{}/{}/{}-button",
            endpoint.service(),
            endpoint.device(),
            sub
        ),
    };
    Endpoint::parse(&raw).expect("synthetic button endpoint is valid")
}

/// The HOMEd `fd` endpoint whose `action` field feeds a button endpoint.
pub fn source_endpoint(endpoint: &Endpoint) -> Endpoint {
    match endpoint.sub() {
        Some("button") => Endpoint::parse(&format!("{}/{}", endpoint.service(), endpoint.device()))
            .expect("button parent endpoint is valid"),
        Some(sub) => match sub.strip_suffix("-button") {
            Some(base) if !base.is_empty() => Endpoint::parse(&format!(
                "{}/{}/{}",
                endpoint.service(),
                endpoint.device(),
                base
            ))
            .expect("button source endpoint is valid"),
            _ => endpoint.clone(),
        },
        None => endpoint.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_extra_endpoints_back_to_their_source() {
        let common = Endpoint::parse("zigbee/aa").expect("endpoint");
        let extra = extra_endpoint(&common);
        assert_eq!(extra.to_string(), "zigbee/aa/button");
        assert_eq!(source_endpoint(&extra), common);

        let sub = Endpoint::parse("zigbee/aa/41").expect("endpoint");
        let extra = extra_endpoint(&sub);
        assert_eq!(extra.to_string(), "zigbee/aa/41-button");
        assert_eq!(source_endpoint(&extra), sub);

        let remote = Endpoint::parse("zigbee/remote/1").expect("endpoint");
        assert_eq!(source_endpoint(&remote), remote);
        assert_eq!(source_endpoint(&common), common);
        assert_eq!(group_endpoint(&common).to_string(), "zigbee/aa/buttons");
    }
}
