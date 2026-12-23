//! Translate a group signal once per member. Clocks belong to a generation,
//! never to a saved group, so reconnecting cannot replay an active waveform.
use haptics_hardware::{DeviceId, Request, Target};
use settings_core::haptics::*;
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};
pub type Result<T> = std::result::Result<T, String>;
pub fn device_id(d: &Device) -> DeviceId {
    DeviceId {
        id: d.id.clone(),
        generation: d.generation,
    }
}

#[derive(Clone)]
struct Sweep {
    feature: Feature,
    low: f64,
    high: f64,
    start: Instant,
    half: Duration,
    next: u128,
}
#[derive(Default)]
pub struct Motion {
    sweeps: BTreeMap<DeviceId, Vec<Sweep>>,
    expires: BTreeMap<DeviceId, Instant>,
}
fn target(id: &DeviceId, feature: &Feature, value: f64, ms: u32) -> Request {
    Request::Output(Target {
        device: id.clone(),
        feature_index: feature.index,
        kind: feature.kind.clone(),
        value,
        duration_ms: feature.duration.map(|(min, max)| ms.clamp(min, max)),
    })
}
fn level(f: &Feature, m: &Mapping, value: f64) -> f64 {
    // Preserve zero and direction for rate commands. A positional zero is a
    // real target and is intentionally distinct from the Stop command.
    if value == 0. && !f.positional() {
        return 0.;
    }
    if f.min < 0 {
        let scale = Mapping {
            invert: false,
            ..m.clone()
        }
        .level(value);
        return if f.max <= 0 || ((value < 0.) ^ m.invert) {
            -scale
        } else {
            scale
        };
    }
    m.level(value)
}
// Match the unsigned hardware command's rounding. A low nonzero UI
// percentage can still mean motor step zero on a 20-step vibrator.
fn single_motor_idle(d: &Device, request: &Request) -> bool {
    let ([f], Request::Output(t)) = (d.outputs.as_slice(), request) else {
        return false;
    };
    f.kind == "Vibrate" && f.min == 0 && f.max > 0 && (t.value * f64::from(f.max)).round() == 0.
}
impl Motion {
    pub fn forget(&mut self, id: &DeviceId) {
        self.sweeps.remove(id);
        self.expires.remove(id);
    }
    pub fn stop(&mut self, d: &Device) -> Request {
        let id = device_id(d);
        self.forget(&id);
        Request::Stop(id)
    }
    pub fn output(
        &mut self,
        d: &Device,
        f: &Feature,
        value: f64,
        ms: u32,
        now: Instant,
    ) -> Result<Request> {
        if !value.is_finite()
            || !(if f.min < 0 { -1.0 } else { 0.0 }..=if f.max <= 0 { 0.0 } else { 1.0 })
                .contains(&value)
            || ms > 60_000
        {
            return Err("Invalid output range".into());
        }
        let id = device_id(d);
        if let Some(sweeps) = self.sweeps.get_mut(&id) {
            sweeps.retain(|s| s.feature.index != f.index);
        }
        let value = level(f, &d.output_map(f), value);
        let request = target(&id, f, value, ms);
        if single_motor_idle(d, &request) {
            self.forget(&id);
        } else {
            self.expires
                .insert(id.clone(), now + Duration::from_secs(30));
        }
        Ok(request)
    }
    pub fn signal(
        &mut self,
        d: &Device,
        g: &Group,
        value: f64,
        ms: u32,
        now: Instant,
    ) -> Vec<Request> {
        // An unrelated group signal must not cancel the 30-second deadline
        // of a manual command on a device with no linked outputs.
        if !d.outputs.iter().any(|f| d.output_map(f).linked) {
            return Vec::new();
        }
        if value == 0. && !g.position {
            return vec![self.stop(d)];
        }
        let id = device_id(d);
        self.forget(&id);
        let mut out = Vec::new();
        let mut sweeps = Vec::new();
        for f in &d.outputs {
            let map = d.output_map(f);
            if !map.linked {
                continue;
            }
            // One axis can have several commands. In particular Solace Pro
            // has both native oscillation and timed movement on feature 0.
            // Never drive its positional loop and oscillator simultaneously.
            let rank = |feature: &Feature| match feature.kind.as_str() {
                "Oscillate" if !g.position => 3,
                "HwPositionWithDuration" => 2,
                "Position" => 1,
                "Oscillate" => 0,
                _ => -1,
            };
            if rank(f) >= 0
                && d.outputs.iter().any(|other| {
                    other.index == f.index && rank(other) > rank(f) && d.output_map(other).linked
                })
            {
                continue;
            }
            if !g.position && f.positional() {
                let half = g.period_ms / 2;
                let start = map.level(0.);
                let end = map.level(value);
                if f.duration.is_some() {
                    out.push(target(&id, f, end, half));
                } else {
                    out.push(target(&id, f, start, 0));
                }
                sweeps.push(Sweep {
                    feature: f.clone(),
                    low: start,
                    high: end,
                    start: now,
                    half: Duration::from_millis(half.into()),
                    next: 1,
                });
            } else {
                out.push(target(&id, f, level(f, &map, value), ms));
            }
        }
        if !sweeps.is_empty() {
            self.sweeps.insert(id.clone(), sweeps);
        }
        if out.first().is_some_and(|r| !single_motor_idle(d, r)) {
            self.expires.insert(id, now + Duration::from_secs(30));
        }
        out
    }
    pub fn tick(&mut self, now: Instant) -> Vec<Request> {
        let mut out = Vec::new();
        self.expires.retain(|id, end| {
            if now < *end {
                true
            } else {
                self.sweeps.remove(id);
                out.push(Request::Stop(id.clone()));
                false
            }
        });
        for (id, sweeps) in &mut self.sweeps {
            for s in sweeps {
                let elapsed = now.saturating_duration_since(s.start).as_millis();
                let half = s.half.as_millis();
                let step = elapsed / half;
                let progress = (elapsed % half) as f64 / half as f64;
                let timed = s.feature.duration.is_some();
                if timed && step < s.next {
                    continue;
                }
                s.next = step + 1;
                let frac = if timed { 1. } else { progress };
                let frac = if step.is_multiple_of(2) {
                    frac
                } else {
                    1. - frac
                };
                out.push(target(
                    id,
                    &s.feature,
                    s.low + (s.high - s.low) * frac,
                    (half - elapsed % half) as u32,
                ));
            }
        }
        out
    }
    pub fn active(&self, id: &DeviceId, now: Instant) -> bool {
        self.expires.get(id).is_some_and(|end| *end > now)
    }

    pub fn limit(&mut self, id: &DeviceId, deadline: Instant) {
        if let Some(end) = self.expires.get_mut(id) {
            *end = (*end).min(deadline);
        }
    }

    pub fn running(&self) -> bool {
        !self.expires.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn combo() -> Device {
        let mut d = Device {
            id: "combo".into(),
            generation: 1,
            ..Default::default()
        };
        for (i, k) in [
            "Vibrate",
            "Position",
            "HwPositionWithDuration",
            "Temperature",
            "Rotate",
        ]
        .iter()
        .enumerate()
        {
            d.outputs.push(Feature {
                index: [0, 1, 1, 2, 3][i],
                kind: k.to_string(),
                min: if i == 4 { -20 } else { 0 },
                max: 100,
                duration: (i == 2).then_some((100, 2000)),
                ..Default::default()
            });
        }
        d
    }
    #[test]
    fn unlinked_group_member_keeps_its_manual_deadline() {
        let mut d = combo();
        d.outputs.truncate(1);
        d.profile
            .outputs
            .insert(d.outputs[0].key(), Mapping::default());
        let mut motion = Motion::default();
        let start = Instant::now();
        motion.output(&d, &d.outputs[0], 0.5, 0, start).unwrap();
        let later = start + Duration::from_secs(10);
        for value in [0.8, 0.] {
            assert!(
                motion
                    .signal(&d, &Group::default(), value, 0, later)
                    .is_empty()
            );
            assert!(motion.active(&device_id(&d), later));
        }
        assert_eq!(
            motion.tick(start + Duration::from_secs(30)),
            vec![Request::Stop(device_id(&d))]
        );
    }
    #[test]
    fn idle_vibration_follows_the_mapped_hardware_step() {
        let mut d = combo();
        d.outputs.truncate(1);
        d.outputs[0].max = 20;
        let mut motion = Motion::default();
        let now = Instant::now();
        for (value, active) in [(0.03, true), (0.02, false), (0.05, true), (0., false)] {
            motion.output(&d, &d.outputs[0], value, 0, now).unwrap();
            assert_eq!(motion.active(&device_id(&d), now), active);
            let group = Group {
                position: true,
                ..Default::default()
            };
            assert_eq!(motion.signal(&d, &group, value, 0, now).len(), 1);
            assert_eq!(motion.active(&device_id(&d), now), active);
        }
    }
    #[test]
    fn mix_and_hotplug() {
        let mut m = Motion::default();
        let mut d = combo();
        let start = Instant::now();
        let commands = m.signal(&d, &Group::default(), 0.6, 1000, start);
        assert_eq!(commands.len(), 3);
        assert!(
            matches!(&commands[1],Request::Output(t) if t.kind=="HwPositionWithDuration" && t.value==0.6 && t.duration_ms==Some(1000))
        );
        assert!(m.tick(start + Duration::from_millis(900)).is_empty());
        assert_eq!(m.tick(start + Duration::from_millis(1000)).len(), 1);
        m.forget(&device_id(&d));
        d.generation += 1;
        assert!(m.tick(start + Duration::from_secs(2)).is_empty());
        assert!(matches!(
            m.signal(&d, &Group::default(), 0., 1000, start)[0],
            Request::Stop(_)
        ));
    }
    #[test]
    fn limits_and_expiration() {
        let mut m = Motion::default();
        let mut d = combo();
        let t = Instant::now();
        d.profile.outputs.insert(
            "3:Rotate".into(),
            Mapping {
                high: 50,
                invert: true,
                ..Default::default()
            },
        );
        assert!(
            matches!(m.output(&d,&d.outputs[4],0.5,0,t).unwrap(),Request::Output(t) if t.value == -0.25)
        );
        assert!(m.output(&d, &d.outputs[0], -1., 0, t).is_err());
        assert!(m.output(&d, &d.outputs[0], f64::NAN, 0, t).is_err());
        assert_eq!(
            m.tick(t + Duration::from_secs(30)),
            vec![Request::Stop(device_id(&d))]
        );
        assert!(m.tick(t + Duration::from_secs(31)).is_empty());
    }
    #[test]
    fn native_and_timed_movement_are_mutually_exclusive_on_one_feature() {
        let mut d = combo();
        d.outputs.push(Feature {
            index: 1,
            kind: "Oscillate".into(),
            max: 20,
            ..Default::default()
        });
        let mut motion = Motion::default();
        let start = Instant::now();
        for (position, kind) in [(false, "Oscillate"), (true, "HwPositionWithDuration")] {
            let list = motion.signal(
                &d,
                &Group {
                    position,
                    ..Default::default()
                },
                0.6,
                1000,
                start,
            );
            assert_eq!(list.len(), 3);
            assert!(
                list.iter()
                    .any(|r| matches!(r,Request::Output(t) if t.kind==kind))
            );
            assert!(motion.tick(start + Duration::from_secs(2)).is_empty());
        }
    }
}
