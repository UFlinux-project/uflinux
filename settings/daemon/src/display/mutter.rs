use super::*;
use crate::compositor;
use glib::{Variant, variant::ToVariant};

type Props = HashMap<String, Variant>;
type Spec = (String, String, String, String);
type Timing = (String, i32, i32, f64, f64, Vec<f64>, Props);
type Monitor = (Spec, Vec<Timing>, Props);
type Logical = (i32, i32, f64, u32, bool, Vec<Spec>, Props);
type State = (u32, Vec<Monitor>, Vec<Logical>, Props);

/// The worker's round trip to the compositor gets the same budget the caller already
/// waits on. What the compositor does while it is re-laying-out the seat is the same work
/// whether the machine is fast or slow, so a call that is answered late is not a call that
/// will never be answered, and a worker that gives up on it takes output management down
/// for the rest of the session with it.
const CHANGE_TIMEOUT_MS: i32 = APPLY_TIMEOUT_SECS as i32 * 1000;

fn variable(props: &Props) -> bool {
    props.get("refresh-rate-mode").and_then(Variant::str) == Some("variable")
}
fn flag(props: &Props, key: &str) -> bool {
    props.get(key).and_then(Variant::get) == Some(true)
}
fn rate(hz: f64) -> i32 {
    (hz * 1000.).round() as i32
}

fn outputs(state: &State) -> Vec<Output> {
    state
        .1
        .iter()
        .filter(|(_, _, p)| !flag(p, "is-for-lease"))
        .map(|(spec, modes, props)| {
            let mut o = Output {
                name: spec.0.clone(),
                make: spec.1.clone(),
                model: spec.2.clone(),
                serial: spec.3.clone(),
                scale: 1.,
                hdr: props.get("color-mode").and_then(Variant::get) == Some(1u32),
                hdr_control: props
                    .get("supported-color-modes")
                    .and_then(Variant::get::<Vec<u32>>)
                    .is_some_and(|v| v.contains(&1)),
                six_bpc: flag(props, "uflinux-six-bpc"),
                six_bpc_control: props.contains_key("uflinux-six-bpc"),
                ..Output::default()
            };
            if let Some((x, y, scale, transform, ..)) = state.2.iter().find(|l| l.5.contains(spec))
            {
                (o.enabled, o.x, o.y, o.scale, o.transform) = (true, *x, *y, *scale, *transform);
            }
            for (_, w, h, hz, _, scales, p) in modes {
                let m = Mode {
                    width: *w,
                    height: *h,
                    refresh: rate(*hz),
                    preferred: flag(p, "is-preferred"),
                };
                o.adaptive_sync_control |= variable(p);
                if flag(p, "is-current") {
                    o.current = Some(m.clone());
                    o.adaptive_sync = variable(p);
                }
                let index = o
                    .modes
                    .iter()
                    .position(|a| (a.width, a.height, a.refresh) == (*w, *h, m.refresh))
                    .unwrap_or_else(|| {
                        o.modes.push(m.clone());
                        o.mode_scales.push(ModeScales::default());
                        o.modes.len() - 1
                    });
                o.modes[index].preferred |= m.preferred;
                // The same resolution and refresh rate can have distinct
                // fixed and variable timings. Match the request lookup below.
                let supported = &mut o.mode_scales[index];
                let values = if variable(p) {
                    &mut supported.variable
                } else {
                    &mut supported.fixed
                };
                for &scale in scales {
                    if (0.5..=4.0).contains(&scale) && !values.contains(&scale) {
                        values.push(scale);
                    }
                }
                values.sort_by(f64::total_cmp);
            }
            o
        })
        .collect()
}

fn request(state: &State, configs: &[OutputConfig], method: u32) -> Result<Variant> {
    validate::displays(configs, &outputs(state))?;
    let enabled = || configs.iter().filter(|c| c.enabled);
    let primary = enabled()
        .find(|c| {
            state
                .2
                .iter()
                .any(|l| l.4 && l.5.iter().any(|s| s.0 == c.name))
        })
        .or_else(|| enabled().next())
        .ok_or("Missing primary display")?;
    let left = enabled().map(|c| c.x).min().unwrap_or(0);
    let top = enabled().map(|c| c.y).min().unwrap_or(0);
    let mut logical = Vec::new();
    for c in enabled() {
        let m = c.mode.as_ref().ok_or("Missing display mode")?;
        let (_, modes, _) = state
            .1
            .iter()
            .find(|(s, ..)| s.0 == c.name)
            .ok_or("Display disconnected")?;
        let timing = modes
            .iter()
            .find(|(_, w, h, hz, _, scales, p)| {
                (m.width, m.height, m.refresh) == (*w, *h, rate(*hz))
                    && variable(p) == c.adaptive_sync
                    && scales.iter().any(|s| (*s - c.scale).abs() < 0.0001)
            })
            .ok_or("The display does not support this combination of mode, VRR and scale")?;
        let props = Props::from([
            ("color-mode".into(), u32::from(c.hdr).to_variant()),
            ("uflinux-six-bpc".into(), c.six_bpc.to_variant()),
        ]);
        logical.push((
            c.x - left,
            c.y - top,
            c.scale,
            c.transform,
            c.name == primary.name,
            vec![(c.name.clone(), timing.0.clone(), props)],
        ));
    }
    Ok((state.0, method, logical, Props::new()).to_variant())
}

fn current(bus: &compositor::Service) -> Result<State> {
    bus.call_within("GetCurrentState", None, CHANGE_TIMEOUT_MS)?
        .get()
        .ok_or_else(|| "Invalid Mutter display state".into())
}

pub(super) fn worker(
    wake: UnixStream,
    rx: mpsc::Receiver<Command>,
    events: async_channel::Sender<Event>,
) -> Result<()> {
    compositor::watch(
        wake,
        "org.gnome.Mutter.DisplayConfig",
        "/org/gnome/Mutter/DisplayConfig",
        "MonitorsChanged",
        |bus, changed| {
            if changed {
                // A refresh the compositor was not ready to answer is reported, not fatal.
                // The next signal or command reads the state again and the daemon marks
                // output management available once it does; a worker that gave up here took
                // output management down for the rest of the session, which is what made a
                // slow answer permanent.
                match current(bus) {
                    Ok(state) => {
                        let _ = events.send_blocking(Event::Outputs(outputs(&state)));
                    }
                    Err(reason) => {
                        let _ = events.send_blocking(Event::Unavailable(reason));
                    }
                }
            }
            while let Ok(Command::Apply(configs, reply, canceled)) = rx.try_recv() {
                let result = (|| {
                    let state = current(bus)?;
                    // Verify then apply temporarily. The settings journal owns confirmation/recovery.
                    for method in [0, 1] {
                        let args = request(&state, &configs, method)?;
                        if canceled.load(Ordering::Acquire) {
                            return Err("Display change canceled".into());
                        }
                        bus.call_within("ApplyMonitorsConfig", Some(&args), CHANGE_TIMEOUT_MS)?;
                    }
                    Ok(())
                })();
                let _ = reply.try_send(result);
            }
            Ok(true)
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hdr_and_variable_refresh_are_independent_on_reconnect() {
        let spec = ("DP-2".into(), "UF".into(), "Panel".into(), "12".into());
        let mode = (
            "fixed".into(),
            2560,
            1440,
            99.946,
            1.,
            vec![1., 1.25],
            Props::from([("is-current".into(), true.to_variant())]),
        );
        let mut state: State = (
            1,
            vec![(
                spec.clone(),
                vec![mode],
                Props::from([
                    (
                        "supported-color-modes".into(),
                        vec![0u32, 2, 1].to_variant(),
                    ),
                    ("color-mode".into(), 1u32.to_variant()),
                ]),
            )],
            vec![(0, 0, 1.25, 0, true, vec![spec], Props::new())],
            Props::new(),
        );
        let direct = &outputs(&state)[0];
        assert!(direct.hdr && direct.hdr_control && !direct.adaptive_sync_control);
        let mut config = [direct.config()];
        assert!(request(&state, &config, 0).is_ok());
        config[0].adaptive_sync = true;
        assert!(request(&state, &config, 0).is_err());
        config[0].adaptive_sync = false;
        let props = &mut state.1[0].2;
        props.insert("supported-color-modes".into(), vec![0u32, 2].to_variant());
        props.insert("color-mode".into(), 0u32.to_variant());
        let mst = &outputs(&state)[0];
        assert!(!mst.hdr && !mst.hdr_control && !mst.adaptive_sync_control);
        assert!(request(&state, &config, 0).is_err());
    }

    #[test]
    fn modes_round_trip_and_conflicting_color_requests_fail() {
        let spec = ("DP-1".into(), "UF".into(), "Panel".into(), "12".into());
        let modes = vec![
            (
                "fixed".into(),
                1920,
                1080,
                59.94,
                1.,
                vec![1., 1.25, 4. / 3.],
                Props::from([("is-current".into(), true.to_variant())]),
            ),
            (
                "variable".into(),
                1920,
                1080,
                59.94,
                1.,
                vec![1.],
                Props::from([("refresh-rate-mode".into(), "variable".to_variant())]),
            ),
        ];
        let props = Props::from([
            ("supported-color-modes".into(), vec![0u32, 1].to_variant()),
            ("uflinux-six-bpc".into(), false.to_variant()),
        ]);
        let state: State = (
            12,
            vec![(spec.clone(), modes, props)],
            vec![(0, 0, 1., 0, true, vec![spec], Props::new())],
            Props::new(),
        );
        assert_eq!(
            state.to_variant().type_().as_str(),
            "(ua((ssss)a(siiddada{sv})a{sv})a(iiduba(ssss)a{sv})a{sv})"
        );
        let o = &outputs(&state)[0];
        assert!(o.adaptive_sync_control && o.hdr_control && o.six_bpc_control);
        assert_eq!(o.modes.len(), 1);
        assert_eq!(o.mode_scales.len(), o.modes.len());
        assert_eq!(o.mode_scales[0].fixed, [1., 1.25, 4. / 3.]);
        assert_eq!(o.mode_scales[0].variable, [1.]);
        let mut c = [o.config()];
        for &scale in &o.mode_scales[0].fixed {
            c[0].scale = scale;
            assert!(request(&state, &c, 0).is_ok());
        }
        c[0].scale = 1.;
        c[0].adaptive_sync = true;
        c[0].six_bpc = true;
        let args = request(&state, &c, 0).unwrap();
        assert_eq!(args.type_().as_str(), "(uua(iiduba(ssa{sv}))a{sv})");
        assert!(args.print(true).contains("variable"));
        c[0].hdr = true;
        assert!(request(&state, &c, 0).is_err());
        c[0].six_bpc = false;
        assert!(request(&state, &c, 0).is_ok());
        c[0].scale = 1.25;
        assert!(request(&state, &c, 0).is_err());
    }

    #[test]
    #[ignore = "requires a disposable compositor on the session bus"]
    fn verify_virtual_display() {
        let (_writer, reader) = UnixStream::pair().unwrap();
        reader.set_nonblocking(true).unwrap();
        compositor::watch(
            reader,
            "org.gnome.Mutter.DisplayConfig",
            "/org/gnome/Mutter/DisplayConfig",
            "MonitorsChanged",
            |bus, _| {
                let state = current(bus)?;
                let outputs = outputs(&state);
                assert_eq!(outputs[0].name, "Meta-0");
                let configs: Vec<_> = outputs.iter().map(Output::config).collect();
                bus.call_within(
                    "ApplyMonitorsConfig",
                    Some(&request(&state, &configs, 0)?),
                    CHANGE_TIMEOUT_MS,
                )?;
                Ok(false)
            },
        )
        .unwrap();
    }

    #[test]
    fn restore_second_display_after_resolution_and_scale_change() {
        let dp: Spec = (
            "DP-1".into(),
            "Example".into(),
            "Panel".into(),
            "123".into(),
        );
        let other: Spec = (
            "DP-2".into(),
            "Example".into(),
            "Panel".into(),
            "456".into(),
        );
        let props = Props::from([
            ("is-current".into(), true.to_variant()),
            ("is-preferred".into(), true.to_variant()),
        ]);
        let timing = ("hd".into(), 1920, 1080, 60., 1., vec![1.], props);
        let state: State = (
            3,
            vec![
                (dp.clone(), vec![timing.clone()], Props::new()),
                (other.clone(), vec![timing.clone()], Props::new()),
            ],
            vec![
                (0, 0, 1., 0, true, vec![dp], Props::new()),
                (1920, 0, 1., 0, false, vec![other], Props::new()),
            ],
            Props::new(),
        );
        let current = outputs(&state);
        let mut saved = current.clone();
        let old = Mode {
            width: 3840,
            height: 2160,
            refresh: 60000,
            preferred: true,
        };
        saved[1].current = Some(old.clone());
        saved[1].modes = vec![old];
        saved[1].mode_scales[0].fixed = vec![1., 2.];
        saved[1].scale = 2.;
        let config = layout::restore(&saved, &current).unwrap();
        assert!(config.iter().all(|c| c.enabled));
        assert_eq!(config[1].scale, 1.);
        request(&state, &config, 0).unwrap();
    }
}
