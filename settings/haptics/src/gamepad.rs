//! Read only sysfs capability metadata. The system broker and kernel perform
//! the final identity/capability check before binding a physical controller.
use settings_core::haptics::*;
use std::collections::BTreeMap;
use std::fs;

pub fn gamepads() -> Vec<Gamepad> {
    let mut pads = vec![];
    for e in fs::read_dir("/sys/class/input")
        .into_iter()
        .flatten()
        .flatten()
    {
        let Some(input) = e
            .file_name()
            .to_string_lossy()
            .strip_prefix("input")
            .and_then(|n| n.parse::<u32>().ok())
        else {
            continue;
        };
        let read = |name: &str| {
            fs::read_to_string(e.path().join(name))
                .unwrap_or_default()
                .trim()
                .to_owned()
        };
        if !matches!(read("id/bustype").as_str(), "0003" | "0005") {
            continue;
        }
        let bit = |file: &str, bit: usize| {
            let bits = usize::BITS as usize;
            read(file)
                .split_ascii_whitespace()
                .rev()
                .nth(bit / bits)
                .and_then(|s| usize::from_str_radix(s, 16).ok())
                .is_some_and(|v| v & (1 << (bit % bits)) != 0)
        };
        if !bit("capabilities/key", 304)
            || !bit("capabilities/abs", 0)
            || !bit("capabilities/abs", 1)
        {
            continue;
        }
        pads.push(Gamepad {
            input,
            name: read("name"),
            rumble: bit("capabilities/ff", 80),
        });
    }
    pads.sort_by_key(|p| p.input);
    pads
}
#[derive(Default)]
pub struct Latches(BTreeMap<u16, (bool, bool)>);
impl Latches {
    pub fn map(&mut self, route: &Route, reading: Option<f64>) -> u16 {
        let Some(value) = reading else {
            self.0.remove(&route.code);
            return route.neutral();
        };
        if !route.button() {
            return (value * 65535.).round() as u16;
        }
        let pressed = value >= 0.5;
        if !route.toggle {
            return u16::from(pressed);
        }
        let state = self.0.entry(route.code).or_default();
        if pressed && !state.0 {
            state.1 = !state.1;
        }
        state.0 = pressed;
        u16::from(state.1)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn toggle_is_edge_triggered_and_releases_on_disconnect() {
        let mut latch = Latches::default();
        let r = Route {
            id: "a".into(),
            feature: "1:Button".into(),
            code: 304,
            toggle: true,
        };
        let seq = [
            Some(1.),
            Some(1.),
            Some(0.),
            Some(1.),
            Some(0.),
            Some(1.),
            None,
        ];
        assert_eq!(seq.map(|v| latch.map(&r, v)), [1, 1, 1, 0, 0, 1, 0]);
        assert_eq!(
            latch.map(
                &Route {
                    code: 0,
                    toggle: false,
                    ..r
                },
                None
            ),
            32768
        );
    }
}
