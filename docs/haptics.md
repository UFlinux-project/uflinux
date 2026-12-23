# Haptic devices

## Connect and stop

Open **Settings → Bluetooth → Connect a haptic device → Bluetooth LE**.
Choose a device from the results and select **Connect**. For a known LVS
peripheral you can also open its Bluetooth details and choose **Connect with
Buttplug**. The Bluetooth quick panel has the same device controls.

After identification, the Bluetooth list and device details use the model
from the connected device profile. For example, an identified LVS-B12
appears as **Lovense Solace Pro**. Its original Bluetooth name remains
available in the detail card. Two identical models get a short device
suffix or a number. The connection name alone never enables controls.
Icons identify vibration, repeated motion, rotation and target position.
The battery meter shows the latest reported charge. Use the refresh button
beside it to request a new reading.

For a Lovense HID dongle or a serial port, use **Settings → Pointing Devices
→ Connect a haptic device**. Choose the protocol that matches the serial
device before connecting. A wrong protocol can send unintended commands.
The session needs access to the selected serial port or HID adapter.

**Buttplug** appears in Settings and search once the service has identified
at least one supported device. Browsing the page sends no movement commands.
Connecting can trigger protocol initialization. Keep moving parts clear,
start at a low setting and keep the physical power switch accessible.
Use **Stop** on a device or group, or **Stop all** for the session.
A stop cancels the current commands. A new signal from a linked gamepad or
an approved application can start outputs again. Disconnect those sources
to prevent further commands.

A device times out after 30 seconds without a new output request. Software
cannot guarantee that a disconnected peripheral receives a stop. A position
move already accepted by firmware may run to completion. The session limits
individual timed moves to one second.

Device controls follow the desktop display language. The labels below use
the English source strings. Device names, user-defined group names and
protocol identifiers keep their original spelling.

## Groups and limits

1. Open **Buttplug → Groups**, name a group and choose **Add**.
2. Select that group on each device. A device can belong to one group.
3. Expand the group and move its intensity slider. Linked vibration, rotation
   and oscillation channels respond together. Position-only outputs repeat a
   sweep over the selected fraction of their range. The default period is
   two seconds. Native oscillation takes priority over a software sweep when
   both control the same mechanism.
4. To seek a position, enable **Target position instead of repeated movement**
   and choose **Apply**. Zero is a position in this mode. Use **Stop** to stop.
5. Under each output, **Output mapping** sets the lower and upper limits,
   gain, inversion and whether to follow group and gamepad signals.
   These settings also scale direct controls. Unlinking excludes the output
   from common signals. An explicit device stop can still stop all channels.

For example, Lovense Gemini exposes **Vibration · 1** and **Vibration · 2**.
The two sliders work independently. To control both from one group, leave
**Follow group and gamepad** enabled on both. Each motor can have its own
gain and limit. With both channels unlinked, moving the group slider
leaves the timeout of a manual command intact.

Limits operate in the units that the device protocol exposes. In particular,
on Lovense Solace Pro the oscillation level changes speed. The pinned
Buttplug driver requests full travel even at the lowest nonzero speed.
Always allow clearance for the entire stroke. Use timed positioning to
choose a specific target. Temperature, spray, light and constriction need
explicit selection before following intensity.

The desktop stores group names, device identities, membership and mappings
in `$XDG_CONFIG_HOME/uflinux/haptics.json` (normally
`~/.config/uflinux/haptics.json`, mode 0600). It restores a profile only
when identity, model and feature keys still match. A restart requires
reconnecting the devices. Input readings and last commands are never saved.
Controller export, gamepad links and application approvals are session choices.

An unexpected BLE disconnect leaves other members running. While the worker
is active it retries previously connected peers every five seconds. The
worker exits after a minute with no active device or scan. A returning member
waits for a new command. Manual disconnect cancels retries. Reconnect USB
and serial devices explicitly to avoid driving a different device on a reused port.

## Controllers

Enable **Virtual controller** on a group or an ungrouped device to export
one Linux evdev endpoint named **UFlinux Haptics**. A group can expose up
to eight axes and sixteen buttons. Unavailable members leave their input
slots neutral. Applications should handle capability changes on hotplug.
A device with only linked outputs can still accept rumble. Sensor readings
are only available when the device protocol reports them.

To use a physical gamepad, pair it normally, open **Gamepad** and select
**Refresh**. Choose the pad, enable **Mirror gamepad vibration** and press
**Apply**. The default target is **All connected devices**. Select a group
to narrow it. The original controller continues to handle its own events and
rumble. The stronger of the two Linux `FF_RUMBLE` channels drives the common
intensity. Effects sent directly to a vendor HID interface bypass Linux
force feedback and are outside this path.

For each available sensor, select a stick component, trigger, D-pad direction
or button. Calibrate analog inputs under the device. **Toggle** changes
a button on each rising edge. Otherwise a button follows the input at the
halfway threshold. Assign each target only once. Move a physical stick to
take priority over both mapped components. Returning to the neutral zone
restores the live sensor value. Physical and mapped button presses combine
with logical OR. Disconnecting the input clears its toggle.

The pinned Buttplug revision exposes pressure and button inputs when present.
The Linux mapping layer also accepts contact and position samples. A motor
target is never treated as a measured position.

### Physical buttons and built-in programs

The firmware may run a preset when you press a button, even while the
device is connected. A Bluetooth connection alone cannot disable presets.
On devices that report a button press and support vibration, the worker
requests a stop on the rising edge while PC output is idle.

For a verified Lovense Mission 2 (model CA) connected directly over BLE,
**Touch controls** exposes recognized `TouchMode` reports for local input
mapping. Each report supplies a mode number, without a touch location or
a button identity. This vendor-specific input stays local and is omitted
from the standard Buttplug server. No phone is required.

When PC output is idle, each valid Mission 2 report requests a single
`Vibrate:0;` write, even if the previous level was already zero. The
worker leaves active PC output alone. There is no timer that repeatedly
sends zero, and battery reports never trigger suppression. An unreported
button press can still start a preset. Keep the hardware controls accessible.

In direct BLE tests a Mission 2 B press started vibration without a matching
report. Solace Pro (model BA) also sent no input notifications for its four
adjustment buttons, pattern selection or stopping. These buttons cannot
currently be assigned to a gamepad through this connection.

## Local applications

1. Turn on **Local server** in the Buttplug page. For a VM, open the client
   or browser inside the guest.
2. Select the client's Intiface or Buttplug WebSocket connection and enter
   `ws://localhost:12345`. The server accepts Buttplug v3 and v4 JSON over
   loopback on IPv4 and, when available, IPv6. No public port is required.
3. Choose **Connect** in the client. A desktop prompt shows the reported
   browser origin when available and the name supplied by the client.
   The same request appears on the Buttplug page and in the notification
   center under the clock. These labels are supplied by the peer.
   Only approve a connection you just initiated.
4. Choose **Allow** to grant access to controls and supported readings for
   all published endpoints. **Deny** closes a pending connection without
   interrupting local output. One client at a time can connect.

The notification is private to the desktop session. It adds no second
banner or sound and is excluded from Bluetooth forwarding. Opening the
notification center or clearing the notification never grants control.
You can still use the prompt or Settings if you dismiss the notification.
Answering in any of these places, expiry or disconnection removes the
request. A later connection needs a new decision.

The server allows 60 seconds for approval. A client can close the connection
earlier. If approval expires, reconnect from the client and accept the new
request. If the browser cannot resolve localhost, try `ws://127.0.0.1:12345`
inside the guest. A browser on the host has its own loopback interface.

A group appears as one device with a shared intensity channel followed by
its members' controls and sensors. Clients should refresh indices after
membership changes. The server exposes connected endpoints, with discovery
and transport settings controlled from Settings. It supports a subset of
the Buttplug protocols. It provides no remote configuration or raw BLE API.
Turning it off or losing the last peripheral closes the listener and clears
approval. Reconnecting a peripheral leaves it off.

## Implementation and verification

The desktop session owns an on-demand unprivileged worker at
`/usr/libexec/uflinux-haptics`. It uses the project workspace's pinned
[Buttplug Rust libraries](https://github.com/buttplugio/buttplug/tree/179b0d9306f519912c10bdddd111686622b7f63a)
and [btleplug](https://github.com/deviceplug/btleplug) with BlueZ.
The hardware layer selects individual BLE peers, a single Lovense HID
adapter (1915:520a) or non-console serial ports with the tcode-v03,
nextlevelracing, kizuna or nobra profiles. The Lovense dongle and direct
BLE sessions are mutually exclusive. Transport discovery does not grant
control of nearby peers.

Settings sends typed requests over the existing session bus. The private
pipe carries readings separately from shared state. Lock and suspend
tear down the worker. The system service independently authorizes active
local users through Polkit for `OpenHaptics`. It validates a connected
Unix packet socket and relays bounded controller commands. That API is
also callable by other authorized local programs. The privileged helper
keeps the kernel descriptor and never handles BLE device commands.

Controller features require the matching x86_64 kernel input patch and
signed `uflinux-haptics` module in the companion UFlinux kernel repository.
The module creates virtual input nodes and links selected physical gamepads.
The protocol parser, networking and group scheduler run in user space.
On a stock kernel the device controls and loopback server can still be used.

Run the transport, worker and broker tests from the settings workspace.

```sh
cargo test --locked -p haptics-hardware -p uflinux-haptics -p uflinux-settings-system
make -C po check
```

In a private graphical session with D-Bus, run the GTK integration tests
without a connected peripheral.

```sh
cargo test --locked -p uflinux-settings settings_haptics -- --ignored --test-threads=1
cargo test --locked -p uflinux-settings settings_browser_consent -- --ignored --test-threads=1
cargo test --locked -p uflinux-desktop --bin uflinux-desktop haptics_notification_lifetime -- --ignored --test-threads=1
```
