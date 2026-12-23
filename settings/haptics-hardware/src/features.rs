use crate::{Candidate, DeviceId, DeviceInfo, Event, InputInfo, OutputInfo, Target};
use buttplug_client::{
    ButtplugClientDevice,
    device::{ClientDeviceCommandValue, ClientDeviceOutputCommand},
};
use buttplug_core::message::{
    DeviceFeatureInput, DeviceFeatureOutput, InputCommandType, InputType, InputTypeReading,
    OutputType,
};
use tokio::sync::mpsc::UnboundedSender;

const OUTPUT_TYPES: [OutputType; 9] = [
    OutputType::Vibrate,
    OutputType::Rotate,
    OutputType::Oscillate,
    OutputType::Constrict,
    OutputType::Temperature,
    OutputType::Spray,
    OutputType::Led,
    OutputType::Position,
    OutputType::HwPositionWithDuration,
];

// These are the only reading variants represented in InputReadingV4 at this revision.
const INPUT_TYPES: [InputType; 4] = [
    InputType::Battery,
    InputType::Rssi,
    InputType::Button,
    InputType::Pressure,
];

pub(crate) fn describe(
    device: &ButtplugClientDevice,
    candidate: Candidate,
    id: DeviceId,
) -> DeviceInfo {
    let mut outputs = Vec::new();
    let mut inputs = Vec::new();
    for (&feature_index, f) in device.device_features() {
        let feature = f.feature();
        for kind in OUTPUT_TYPES {
            // This TCode handler's untimed position also writes R0. Expose
            // only its bounded L0 trajectory, which does not move another axis.
            if candidate.protocol.as_deref() == Some("tcode-v03") && kind == OutputType::Position {
                continue;
            }
            let Some(limits) = feature.get_output_limits(kind) else {
                continue;
            };
            let range = limits.step_limit();
            let duration_ms = match feature.get_output(kind) {
                Some(DeviceFeatureOutput::HwPositionWithDuration(properties)) => {
                    let duration = properties.duration();
                    let min = duration.start().max(1) as u32;
                    // StopCmd does not cancel position moves already sent to hardware.
                    let max = duration.end().clamp(0, 1000) as u32;
                    if max < min || range.start() < 0 {
                        continue;
                    }
                    Some((min, max))
                }
                _ => None,
            };
            outputs.push(OutputInfo {
                feature_index,
                description: feature.description().clone(),
                kind: kind.to_string(),
                min: range.start(),
                max: range.end(),
                duration_ms,
            });
        }
        for kind in INPUT_TYPES {
            let Some(sensor) = feature.get_input(kind) else {
                continue;
            };
            let props = match sensor {
                DeviceFeatureInput::Battery(p)
                | DeviceFeatureInput::Rssi(p)
                | DeviceFeatureInput::Button(p)
                | DeviceFeatureInput::Pressure(p) => p,
                _ => continue,
            };
            let Some(range) = props.value().first() else {
                continue;
            };
            inputs.push(InputInfo {
                feature_index,
                description: feature.description().clone(),
                kind: kind.to_string(),
                min: range.start(),
                max: range.end(),
            });
        }
    }
    DeviceInfo {
        id,
        name: device.name().clone(),
        candidate,
        outputs,
        inputs,
    }
}

impl OutputInfo {
    fn command(&self, value: f64, duration: Option<u32>) -> Option<ClientDeviceOutputCommand> {
        if !value.is_finite() || self.min > self.max {
            return None;
        }
        let (min, max) = (f64::from(self.min), f64::from(self.max));
        let steps = if self.min >= 0 && (0.0..=1.0).contains(&value) {
            min + value * (max - min)
        } else if self.max <= 0 && (-1.0..=0.0).contains(&value) {
            max - value * (min - max)
        } else if self.min < 0 && self.max > 0 && (-1.0..=1.0).contains(&value) {
            if value < 0.0 {
                -value * min
            } else {
                value * max
            }
        } else {
            return None;
        };
        let steps = ClientDeviceCommandValue::Steps(steps.round() as i32);
        let kind = self.kind.parse().ok()?;
        if kind == OutputType::HwPositionWithDuration {
            let (min, max) = self.duration_ms?;
            let duration = duration.unwrap_or(max);
            if !(min..=max).contains(&duration) {
                return None;
            }
            Some(ClientDeviceOutputCommand::HwPositionWithDuration(
                steps, duration,
            ))
        } else {
            ClientDeviceOutputCommand::from_command_value(kind, &steps).ok()
        }
    }
}

pub(crate) async fn write(
    device: &ButtplugClientDevice,
    info: &DeviceInfo,
    target: &Target,
) -> Result<(), String> {
    if !device.connected() || info.id != target.device {
        return Err("The connection has changed".into());
    }
    let command = info
        .outputs
        .iter()
        .find(|f| f.feature_index == target.feature_index && f.kind == target.kind)
        .and_then(|f| f.command(target.value, target.duration_ms))
        .ok_or("Unsupported output, intensity or duration")?;
    let feature = device
        .device_features()
        .get(&target.feature_index)
        .ok_or("Unknown feature")?;
    feature
        .run_output(&command)
        .await
        .map_err(|e| e.to_string())
}

pub(crate) fn reading(id: &DeviceId, index: u32, reading: InputTypeReading) -> Event {
    let kind = InputType::from(reading).to_string();
    let value = match reading {
        InputTypeReading::Battery(value) | InputTypeReading::Button(value) => value.data().into(),
        InputTypeReading::Rssi(value) => value.data().into(),
        InputTypeReading::Pressure(value) => i32::try_from(value.data()).unwrap_or(i32::MAX),
    };
    Event::Input {
        device: id.clone(),
        feature_index: index,
        kind,
        values: vec![value],
    }
}

/// Use the declared capability on each feature. A read does not imply a
/// subscription and an output channel is never treated as sensor feedback.
pub(crate) async fn sensors(
    device: &ButtplugClientDevice,
    id: &DeviceId,
    events: &UnboundedSender<Event>,
    battery_only: bool,
) -> Result<(), String> {
    let mut found = false;
    for (&index, feature) in device.device_features() {
        for kind in INPUT_TYPES {
            if battery_only && kind != InputType::Battery {
                continue;
            }
            let Some(sensor) = feature.feature().get_input(kind) else {
                continue;
            };
            if !battery_only && sensor.command().contains(InputCommandType::Subscribe) {
                feature
                    .run_input_subscribe(kind)
                    .await
                    .map_err(|e| e.to_string())?;
            }
            if sensor.command().contains(InputCommandType::Read) {
                found = true;
                let sample = feature
                    .run_input_read(kind)
                    .await
                    .map_err(|e| e.to_string())?;
                let _ = events.send(reading(id, index, sample));
            }
        }
    }
    if battery_only && !found {
        return Err("Battery read unavailable".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ClientDeviceCommandValue::Steps;
    use buttplug_core::message::InputValue;

    #[test]
    fn signed_and_discrete_steps_are_validated() {
        let mut output = OutputInfo {
            feature_index: 0,
            description: String::new(),
            kind: "Rotate".into(),
            min: -20,
            max: 50,
            duration_ms: None,
        };
        assert!(matches!(
            output.command(-0.5, None),
            Some(ClientDeviceOutputCommand::Rotate(Steps(-10)))
        ));
        assert!(matches!(
            output.command(0.5, None),
            Some(ClientDeviceOutputCommand::Rotate(Steps(25)))
        ));
        assert!(output.command(f64::NAN, None).is_none());
        assert!(output.command(1.01, None).is_none());
        output.min = 0;
        output.max = 3;
        output.kind = "Constrict".into();
        assert!(matches!(
            output.command(0.5, None),
            Some(ClientDeviceOutputCommand::Constrict(Steps(2)))
        ));
        assert!(output.command(-0.1, None).is_none());
        output.kind = "HwPositionWithDuration".into();
        output.duration_ms = Some((10, 1000));
        assert!(output.command(0.5, Some(1001)).is_none());
        assert!(output.command(0.5, Some(0)).is_none());
        assert!(matches!(
            output.command(0.5, Some(100)),
            Some(ClientDeviceOutputCommand::HwPositionWithDuration(
                Steps(2),
                100
            ))
        ));
    }

    #[test]
    fn sensor_events_preserve_source_and_sign() {
        let id = DeviceId {
            id: "a".into(),
            generation: 4,
        };
        assert_eq!(
            reading(&id, 3, InputTypeReading::Rssi(InputValue::new(-65))),
            Event::Input {
                device: id,
                feature_index: 3,
                kind: "Rssi".into(),
                values: vec![-65]
            }
        );
    }
}
