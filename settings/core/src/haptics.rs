//! Shared presentation and control types. No sensor samples in Snapshot/Changed.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const PORT: u16 = 12345;
pub const SERIAL: &[&str] = &["tcode-v03", "kizuna", "nobra", "nextlevelracing"];

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Feature {
    pub index: u32,
    pub kind: String,
    pub label: String,
    pub min: i32,
    pub max: i32,
    pub duration: Option<(u32, u32)>,
}
impl Feature {
    pub fn key(&self) -> String {
        format!("{}:{}", self.index, self.kind)
    }
    pub fn positional(&self) -> bool {
        matches!(self.kind.as_str(), "Position" | "HwPositionWithDuration")
    }
    pub fn sensor(&self) -> bool {
        matches!(
            self.kind.as_str(),
            "Pressure" | "Position" | "Button" | "Contact" | "TouchMode"
        )
    }
    pub fn button(&self) -> bool {
        matches!(self.kind.as_str(), "Button" | "Contact")
    }
    pub fn defaults(&self) -> Mapping {
        Mapping {
            linked: matches!(
                self.kind.as_str(),
                "Vibrate" | "Rotate" | "Oscillate" | "HwPositionWithDuration" | "Position"
            ),
            ..Mapping::default()
        }
    }
}

/// Percentages expressed in normalized device units, not vendor-specific steps.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Mapping {
    pub linked: bool,
    pub low: u8,
    pub high: u8,
    pub gain: u16,
    pub invert: bool,
}
impl Default for Mapping {
    fn default() -> Self {
        Self {
            linked: false,
            low: 0,
            high: 100,
            gain: 100,
            invert: false,
        }
    }
}
impl Mapping {
    pub fn valid(&self) -> bool {
        self.low < self.high && self.high <= 100 && self.gain <= 200
    }
    pub fn level(&self, x: f64) -> f64 {
        let span = f64::from(self.high.saturating_sub(self.low));
        let intensity = (x.abs() * f64::from(self.gain) / 100.).min(1.);
        (f64::from(self.low)
            + span
                * if self.invert {
                    1. - intensity
                } else {
                    intensity
                })
            / 100.
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Profile {
    pub group: Option<String>,
    pub controller: bool,
    pub outputs: BTreeMap<String, Mapping>,
    pub inputs: BTreeMap<String, Mapping>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Group {
    pub position: bool,
    pub period_ms: u32,
    pub controller: bool,
}
impl Default for Group {
    fn default() -> Self {
        Self {
            position: false,
            period_ms: 2000,
            controller: false,
        }
    }
}
pub fn group_id(name: &str) -> String {
    format!("group:{name}")
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Device {
    pub id: String,
    pub generation: u64,
    pub path: String,
    pub name: String,
    pub battery: Option<u8>,
    pub outputs: Vec<Feature>,
    pub inputs: Vec<Feature>,
    pub profile: Profile,
}
impl Device {
    pub fn endpoint(&self) -> String {
        self.profile
            .group
            .as_deref()
            .map(group_id)
            .unwrap_or_else(|| self.id.clone())
    }
    pub fn output_map(&self, f: &Feature) -> Mapping {
        self.profile
            .outputs
            .get(&f.key())
            .cloned()
            .unwrap_or_else(|| f.defaults())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Candidate {
    pub id: String,
    pub name: String,
    pub serial: bool,
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    pub devices: Vec<Device>,
    pub groups: BTreeMap<String, Group>,
    pub candidates: Vec<Candidate>,
    pub scanning: bool,
    pub pending: Vec<String>,
    pub controllers: Vec<String>,
    pub pads: Vec<Gamepad>,
    pub link: Option<Link>,
    pub server: bool,
    pub client: Option<String>,
    pub approved: bool,
    pub token: u64,
    pub error: Option<String>,
}
impl State {
    pub fn visible(&self) -> bool {
        !self.devices.is_empty()
    }
    pub fn pending_client(&self) -> Option<&str> {
        self.client
            .as_deref()
            .filter(|_| self.visible() && self.server && !self.approved && self.token != 0)
    }
    pub fn online(&self, id: &str) -> bool {
        self.devices.iter().any(|d| d.endpoint() == id)
    }
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "kebab-case", deny_unknown_fields)]
pub enum Command {
    Scan {
        transport: String,
    },
    Connect {
        id: String,
        protocol: Option<String>,
    },
    Bluetooth {
        path: String,
        name: String,
    },
    Disconnect {
        id: String,
    },
    Forget {
        id: String,
    },
    Battery {
        id: String,
    },
    Group {
        name: String,
        config: Option<Group>,
    },
    Profile {
        id: String,
        profile: Profile,
    },
    Set {
        id: String,
        generation: u64,
        feature: String,
        value: i16,
        duration_ms: u32,
    },
    Signal {
        group: String,
        value: u8,
    },
    Stop {
        target: Option<String>,
    },
    Server {
        enabled: bool,
    },
    Approve {
        token: u64,
        allow: bool,
    },
    Inputs {},
    Gamepads {},
    Link {
        config: Option<Link>,
    },
    Shutdown {},
}

pub type Samples = BTreeMap<String, BTreeMap<String, i32>>;
#[derive(Serialize, Deserialize)]
pub enum Update {
    State(State),
    Samples(Samples),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Gamepad {
    pub input: u32,
    pub name: String,
    pub rumble: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Route {
    pub id: String,
    pub feature: String,
    // Linux ABS_* or BTN_* code. Button codes start at BTN_SOUTH.
    pub code: u16,
    pub toggle: bool,
}
impl Route {
    pub fn button(&self) -> bool {
        self.code >= 304
    }
    pub fn neutral(&self) -> u16 {
        if matches!(self.code, 0 | 1 | 3 | 4 | 16 | 17) {
            32768
        } else {
            0
        }
    }
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Link {
    pub input: u32,
    pub mirror: bool,
    pub group: Option<String>,
    pub routes: Vec<Route>,
}
impl Link {
    pub fn valid(&self) -> bool {
        (self.mirror || !self.routes.is_empty())
            && self.routes.iter().filter(|r| r.button()).count() <= 16
            && self.routes.iter().filter(|r| !r.button()).count() <= 8
            && self.routes.iter().enumerate().all(|(i, r)| {
                matches!(r.code,0..=5|9|10|16|17|304..=318|544..=547)
                    && (r.button() || !r.toggle)
                    && !self.routes[..i].iter().any(|other| other.code == r.code)
            })
    }
}
