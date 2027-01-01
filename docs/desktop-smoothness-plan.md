> Historical measurements for the retired desktop. See [current scheduling and validation](compositor.md).

# Desktop frame pacing and resource usage plan

**Implementation status** — The roadmap below uses `5dfa71e` and Pila
0.15.0-r4 as its control. The r5 patch set and Settings r47 implement the
comparison tools, bounded previews, fewer GTK
updates and duplicate move/resize suppression. The timing experiments
and the 16 MiB preview source limit are opt-in. No new service or idle timer
is required.

The first diagnostic runs exercised the
shell and both renderers. Physical display, battery and constrained-device
comparisons remain open. The r6 renderer policy
prefers native hardware GLES, then hardware Zink, then software. The
CPU changes target compositor and
taskbar work. Background job policy and power settings stay unchanged.
Triple buffering is excluded from this release. GPU thumbnail scaling,
automatic profiles and effects remain conditional on the evidence described
below.

The virtual KMS results show
redraw-to-presentation time falling from 23.93 to 17.74 ms with direct
scanout. Both builds missed zero refreshes. The open question is which work
causes visible stalls during composition, especially on low-memory systems.

## Delivery order

Each row is a separately reversible change or investigation. Use the smallest
change that fixes a reproduced problem. Stop a branch of work when its target
is met or the evidence shows no benefit.

| Step | Deliverable | Start when | Decision |
|---|---|---|---|
| 1 | Matched comparison tool and hardware baseline | First | Identify the worst repeatable stall and its cost |
| 2 | Native GLES and Zink comparison | 1 | Measure native GLES and the Zink fallback |
| 3 | Cheaper previews and GTK updates | 1 shows shell work coincides with stalls | Reduce peak memory or missed frames without slower controls |
| 4 | Background work and memory pressure tests | 1 reproduces load-related stalls | Reduce contention and preserve job throughput |
| 5 | Adaptive timing and mixed-refresh experiments | 2 confirms timed composition | Improve tail latency without more misses on either output |
| 6 | Move, resize and damage handling | 1 reproduces interaction stalls | Reduce redraw work while preserving correct geometry |
| 7 | Buffering or GPU preview prototype | Earlier steps leave a measured bottleneck | Keep only if the gain justifies extra buffers |
| 8 | Hardware defaults and optional effects | Relevant experiments pass | Roll out only to configurations with evidence |

For the first release, target steps 1 and 2 plus the best supported low-cost
fix from steps 3–6. Compare each change in isolation before testing the combined
build. A renderer change can alter both GPU timing and memory use, so repeat
the baseline after selecting it.

## Acceptance criteria

Use the shipping Pila build as control for new comparisons. Preserve the
existing three-way comparison for historical
reports. The first three rows adapt its limits to a Pila-to-Pila comparison.
The other limits below are proposed criteria for this work.

| Measure | Requirement for a new default |
|---|---|
| Continuous, fixed-refresh composition under normal load | Median run p99 ≤ 1.25 refresh periods and missed intervals < 0.5%. Aim for ≤ 1.10 and < 0.1% |
| Pila idle CPU, one core | ≤ 1% and ≤ control + 0.2 percentage points. Aim for < 0.5% |
| Pila idle and settled proportional set size (PSS) | Each ≤ control + 5 MiB |
| Whole session | Pass `scripts/session-idle-summary.py`. No new resident service, periodic polling or redraws on an unchanged screen |
| Shell after 100 warm interaction cycles | ≤ 5 MiB retained growth in each session. No growing worker, widget, subscription, descriptor or texture counts |
| Start, Network, Sound and Power | Input to usable painted menu ≤ 100 ms on first open and ≤ 50 ms at warm p95 in the native Cairo fixture. Track accelerated GTK separately |
| Active cost for equal work | Investigate > 5% more CPU time, energy per completed task or background job duration. Reject a repeatable increase above that threshold for a default |
| Constrained devices | No new out-of-memory kills, sustained reclaim stalls or lost responsiveness. Keep the [installed 512 MiB Settings test](settings.md#resource-and-validation-scope) separate from live media and accelerated GPU targets |

Apply the limits to the combined release against the original control too.
The 5 MiB allowance is cumulative. Track peak memory during interactions,
shared buffers, GPU allocations and GPU busy time separately from PSS. Record
the counter source and avoid summing overlapping memory measurements. Missing
counters are unknown. Require energy measurements on battery hardware before
selecting a power-sensitive default.

Pick one primary outcome per experiment before running it, such as missed
intervals during a drag, p95 menu latency or peak preview memory. Require a
better median beyond the spread of repeated control runs and improvement in
at least two of three pairs. Inspect the worst run, p99.9, longest gap,
consecutive misses, discards and latency for regressions. Repeat noisy results
with more pairs. Keep the control on a tie, an unresolved regression or missing
evidence. Compare overload scenarios against the same load on the control.

## 1. Establish the baseline

The first patch should touch only the measurement tools and their tests.

1. Extend [the recorder](../scripts/compositor-performance.py) with a separate
   two-build comparison mode. Keep the current `record` and `compare` commands
   working. Store the tested change, binary hashes and actual renderer apart
   from the matched setup. Reject undeclared differences, missing data,
   mixed workloads and fewer than three independent pairs.
2. Fix warm-up accounting. [The probe](../tests/presentation-probe.c) counts
   presentations, but the recorder skips 60 lines including discards. Start
   the measured window after 60 successful presentations. Keep later discards
   and verify the requested presentation count. Compute consecutive misses
   before sorting intervals. Add a histogram, p99.9 and maximum gap.
3. Use the existing 640 × 360 client as a control. Add a larger composited
   scene with overlapping windows. Record the output from presentation feedback
   and segment output changes. Keep separate workloads for fullscreen DMA-BUF
   scanout, scripted desktop actions and variable refresh. Only apply the
   fixed-period calculation to continuously updating, synchronized clients.
4. Sample process CPU time, PSS and available GPU and energy counters from
   the test harness. Report CPU time per presentation and total work per
   scenario. Take peak-memory samples in a separate diagnostic pass if sampling
   affects timing. Keep per-frame logs, process scans and counters out of the
   normal session. Measure the harness against an uninstrumented run.
5. Add fixtures to [the comparator tests](../tests/test_compositor_performance.py)
   for warm-up discards, clustered stalls, bad clocks, output changes, invalid
   sync, unequal setups, missing metrics and a faster but more expensive build.
   Run fixture tests in CI. Keep timing decisions on controlled hardware.

**Collection protocol.** Alternate control and candidate across at least
three fresh sessions each. Match kernel, build options, GPU, driver, output
layout, scale, GTK renderer, TLP mode, power source, brightness and workload.
Let temperature and login activity settle. Collect ≥ 60 seconds of idle time
and 3,600 measured presentations per continuous run. Extend to ≥ 10,000 for
p99.9 decisions. Record first-use and warmed runs separately. Save raw reports,
run order and test scripts alongside the comparison.

Use `RUST_LOG=pila::frames=debug` for a diagnostic pass. Verify `gpu_frames`
for fenced composition, `direct` for scanout and `held` for delayed scheduling.
Check the applicable counters during the measured scene. Separate unsupported
fence paths. Redraw-to-presentation, GTK after-paint and physical input latency
are different measurements.

| Test environment | Work to repeat |
|---|---|
| Installed x86_64 integrated GPU, 60 Hz | Overlap, drag, resize, scrolling a local page, menus, grouped hover, Alt+Tab, video, recording and fullscreen transitions |
| Physical 120/144 Hz and mixed 60 + 144 Hz | Repeat with the second output idle, playing video and sharing a window. Score each display separately |
| Low-memory VM and a supported ARM board with working graphics | Login, menu cycles, preview bursts, software fallback, compilation, local file copy, package activity and controlled memory pressure, one load at a time |
| Laptop on mains and battery | Repeat the chosen workloads at fixed brightness and TLP mode. Measure idle power, energy per task and throttling |
| Headless RDP, nested Moonlight and virtual KMS | Startup, resize, input, capture, fallback and logout regressions. Reserve physical timing claims for physical displays |

## 2. Compare renderers before tuning deadlines

Use [the session launcher](../aports/uflinux/uflinux-compositor) with its
normal automatic selection and with `UFLINUX_PILA_RENDERER=zink` in the login
environment. Verify the actual renderer in Displays. If both runs use the
same path, label the comparison unavailable. Keep application drivers fixed.
Include cold startup, shader warm-up, regular composition, scanout transitions
and recording. Start with one available GPU, then repeat on Intel, AMD,
Adreno, Raspberry Pi and NVIDIA where each path works.

Record a per-device result with driver version, latency, CPU, peak memory,
power and failures. Keep automatic selection on untested devices. Preserve
explicit driver overrides, the fallback before desktop startup, application isolation and
the existing remote backends. Extend [the launcher tests](../tests/test_compositor.py)
before changing selection. Never restart a running desktop to switch drivers.

## 3. Reduce shell work and preview memory

**Previews.** Instrument [capture](../settings/desktop/src/thumbnails.rs),
[card lifetime](../settings/desktop/src/preview.rs) and
[scaling](../settings/shared/wayland_capture.rs) in a test build. The current
worker serializes full-size captures and allows four per rolling second.
One 3840 × 2160 RGBA source takes about 31.6 MiB, even though its 320 × 180
thumbnail takes only 225 KiB. Measure both before choosing a fix.

- If bursts cause misses, prioritize the first visible tile and space the
  remaining captures over successive frames while the card is active. Keep
  the rolling cap, cancellation and icon fallback. Avoid a permanent timer.
- If retained pixels dominate, test a limit of eight images per card
  (about 1.76 MiB of raw pixels) versus 64. Evict offscreen images first.
  Measure recaptures while scrolling back. Keep images scoped to the hover
  and release them on dismissal. Defer cross-hover caching unless traces
  show a benefit and stale window content can be excluded.
- If source buffers dominate on constrained machines, test a lower preview-only
  size limit with title and icon fallback. Preserve normal screenshots.
  Exercise duplicate titles, rapid cancellation, lock, hotplug and two monitors.
  Preserve the [hover and handoff timings](start-menu.md) and check time to
  first usable card as well as time to all visible images.

**GTK.** Profile `settings/desktop/src/{panel,start_search,desktop_icons}.rs`
and `settings/start-menu/src/{catalog,menu,widgets}.rs`. Reuse the resident
catalog and cancellable search. Count layout, icon decode and paint work
while typing or updating one clock, tray or taskbar item. Update only changed
widgets. Move measured blocking work off the GTK thread with bounded requests
and discard superseded results. Preserve Cairo on software GL.

Use `tests/desktop-memory-bench.py` for memory and `tests/desktop-frame-probe.py`
for diagnostics. Add direct input-to-usable-after-paint instrumentation and
resource counts for the native fixture. Preserve the existing Cairo-specific
`scripts/desktop-performance-gate.py` and its historical replacement criteria.

## 4. Protect responsiveness under load

Correlate missed frames with CPU scheduling delay, memory and I/O pressure
where exposed, swap activity and job duration. The [login refresh](../settings/desktop/src/login_refresh.rs)
uses the background group on supported sessions. BFQ already targets rotational disks. Test background
worker concurrency and lower priority for identified competing jobs first.
Compare constrained and normal memory using the [current swap policy](memory-compression.md).

Only trial compositor priority changes if CPU wake delays remain. Verify
launched clients retain normal priority and audio, input and background
progress stay healthy. Avoid new privileges, real-time scheduling and permanent
frequency boosts. Test TLP modes before considering short boosts. Evaluate
storage and compression changes one device class at a time. Leave global
kernel settings alone when the problem is local to an application.

## 5. Tune Pila's scheduler

Work in [the adaptive patch](../aports/pila/uflinux-adaptive-vblank.patch),
primarily `src/udev/render_late.rs` and `src/udev/draw.rs`. Test each change
against the same renderer with `render-late = true` on both builds.

1. Replay measured wake, submission, fence and presentation times through
   deterministic Rust tests. Cover cold start, a single spike, sustained load,
   idle gaps, missed deadlines, mode changes and missing or stale fences.
2. Compare the two-second cooldown with 4, 16 and 60 early frames after
   escalating misses. Count completed frames per output, bound recovery by
   elapsed time and reset on stable delivery. Never wake an idle output to
   advance recovery.
3. Separately test a refresh-dependent safety margin with a measured minimum
   and a running estimate of deviation. Wake delay is already in the cost
   sample. Avoid charging it twice. Keep the current 1.65 ms margin and
   2.4 ms composition floor as controls. Draw immediately if time is short.
4. Retain separate direct and composited estimates. Add another workload
   class only if traces show persistent interference. Compare the current
   busiest-pending-output allowance against reserving time only for competing
   deadlines. Reject gains on one monitor that introduce stalls on another.

Use fixed-size per-output state, no allocations per frame and the existing
one-shot timer. Preserve early draws for lock, resize, animation, missing
timing and transitions. Keep tearing, VRR and remote paths isolated. Exercise
30 through 360 Hz in unit tests and confirm meaningful results on hardware.

## 6. Improve drag and resize

Trace Pila's move and resize grabs, configure acknowledgements, buffer reuse
and damaged area. Test fast and delayed clients under Wayland and Xwayland.
Coalesce redundant redraws and resize requests while preserving ordered input,
final geometry and configure acknowledgements. Reuse the last valid buffer
while waiting for clients. Trial temporary scaling only if stalls remain.
Avoid repeated texture allocation and unnecessary full-screen damage.

Check cursor alignment, exposed edges, fractional scale, snapping, maximization,
cross-output moves and monitor removal. Extend `tests/desktop-tiling.py` and
the desktop smoke tests. Compare damaged area, allocations, missed frames
and final resize latency. Reject stale pixels or lost input.

## 7. Deferred GPU experiments outside the r6 release

- **Dynamic buffering.** First trace existing buffer counts, waits for free
  buffers, pending flips and queue depth. Only try another buffer if starvation
  explains the stalls. Allow at most one extra allocation per affected output
  during overload. Bound queued work and release storage after recovery and
  fence completion. One extra 4K 32-bit buffer costs about 31.6 MiB before
  alignment and driver overhead. Start with one extra buffer across the
  entire session and fall back to the existing path on allocation failure.
  Disable the experiment on constrained profiles. Reject higher interaction
  latency, lost scanout or retained memory.
- **GPU thumbnails.** If capture dominates step 3, prototype scaling at the
  source before transferring pixels. Compare total GPU time, allocation peaks,
  copied bytes and energy against the CPU path. Keep the existing capture
  permissions, cancellation, transforms and fallback.

## 8. Roll out validated defaults

Use three test profiles before adding any automatic selection. Reuse existing
preferences and evaluate them once at login or when the user changes a setting.
Avoid a resident hardware scoring process.

| Profile | Initial experiment | Fallback |
|---|---|---|
| Lightweight | Title-only previews on software rendering and verified low-memory devices | Restore the saved preview choice |
| Balanced | Shipping settings plus changes that passed the common tests | Use this profile on unknown hardware |
| High performance | Offer a verified higher refresh mode on mains power | Require confirmation and preserve the existing 15-second display rollback |

Keep visual preferences independent of TLP and respect personal overrides.
If renderer choice is useful, expose Auto and native GLES for the next login
in Displays.

Test fullscreen-only VRR separately on compatible panels, including flicker,
windowed transitions, recording and resume. Follow [physical validation](hardware-validation.md).
Automatic reduced motion disables animations on software and unknown renderers.
Validate the 90–150 ms effects on hardware GLES and Zink. Check interruption,
changing reduced motion mid-transition and idle callbacks after completion.
Measure CPU, power and frame delivery during animations and at rest.

### Packaging, verification and rollback

- For Pila changes, synchronize patches and SHA-512 entries in
  `aports/pila/APKBUILD` and the apps repository's `aports/build-tools/pila`.
  Bump affected package revisions. For launcher or defaults changes refresh
  `aports/uflinux/APKBUILD` with `python3 scripts/update-checksums.py`.
- Run `python3 scripts/check.py`, the affected Python tests, the desktop Rust
  tests and Pila's packaged library tests. Run desktop and VM smoke tests,
  then check all four package architectures. Keep performance tools out of
  shipped images.
- Attach the comparison reports, hardware setup, resource deltas, failures
  and decision to each proposed default. Update Pila notes and
  the relevant Settings or Start menu documentation with accepted results.
- Keep each experiment independently revertible. Restore the previous package
  and defaults on regression, leaving personal files intact. For diagnosis,
  `render-late = false` forces immediate drawing and
  `UFLINUX_PILA_RENDERER=gles` skips the Zink probe at login. Restoring the
  original scheduler requires the previous build.
