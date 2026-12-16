//! Mapping rules for HOMEd `cover` exposes (curtains, blinds, shutters,
//! garage doors/gates) to HAP `WindowCovering` and `GarageDoorOpener`.

use serde_json::Value;

/// HAP service kind used for a HOMEd `cover` expose type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CoverKind {
    #[default]
    WindowCovering,
    GarageDoorOpener,
}

impl CoverKind {
    /// HOMEd `options.cover`: `garage` and `gate` become GarageDoorOpener;
    /// all positional types (`curtain`, `blind`, `shutter`, `awning`, `screen`,
    /// `window`, or absent) become WindowCovering.
    pub fn from_homed(value: Option<&str>) -> Self {
        match value {
            Some("garage") | Some("gate") => Self::GarageDoorOpener,
            _ => Self::WindowCovering,
        }
    }
}

/// Cover service type and position inversion from HOMEd expose options.
#[derive(Debug, Clone, PartialEq)]
pub struct CoverOptions {
    pub kind: CoverKind,
    /// HOMEd `options.invertCover`: invert the 0..100 position.
    pub invert: bool,
}

impl Default for CoverOptions {
    fn default() -> Self {
        Self {
            kind: CoverKind::WindowCovering,
            invert: false,
        }
    }
}

/// HOMEd `cover` property values (also used as commands).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CoverAction {
    Open,
    Close,
    Stop,
}

impl CoverAction {
    pub fn from_homed(value: &str) -> Option<Self> {
        match value {
            "open" => Some(Self::Open),
            "close" => Some(Self::Close),
            "stop" => Some(Self::Stop),
            _ => None,
        }
    }

    pub fn as_homed(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Close => "close",
            Self::Stop => "stop",
        }
    }
}

/// Cover state parsed from a HOMEd `fd` payload.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CoverState {
    pub position: Option<u8>,
    pub action: Option<CoverAction>,
}

/// Parses `position` (0..100 %) and `cover` (`open`/`close`/`stop`) from a
/// HOMEd `fd` payload; other fields are ignored.
pub fn parse_cover_fd(payload: &Value) -> CoverState {
    CoverState {
        position: payload
            .get("position")
            .and_then(Value::as_f64)
            .map(|value| value.round().clamp(0.0, 100.0) as u8),
        action: payload
            .get("cover")
            .and_then(Value::as_str)
            .and_then(CoverAction::from_homed),
    }
}

/// Converts a HOMEd raw position to the HAP position, honouring `invertCover`.
pub fn cover_hap_position(raw: u8, invert: bool) -> u8 {
    let value = raw.min(100);
    if invert {
        100 - value
    } else {
        value
    }
}

/// Converts a HAP position back to the HOMEd raw position.
pub fn cover_homed_position(hap: u8, invert: bool) -> u8 {
    cover_hap_position(hap, invert)
}

/// HAP `CurrentDoorState`: 0 open, 1 closed, 2 opening, 3 closing, 4 stopped.
/// HOMEd `cover` reports open/close/stop; position helps when `cover` is
/// temporarily absent or between endpoints.
pub fn garage_door_state(
    action: Option<CoverAction>,
    position: Option<u8>,
    target_door_state: Option<u8>,
) -> Option<u8> {
    if let Some(action) = action {
        return Some(match action {
            CoverAction::Open => 0,
            CoverAction::Close => 1,
            CoverAction::Stop => 4,
        });
    }
    let position = position?;
    if position >= 100 {
        Some(0)
    } else if position == 0 {
        Some(1)
    } else if target_door_state == Some(0) {
        Some(2)
    } else if target_door_state == Some(1) {
        Some(3)
    } else {
        Some(4)
    }
}

/// HAP `TargetDoorState` value for a HOMEd `cover` action (0 open, 1 closed).
pub fn garage_target_door_state(action: CoverAction) -> Option<u8> {
    match action {
        CoverAction::Open => Some(0),
        CoverAction::Close => Some(1),
        CoverAction::Stop => None,
    }
}

/// HOMEd `cover` command for a HAP `TargetDoorState` value (0 open, 1 closed).
pub fn garage_cover_command(target_door_state: u8) -> Option<CoverAction> {
    match target_door_state {
        0 => Some(CoverAction::Open),
        1 => Some(CoverAction::Close),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn maps_cover_kind_and_options() {
        assert_eq!(
            CoverKind::from_homed(Some("garage")),
            CoverKind::GarageDoorOpener
        );
        assert_eq!(
            CoverKind::from_homed(Some("gate")),
            CoverKind::GarageDoorOpener
        );
        assert_eq!(
            CoverKind::from_homed(Some("shutter")),
            CoverKind::WindowCovering
        );
        assert_eq!(
            CoverKind::from_homed(Some("window")),
            CoverKind::WindowCovering
        );
        assert_eq!(CoverKind::from_homed(None), CoverKind::WindowCovering);
    }

    #[test]
    fn parses_cover_fd_and_inverts_positions() {
        let state = parse_cover_fd(&json!({ "cover": "open", "position": 60, "extra": 1 }));
        assert_eq!(state.position, Some(60));
        assert_eq!(state.action, Some(CoverAction::Open));
        assert_eq!(
            parse_cover_fd(&json!({ "position": 150 })),
            CoverState {
                position: Some(100),
                action: None
            }
        );
        assert_eq!(cover_hap_position(30, false), 30);
        assert_eq!(cover_hap_position(30, true), 70);
        assert_eq!(cover_homed_position(70, true), 30);
        assert_eq!(CoverAction::from_homed("stop"), Some(CoverAction::Stop));
        assert_eq!(CoverAction::Stop.as_homed(), "stop");
        assert_eq!(CoverAction::from_homed("opening"), None);
    }

    #[test]
    fn maps_garage_door_state_and_commands() {
        assert_eq!(
            garage_door_state(Some(CoverAction::Open), None, None),
            Some(0)
        );
        assert_eq!(
            garage_door_state(Some(CoverAction::Close), None, None),
            Some(1)
        );
        assert_eq!(
            garage_door_state(Some(CoverAction::Stop), None, None),
            Some(4)
        );
        assert_eq!(garage_door_state(None, Some(100), None), Some(0));
        assert_eq!(garage_door_state(None, Some(0), None), Some(1));
        assert_eq!(garage_door_state(None, Some(50), Some(0)), Some(2));
        assert_eq!(garage_door_state(None, Some(50), Some(1)), Some(3));
        assert_eq!(garage_door_state(None, Some(50), None), Some(4));
        assert_eq!(garage_target_door_state(CoverAction::Open), Some(0));
        assert_eq!(garage_target_door_state(CoverAction::Close), Some(1));
        assert_eq!(garage_target_door_state(CoverAction::Stop), None);
        assert_eq!(garage_cover_command(0), Some(CoverAction::Open));
        assert_eq!(garage_cover_command(1), Some(CoverAction::Close));
        assert_eq!(garage_cover_command(2), None);
    }
}
