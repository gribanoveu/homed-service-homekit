//! Persistent map from a HOMEd endpoint to its HAP accessory id (aid).
//!
//! The key is the endpoint string (`service/device_id[/sub]`): for zigbee the
//! device id is the hardware IEEE address (`zigbee/54:ef:44:10:01:6e:d5:d6`),
//! for custom devices it is the HOMEd custom database id
//! (`custom/yeelight-device-1`). Names are never part of the key, so renaming a
//! device in HOMEd or Apple Home keeps its aid. Entries are kept forever so a
//! device that disappears and comes back gets the same aid; new endpoints get
//! monotonically increasing aids and removed aids are never reused.

use std::collections::{BTreeMap, HashSet};
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::domain::config::MAX_DEVICES;
use crate::domain::endpoint::Endpoint;

/// The bridge itself is aid 1; device accessories use 2..=150.
pub const FIRST_DEVICE_AID: u64 = 2;
pub const MAX_DEVICE_AID: u64 = 1 + MAX_DEVICES as u64;

fn default_next_aid() -> u64 {
    FIRST_DEVICE_AID
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AidMapError {
    InvalidAid { endpoint: String, aid: u64 },
}

impl fmt::Display for AidMapError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AidMapError::InvalidAid { endpoint, aid } => write!(
                f,
                "aid {aid} for endpoint '{endpoint}' is outside {FIRST_DEVICE_AID}..={MAX_DEVICE_AID} or used twice"
            ),
        }
    }
}

impl std::error::Error for AidMapError {}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AidMap {
    #[serde(default = "default_next_aid")]
    next_aid: u64,
    #[serde(default)]
    aids: BTreeMap<String, u64>,
}

impl Default for AidMap {
    fn default() -> Self {
        Self {
            next_aid: FIRST_DEVICE_AID,
            aids: BTreeMap::new(),
        }
    }
}

impl AidMap {
    /// Creates a map seeded with the given endpoints in order (the old
    /// `[[device]]` list order): the first endpoint gets aid 2, and so on.
    pub fn seeded(seed: &[Endpoint]) -> Self {
        let mut map = Self::default();
        for endpoint in seed {
            let _ = map.aid(endpoint);
        }
        map
    }

    /// Returns the existing aid for the endpoint or allocates the next free
    /// one; `None` when all 149 device aids are taken by known endpoints.
    pub fn aid(&mut self, endpoint: &Endpoint) -> Option<u64> {
        let key = endpoint.to_string();
        if let Some(aid) = self.aids.get(&key) {
            return Some(*aid);
        }
        if self.next_aid > MAX_DEVICE_AID {
            return None;
        }
        let aid = self.next_aid;
        self.next_aid += 1;
        self.aids.insert(key, aid);
        Some(aid)
    }

    pub fn get(&self, endpoint: &Endpoint) -> Option<u64> {
        self.aids.get(&endpoint.to_string()).copied()
    }

    /// Endpoint keys stored in the map (including removed endpoints kept for aid reuse).
    pub fn endpoint_keys(&self) -> impl Iterator<Item = &str> {
        self.aids.keys().map(String::as_str)
    }

    pub fn next_aid(&self) -> u64 {
        self.next_aid
    }

    /// Validates aids loaded from disk (range, uniqueness) and repairs
    /// `next_aid` so it can never collide with a stored aid.
    pub fn normalize(mut self) -> Result<Self, AidMapError> {
        let mut seen = HashSet::new();
        for (endpoint, aid) in &self.aids {
            if !(FIRST_DEVICE_AID..=MAX_DEVICE_AID).contains(aid) || !seen.insert(*aid) {
                return Err(AidMapError::InvalidAid {
                    endpoint: endpoint.clone(),
                    aid: *aid,
                });
            }
        }
        let next_free = seen
            .iter()
            .copied()
            .max()
            .map_or(FIRST_DEVICE_AID, |highest| highest + 1);
        self.next_aid = self.next_aid.max(next_free).max(FIRST_DEVICE_AID);
        Ok(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn endpoint(raw: &str) -> Endpoint {
        Endpoint::parse(raw).expect("valid endpoint")
    }

    #[test]
    fn seeds_from_existing_order_and_reuses_aids() {
        let lamp = endpoint("custom/yeelight-device-1");
        let relay = endpoint("zigbee/54:ef:44:10:01:6e:d5:d6");
        let mut map = AidMap::seeded(&[lamp.clone(), relay.clone()]);

        assert_eq!(map.get(&lamp), Some(2));
        assert_eq!(map.get(&relay), Some(3));
        assert_eq!(map.next_aid(), 4);

        // Same endpoints keep their aid regardless of call order.
        assert_eq!(map.aid(&relay), Some(3));
        assert_eq!(map.aid(&lamp), Some(2));
        assert_eq!(map.next_aid(), 4);
    }

    #[test]
    fn new_endpoint_gets_next_aid_and_removed_endpoint_keeps_its_aid() {
        let lamp = endpoint("custom/yeelight-device-1");
        let relay = endpoint("zigbee/54:ef:44:10:01:6e:d5:d6");
        let sensor = endpoint("zigbee/40:30:59:ff:fe:76:c6:b3");
        let mut map = AidMap::seeded(&[lamp.clone(), relay.clone()]);

        assert_eq!(map.aid(&sensor), Some(4));
        // The relay is gone for a while; its aid is still reserved and reused.
        assert_eq!(map.aid(&relay), Some(3));
        // A brand new endpoint never reuses the gap 2 or 3.
        let new_light = endpoint("custom/yeelight-device-2");
        assert_eq!(map.aid(&new_light), Some(5));
    }

    #[test]
    fn stops_allocating_after_149_known_endpoints() {
        let mut map = AidMap::default();
        for index in 0..MAX_DEVICES {
            let device = endpoint(&format!("custom/device-{index}"));
            assert_eq!(map.aid(&device), Some(2 + index as u64));
        }
        let extra = endpoint("custom/device-overflow");
        assert_eq!(map.aid(&extra), None);
        // Known endpoints still resolve after the limit.
        let first = endpoint("custom/device-0");
        assert_eq!(map.aid(&first), Some(2));
    }

    #[test]
    fn normalizes_next_aid_and_rejects_bad_files() {
        let map = AidMap {
            next_aid: 2,
            aids: BTreeMap::from([("custom/a".to_string(), 2), ("zigbee/bb".to_string(), 5)]),
        };
        let fixed = map.normalize().expect("valid map");
        assert_eq!(fixed.next_aid(), 6);

        let duplicate = AidMap {
            next_aid: 9,
            aids: BTreeMap::from([("custom/a".to_string(), 2), ("custom/b".to_string(), 2)]),
        };
        assert!(matches!(
            duplicate.normalize(),
            Err(AidMapError::InvalidAid { aid: 2, .. })
        ));

        let out_of_range = AidMap {
            next_aid: 9,
            aids: BTreeMap::from([("custom/a".to_string(), MAX_DEVICE_AID + 1)]),
        };
        assert!(matches!(
            out_of_range.normalize(),
            Err(AidMapError::InvalidAid { aid, .. }) if aid == MAX_DEVICE_AID + 1
        ));
    }

    #[test]
    fn serializes_as_json() {
        let mut map = AidMap::default();
        let lamp = endpoint("custom/yeelight-device-1");
        assert_eq!(map.aid(&lamp), Some(2));
        let json = serde_json::to_string(&map).expect("serialize");
        assert!(json.contains("\"next_aid\":3"), "{json}");
        assert!(json.contains("\"custom/yeelight-device-1\":2"), "{json}");
        let parsed: AidMap = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(parsed, map);
    }
}
