use serde::{Deserialize, Deserializer};
use std::fmt;
use std::str::FromStr;

/// A HOMEd device address: `service/device_id[/endpoint_id]`.
///
/// Examples: `custom/yeelight-device-1`, `zigbee/54:ef:44:10:01:6e:d5:d6`,
/// `zigbee/54:ef:44:10:01:6e:d5:d6/2`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Endpoint {
    service: String,
    device: String,
    sub: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EndpointError {
    Empty,
    WrongSegmentCount { got: usize },
    EmptySegment,
    InvalidCharacter { segment: String },
}

impl fmt::Display for EndpointError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EndpointError::Empty => write!(f, "endpoint is empty"),
            EndpointError::WrongSegmentCount { got } => write!(
                f,
                "endpoint must be service/device[/sub], got {got} segment(s)"
            ),
            EndpointError::EmptySegment => write!(f, "endpoint has an empty segment"),
            EndpointError::InvalidCharacter { segment } => {
                write!(
                    f,
                    "endpoint segment '{segment}' contains a forbidden character"
                )
            }
        }
    }
}

impl std::error::Error for EndpointError {}

fn has_forbidden_character(segment: &str) -> bool {
    segment
        .chars()
        .any(|c| c.is_whitespace() || c.is_control() || c == '+' || c == '#')
}

impl Endpoint {
    pub fn parse(raw: &str) -> Result<Self, EndpointError> {
        if raw.is_empty() {
            return Err(EndpointError::Empty);
        }
        let parts: Vec<&str> = raw.split('/').collect();
        if parts.len() < 2 || parts.len() > 3 {
            return Err(EndpointError::WrongSegmentCount { got: parts.len() });
        }
        for part in &parts {
            if part.is_empty() {
                return Err(EndpointError::EmptySegment);
            }
            if has_forbidden_character(part) {
                return Err(EndpointError::InvalidCharacter {
                    segment: (*part).to_string(),
                });
            }
        }
        Ok(Self {
            service: parts[0].to_string(),
            device: parts[1].to_string(),
            sub: parts.get(2).map(|part| (*part).to_string()),
        })
    }

    pub fn service(&self) -> &str {
        &self.service
    }

    pub fn device(&self) -> &str {
        &self.device
    }

    pub fn sub(&self) -> Option<&str> {
        self.sub.as_deref()
    }

    /// The device endpoint without the optional sub-endpoint segment.
    pub fn base(&self) -> Self {
        Self {
            service: self.service.clone(),
            device: self.device.clone(),
            sub: None,
        }
    }

    pub fn fd_topic(&self, prefix: &str) -> String {
        format!("{prefix}/fd/{self}")
    }

    pub fn td_topic(&self, prefix: &str) -> String {
        format!("{prefix}/td/{self}")
    }

    pub fn command_topic(prefix: &str, service: &str) -> String {
        format!("{prefix}/command/{service}")
    }

    /// Parses a `{prefix}/fd/{service}/{device}[/{sub}]` topic back into an endpoint.
    pub fn parse_fd_topic(prefix: &str, topic: &str) -> Option<Self> {
        let rest = topic.strip_prefix(prefix)?.strip_prefix("/fd/")?;
        Self::parse(rest).ok()
    }
}

impl fmt::Display for Endpoint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.service)?;
        f.write_str("/")?;
        f.write_str(&self.device)?;
        if let Some(sub) = &self.sub {
            f.write_str("/")?;
            f.write_str(sub)?;
        }
        Ok(())
    }
}

impl FromStr for Endpoint {
    type Err = EndpointError;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        Self::parse(raw)
    }
}

impl<'de> Deserialize<'de> for Endpoint {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        Endpoint::parse(&raw).map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_service_and_device() {
        let endpoint = Endpoint::parse("custom/yeelight-device-1").expect("valid endpoint");
        assert_eq!(endpoint.service(), "custom");
        assert_eq!(endpoint.device(), "yeelight-device-1");
        assert_eq!(endpoint.sub(), None);
        assert_eq!(endpoint.to_string(), "custom/yeelight-device-1");
    }

    #[test]
    fn parses_colon_device_and_optional_sub_endpoint() {
        let endpoint = Endpoint::parse("zigbee/54:ef:44:10:01:6e:d5:d6/2").expect("valid endpoint");
        assert_eq!(endpoint.service(), "zigbee");
        assert_eq!(endpoint.device(), "54:ef:44:10:01:6e:d5:d6");
        assert_eq!(endpoint.sub(), Some("2"));
        assert_eq!(endpoint.to_string(), "zigbee/54:ef:44:10:01:6e:d5:d6/2");
        assert_eq!(
            endpoint.base().to_string(),
            "zigbee/54:ef:44:10:01:6e:d5:d6"
        );
    }

    #[test]
    fn rejects_malformed_endpoints() {
        assert_eq!(Endpoint::parse(""), Err(EndpointError::Empty));
        assert_eq!(
            Endpoint::parse("zigbee"),
            Err(EndpointError::WrongSegmentCount { got: 1 })
        );
        assert_eq!(
            Endpoint::parse("a/b/c/d"),
            Err(EndpointError::WrongSegmentCount { got: 4 })
        );
        assert_eq!(Endpoint::parse("zigbee/"), Err(EndpointError::EmptySegment));
        assert_eq!(Endpoint::parse("/dev"), Err(EndpointError::EmptySegment));
        assert!(matches!(
            Endpoint::parse("zigbee/#"),
            Err(EndpointError::InvalidCharacter { .. })
        ));
        assert!(matches!(
            Endpoint::parse("zig bee/dev"),
            Err(EndpointError::InvalidCharacter { .. })
        ));
    }

    #[test]
    fn builds_homed_topics() {
        let endpoint = Endpoint::parse("custom/yeelight-device-1").expect("valid endpoint");
        assert_eq!(
            endpoint.fd_topic("homed"),
            "homed/fd/custom/yeelight-device-1"
        );
        assert_eq!(
            endpoint.td_topic("homed"),
            "homed/td/custom/yeelight-device-1"
        );
        assert_eq!(
            Endpoint::parse("zigbee/aa/2")
                .expect("valid endpoint")
                .fd_topic("homed"),
            "homed/fd/zigbee/aa/2"
        );
        assert_eq!(
            Endpoint::command_topic("homed", "zigbee"),
            "homed/command/zigbee"
        );
    }

    #[test]
    fn parses_fd_topic_back_to_endpoint() {
        let endpoint = Endpoint::parse("custom/yeelight-device-1").expect("valid endpoint");
        assert_eq!(
            Endpoint::parse_fd_topic("homed", "homed/fd/custom/yeelight-device-1"),
            Some(endpoint.clone())
        );
        assert_eq!(
            Endpoint::parse_fd_topic("homed", &endpoint.fd_topic("homed")),
            Some(endpoint)
        );
        assert_eq!(
            Endpoint::parse_fd_topic("homed", "homed/fd/zigbee/54:ef:44:10:01:6e:d5:d6/2"),
            Some(Endpoint::parse("zigbee/54:ef:44:10:01:6e:d5:d6/2").expect("valid endpoint"))
        );
        assert_eq!(
            Endpoint::parse_fd_topic("homed", "homed/td/custom/yeelight-device-1"),
            None
        );
        assert_eq!(
            Endpoint::parse_fd_topic("other", "homed/fd/custom/yeelight-device-1"),
            None
        );
        assert_eq!(
            Endpoint::parse_fd_topic("homed", "homede/fd/custom/yeelight-device-1"),
            None
        );
        assert_eq!(Endpoint::parse_fd_topic("homed", "homed/fd/custom"), None);
    }

    #[test]
    fn deserializes_from_string_and_rejects_garbage() {
        let endpoint: Endpoint =
            serde_json::from_str("\"zigbee/54:ef:44:10:01:6e:d5:d6\"").expect("deserialized");
        assert_eq!(endpoint.service(), "zigbee");
        assert!(serde_json::from_str::<Endpoint>("\"zigbee\"").is_err());
        assert!(serde_json::from_str::<Endpoint>("42").is_err());
    }
}
