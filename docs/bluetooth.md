# Bluetooth

Use **Settings → Bluetooth** or the Bluetooth button beside Network. UFLinux
shows them on local systems with a Bluetooth controller or radio switch.
Bluetooth starts off on fresh installations. The switch changes a machine-wide
preference, so turning it off also disconnects other users' devices. Have a
wired input device available before switching off a Bluetooth keyboard or mouse.

For [haptic devices](haptics.md), **Connect a haptic device** selects a
Bluetooth LE peripheral for Buttplug. An identified device adds a Settings
page with controls, groups, input mapping and an optional local server.

Select the device name to open its controls. In the taskbar, **Back** or
**Escape** returns to the device list. The gear opens Bluetooth Settings
from the list and the selected device’s settings from its detail view.
The list grows as devices appear and scrolls when space runs out. The button
at the end of each row pairs, connects or disconnects. **Add Device** starts
a 30-second scan.

While the Bluetooth radio is on, the taskbar panel reads the device list,
connection state and battery levels when opened and every two seconds until
closed. Opening device details includes that device’s supported controls
in the refresh. These checks leave nearby device discovery and personal
activity readings under your control.
Check any pairing code on both devices and confirm. Nearby devices disappear
after the scan unless paired or connected. Only Settings can **Show unnamed
devices**. A Bluetooth address used as the name counts as unnamed.

**Manage Device** provides rename, trust and forget actions. **Refresh**
reads the device again after a change made on the hardware. Playback and
pairing remain independent of module support.

* The detail view shows volume, mute and **Set Default** for matching audio
  inputs and outputs. Sound settings also provide profile selection.
* The list, device view and Power settings use component levels where available
  and fall back to the BlueZ battery. Charging indicators require an explicit
  report. The low battery notification defaults to a downward crossing of 15%.
* In **Preferences**, mark favorites, set the alert percentage (zero disables
  it), and select or reorder taskbar controls. Favorites move to the front of
  their connection group. The reconnect option makes one attempt when the
  adapter session starts. Disconnecting manually does not trigger a retry.
* Enter a name under **Save current controls** to capture the current settings.
  Reusing a name updates a preset. Apply it in either detail view or select it
  under **Apply on connection**. Each write requires a supported value and
  runs in sequence. A failed write stops the sequence. Earlier changes remain.
* Optional connection actions set the power profile, output or volume.
  Audio actions wait up to 15 seconds for a matching audio event. Pause on
  disconnect asks running MPRIS players to pause. Rules cannot run commands.
* To link an application, start playback and open **Preferences → Playback
  applications**. Choose **Route here** to move its playback to this device,
  or link a saved preset on an audio or input device. For example, save a
  mouse DPI preset, open a game's audio stream and link that game to the
  preset. Matching uses the stream's application ID, with its process binary
  or application name as fallbacks. Each stream moves once, so a later
  manual move sticks. The first matching connected output in the device
  list wins. If several applications match different presets, the stream
  with the highest index wins. When the last one closes, the connection
  preset returns if configured. Recording streams are excluded.
* **Activity** reads available measurements once on opening and on refresh.
  PineTime and compatible Huami watches supply steps. Standard Bluetooth
  Heart Rate and Running Speed and Cadence services may also supply pulse,
  speed and cadence. A missing measurement stays unavailable. The helper
  releases its notification subscriptions after each request. Readings are
  returned directly to the requester and omitted from the shared snapshot.
* Step history, sensor history and folder synchronization are independent
  and initially off. Step history keeps the last count for up to 30 dates.
  Sensor history keeps up to 96 timestamped samples. Disabling either removes
  its local history. Forgetting the device removes both.
* **Sync readings** writes the latest sample to a per-device JSON file in
  a folder you choose. This is a one-way export on each reading. You can
  choose a folder managed by your own sync client. The file contains a Unix
  timestamp, readings and units. It is created with mode 0600. Check the
  folder's sharing settings before enabling this option. Turning it off
  stops future exports and leaves existing copies intact.
* For devices advertising Object Push, **Send Files** opens a local file picker.
* In Files, select up to 64 local regular files and choose **Send via Bluetooth**.
  Select a paired recipient supporting Object Push. For incoming files, choose
  **More options → Receive Files** in the taskbar panel or **Receive Files**
  in Bluetooth Settings. Only paired senders can request a transfer for the next
  ten minutes. Approve each file within 30 seconds. Downloads keeps a numbered
  copy on a name collision. Locking ends the receive window. The desktop also
  closes the window on logout, radio loss or OBEX service loss.
* On watches with a writable New Alert characteristic, **Watch notifications**
  takes a comma-separated allowlist of desktop IDs, for example
  `org.example.Chat, org.example.Mail`. Use the app name if it sends no desktop
  ID. An empty list turns forwarding off. App name is the default content.
  Titles and previews are optional and truncated to the available alert size.
  Do Not Disturb, muted apps, private or transient notices, a locked screen,
  remote sessions and unverified or inactive login sessions suppress forwarding.
  Delivery is best effort. Busy or disconnected watches do not queue messages.
* Some older Huami models need their existing 16-byte watch key. Use **Unlock**
  and enter 32 hexadecimal characters. By default the authorization lasts for
  the watch connection. **Save in Secret Service** requires a running keyring.
  Leave the entry blank on a subsequent unlock to use a saved key. Forgetting a
  device removes its forwarding preferences. Delete a saved key in the keyring
  separately. UFLinux does not obtain keys from cloud accounts or enroll new keys.

## Activation and ownership

The OpenRC `uflinux-bluetooth` hook checks
`/etc/uflinux/bluetooth-enabled`. Only the authorized Settings system helper
changes the flag during normal operation. The boot hook and udev hotplug hook
serialize service changes. Removing the last controller stops bluetoothd and
preserves the preference. Upgrades from before 0.1.0-r54 preserve reconnection
for an enabled boot hook with a stored BlueZ bond. A later opt-out survives
upgrades. A hardware radio block takes precedence.

The desktop session owns one event-driven BlueZ object cache, pairing agent
and discovery session. It watches service ownership, controller and rfkill
changes and resume. It skips BlueZ enumeration when disabled or unavailable.
The UI consumes the same snapshot in GTK4 and libadwaita. The OBEX agent
registers only on request. The desktop shares no pairing replies or watch
keys in the snapshot. Device status and visible pairing prompts are accessible
to applications on the user's session bus.

## Device modules

The [registry](../settings/data/bluetooth/devices.json) lists the exact model
names, profile IDs and service UUIDs. All listed integrations are **experimental**.
Automated coverage uses mocks and packet vectors. No physical models have
been certified. A family name alone does not establish support. Some devices
need a second BLE connection provided by BlueZ. UFLinux never creates that
connection just to run a module.

| Profiles and example devices | Features to test |
| --- | --- |
| Samsung Galaxy Buds2 Pro, Sony WH-1000XM5, Soundcore Q30 | Noise mode and component levels where reported |
| Buds4 and Buds4 Pro | Noise mode, earbud and case charge. A matching model UUID enables EQ, single-bud noise control, ambient sound during calls, seamless connection and reminder settings. Also supports gesture switches, voice boost, volume normalization and 360 audio. Pro adds ambient level, voice detection and delay, auto pause, siren detection and ear tip fit when reported |
| AirPods Pro | Adaptive mode and reduction level when advertised, component batteries, microphone, press and hold timing, ear detection, single-bud noise control, volume swipe, personalized volume and conversation awareness |
| Bose QuietComfort Ultra | Quiet and Aware, voice prompts, multipoint and immersive audio where reported |
| Nothing Ear, Ear (2), CMF Buds Pro 2 and Buds 2 Plus | Noise modes, including adaptive for recognized product IDs, low latency, dual connection and CMF spatial audio where reported |
| Pixel Buds Pro, Jabra Elite 7 Active, SoundPEATS H3, EarFun Air Pro 4, 1MORE EVO, Baseus Bowie MH1 | Noise mode |
| Sennheiser Momentum 4, Skullcandy Crusher ANC 2, Bowers & Wilkins Pi5 S2 | ANC on and off |
| JBL Live Buds 3, Dell EB525 | Current noise filter |
| Huawei FreeBuds Pro 2, Honor Magic Earbuds, OnePlus Buds 4, OPPO Enco X2, QCY N70, Moondrop Space Travel 2 | Component or earbud battery |
| Cambridge Audio Melomania Touch, Fairphone Fairbuds | Sound through and firmware on Melomania, EQ presets on Fairbuds |
| Bose SoundLink Color II, Soundcore Motion+, JBL Flip 7 and Charge 5 | Bose standby timer, voice prompts and charge, Motion+ EQ, JBL battery |
| Logitech MX Master, MX Anywhere, MX Ergo, MX Vertical, Signature M650, G604 | HID++ DPI, SmartShift and secondary button remapping on supported devices |
| Logitech MX Keys, Apple Magic Keyboard, Magic Mouse, Magic Trackpad, ZMK Corne | Input diagnostics including media keys, scrolling and multitouch when exposed |
| DualSense, DualSense Edge, DualShock 3 and 4, Xbox One S, Series and Elite 2, Nintendo Joy-Con, Switch Pro, Wii Remote and Balance Board | Axis samples, joydev centering and face buttons, 300 ms vibration test. DualSense and Edge also have light bar and trigger resistance actions |
| 8BitDo Pro 2, GameSir T4 Pro, GuliKit KingKong 2 Pro, Steam Controller, Luna, Stadia, SHIELD | Same controller functions through the kernel input driver |
| Amazfit Bip, GTR, GTS, Cor, Band 5, Mi Band 3, Zepp E | Legacy watch authorization and current step count when available |
| PineTime running InfiniTime | Steps, standard sensors and watch alerts |
| Pebble Time, Casio GB-5600B, Fossil Hybrid HR, Withings ScanWatch | Pebble firmware, Casio clock sync, Fossil pairing status, ScanWatch battery |
| Sony SmartBand 2, Polar H10 | Stamina mode and dual connection respectively, plus heart rate where exposed |
| Garmin Forerunner 55, Huawei Band 6, Honor Band 5, Redmi Watch 3 | Connection diagnostics, readable Device Information and standard sensors when exposed. Proprietary activity sync and encrypted message forwarding are unavailable. |

Input features depend on the kernel driver, current seat permissions and
Bluetooth address association. No global access to input or hidraw devices
is granted. Keyboard input is never sampled. Standard GATT Device Information,
Immediate Alert and New Alert rows depend on the device's actual characteristics
and flags. Use **Refresh** if a controller driver finishes loading after connection.

### Verification coverage

The registry tests cover all 43 profiles, including alternate names, owner names,
suffixes and missing cached UUIDs. The table describes the additional coverage.
Each row applies to the listed UFLinux profile IDs.

| Profiles | Verification beyond name matching |
| --- | --- |
| `samsung` | Physical Buds4 status and ANC round trip, recorded Buds2 packet, simulated fragmented messages, model and placement checks, gesture encoding, EQ and paired-field acknowledgements |
| `sony`, `apple` | Simulated Sony MDR v2 negotiation, noise change and readback, complete and truncated AirPods status replies, AirPods battery and adaptive-mode vectors |
| `pinetime` | Private BlueZ bus with delayed services, step count, heart-rate notification, opt-in history, folder export and deletion checks |
| `fairbuds`, `charge`, `huami` | Preset, battery and authentication test vectors |
| `pixel`, `nothing` | Outgoing frames and serial discovery, simulated CMF product and low-latency readback |
| `soundlink` | Simulated voice prompt change preserving the language, timer and battery |
| `bose`, `q30`, `jbl`, `huawei`, `hey`, `sennheiser`, `jabra`, `soundpeats`, `earfun`, `1more`, `skull`, `baseus`, `cambridge`, `moondrop`, `dell`, `motion`, `pebble` | Shared serial discovery tests only |
| `qcy`, `garmin`, `band`, `casio`, `fossil`, `withings`, `swr12`, `polar`, `bw` | Shared GATT service and duplicate characteristic tests only |
| `logitech`, `magic`, `zmk`, `playstation`, `xbox`, `nintendo`, `gamepad` | Input capability and retry tests, SmartShift readback, controller report flags and CRC, joydev calibration bounds and button order |

The Sony helper uses the [MDR v2 protocol](https://github.com/Omega-Destroyer/PairFree/blob/main/docs/sony/PROTOCOL.md).
It checks the protocol version and supported functions before requesting noise
status on table 1. It preserves the device's reported layout and requires a
fresh status after a change. Only the Buds4 have been tested on physical hardware here.

### Troubleshooting device controls

Run `uflinux-settingsctl bluetooth status` with the device connected. An empty
`module` means no profile has been selected. If `module_error` is true, check
`module_error_reason` and use **Refresh** beside the device to retry. A
successful refresh clears the error. After an upgrade, restart the desktop
session to load the updated registry parser and helper together. Older parsers
reject registry entries with unfamiliar fields.

For classic Bluetooth serial controls, run
`sdptool browse --uuid 0x0003 ADDRESS` with the device address from the
snapshot. This asks for RFCOMM services. A plain `sdptool browse` can report
`Service Search failed: Invalid argument` or omit the control service even
when audio works. The helper tries RFCOMM discovery first, then public
browsing if needed. It looks up the channel by service UUID on each connection.

On Galaxy Buds4, check for `2e73a4ad-332d-41fc-90e2-16bef06523f2`. The
earbuds can advertise a separate generic serial port. A hardware test with
BlueZ 5.88 verified both battery readings and an Off → ANC → Off round trip
with a fresh status read after each change.

## Adding a module

Package a root-owned regular file such as
`/usr/share/uflinux/bluetooth/example.json` with mode 0644 and an executable
`/usr/libexec/uflinux-bluetooth/example` with mode 0755. Neither file may be
a symlink or writable by group or others. Only install trusted packages.
Helpers run as the user, with that user's access to the session. Process
isolation protects desktop stability and does not sandbox a malicious package.

```json
[
  {
    "version": 1,
    "helper": "example",
    "profile": "example-pro",
    "names": ["Example Pro"],
    "uuids": ["12345678-0000-1000-8000-00805f9b34fb"]
  }
]
```

The registry loads on the first connected device and unloads after the last
disconnect. Files are limited to 256 KiB. Match the BlueZ **Name**, never the
editable Alias. External version 1 helpers retain case-insensitive exact names
and a space or hyphen followed by a 4, 6 or 8 digit hexadecimal suffix. If
`uuids` is nonempty, BlueZ must report at least one of those services.

The built-in `devices` helper supports two optional fields.

* `aliases` lists alternate **model names** used by the same device, such as
  `M4AEBT Black` for Momentum 4 Wireless. Include the complete model name.
  Do not list a brand name or a generic product family.
* `live_check` defaults to false. Enable it when the helper can verify the
  service and response independently of the cached UUID list. The daemon
  then allows an identified model to run one bounded probe even if the cached
  list is incomplete. This field cannot relax checks for external helpers.

For built-ins, [identification](../settings/daemon/src/bluetooth/modules/identify.rs)
normalizes spacing, dash variants, case and hexadecimal suffixes such as
`(A123)`. It recognizes owner syntax such as `Alex’s AirPods Pro` and
`Zařízení Buds4 uživatele Alex`. Model-specific rules handle Redmi Watch 3
identifiers and Stadia controllers. The generic name `Wireless Controller`
requires a Sony vendor ID in the BlueZ Modalias.

A verified Samsung model UUID takes precedence, followed by exact models,
documented alternatives and personalized names. A matching cached service
breaks ties at the same rank. Equally strong candidates for different
modules leave controls hidden. The daemon rechecks the choice when BlueZ
updates the name, service list, Modalias or resolution state. Disconnecting
or losing the selected profile cancels its helper and invalidates late replies.
A failed manual refresh keeps the last confirmed controls for that connection.

The Samsung request includes an optional `legacy_buds` boolean. Only the
original Galaxy Buds Pro use the generic serial port. A missing hint from an
older caller keeps the vendor-first lookup. Newer models require the Samsung
service. For any new profile, confirm the service, address, protocol and reply
before exposing writable controls.

The [runner](../settings/daemon/src/bluetooth/modules.rs) invokes the helper
without arguments. Read one UTF-8 JSON object from standard input until EOF.
The initial probe, manual refresh and visible device detail refresh use
the same request. A user operation can cancel a periodic probe. The helper
must leave the device unchanged on a probe.

```json
{"v":1,"op":"probe","profile":"example-pro","address":"11:22:33:44:55:66","source":"00:11:22:33:44:55","device":"/org/bluez/hci0/dev_11_22_33_44_55_66"}
```

Return the complete current set of controls as a JSON array on standard output
and exit successfully. Keep diagnostics on standard error and omit sensitive
data. An empty array indicates that no controls were discovered.
On failure, exit nonzero. Optionally write a single JSON string on standard
output with a code from [BluetoothControlError](../settings/core/src/model.rs),
such as `"missing-channel"`. Settings maps these codes to fixed descriptions.
Unknown error output and standard error stay out of the snapshot.

```json
[
  {"id":"noise","label":"Noise control","value":"ANC","choices":["Off","ANC","Ambient"],"quick":true},
  {"id":"left","label":"Left","value":"84%","style":{"kind":"battery","charging":true}},
  {"id":"level","label":"Ambient level","value":"2","choices":["0","1","2","3"],"style":{"kind":"slider","group":"Sound","order":1}}
]
```

The [shared control types](../settings/core/src/bluetooth.rs) define the
optional `style` object. The desktop and Settings render the same data with
[shared widgets](../settings/shared/pages/bluetooth.rs).

* Use `group` for the section title and `order` for placement. Keep controls
  in one section adjacent. The taskbar uses `quick` by default. Users may
  choose other interactive controls.
* For `kind: "battery"`, return an integer percentage with the percent sign
  and no choices. Use IDs `left`, `right` and `case` for the corresponding
  artwork. Omit missing components and unknown `charging` flags.
* Use `kind: "slider"` for ordered choices. Values sent back are always from
  that list. Optional `unit` follows the displayed value. For a read-only
  axis sample, use `kind: "meter"` with `range: [minimum, maximum, step]`.
* A confirmed Off/On pair uses a switch. Omit choices for a read-only value. A single choice is a button. Two or three short choices use linked buttons.
  Longer lists use a drop-down. Only mark compact controls as quick.
* A write has the same addressing fields, `"op":"set"`, `"id":"noise"` and
  `"value":"Ambient"`. The runner accepts only choices last returned by this
  connected device. Check the ID and value again, write, read back or validate
  the acknowledgement, then return the full updated array. Exit nonzero on
  failure. Do not retry an uncertain write automatically.
* IDs, helper and profile names contain 1–64 ASCII letters, digits, hyphens or
  underscores. Use unique IDs, at most 32 controls, 48 distinct choices per
  control, labels up to 80 bytes and values up to 256 bytes without control
  characters. Replies are limited to 32 KiB and operations to eight seconds.
  Only one operation runs per device. A disconnect cancels the helper and
  invalidates late replies. Avoid persistent children, polling and scans.
* Use `kind: "action"` for a menu of write-only operations. Return an empty
  current value and validate each command. Actions stay out of presets.
  The built-in activity reader reserves `activity` and `sensors` for presence
  hints. Never include personal readings in a probe, set or notify reply.
* Reserve `auth` for the built-in Huami handler. A paired watch can advertise
  `alerts` to opt into the notification UI. A user-approved `notify` operation
  supplies text in `value`. Return `[]` after delivery. Never log the payload.
* For a built-in model, add the registry row and dispatch in
  [devices/main.rs](../settings/daemon/src/bin/devices/main.rs).
  [Fairbuds](../settings/daemon/src/bin/devices/gatt.rs) demonstrates GATT
  subscription, write and readback. The [audio codecs](../settings/daemon/src/bin/devices/audio.rs)
  include a socket-pair test for an ANC command. Add positive and malformed
  response vectors for new protocols.

## Hardware limits

* Buds4 and Buds4 Pro require a matching model UUID for extended writes.
  Gesture changes preserve the other reported bits. **Find earbuds** is
  available only when both earbuds report idle outside the ear. The helper
  requests a short ring and sends stop. It never uses the override for
  ringing while worn. **Ear tip fit** requires the Pro model and both
  earbuds worn. The two results come from the earbuds. Spatial settings
  change device flags. UFLinux does not render head-tracked audio itself.
* Product IDs and verified status fields gate the additional Nothing and CMF
  controls. The helper verifies an updated value after writes. Unsupported
  options stay hidden. Bose controls also depend on replies to individual
  capability queries.
* SmartShift uses HID++ 0x2110 or 0x2111. Button editing uses 0x1B04
  and limits choices to the middle, back and forward buttons in compatible
  remapping groups. It never diverts keyboard events.
* Under **Linux joystick applications**, release the sticks before pressing
  **Center**. The helper rejects large offsets and adds a small dead zone.
  **Reset** uses the kernel-reported axis limits and flat region. These
  controls affect the matching joydev node for the current connection.
  Games using evdev or direct HID may bypass it. The South and East buttons
  can also be swapped. DualSense lighting and trigger feedback are write-only
  actions. **Release** turns resistance off. Games can override these settings.
* Device nodes must already be accessible to the logged-in user. No new
  privileged service, global device permission or persistent input hook is
  installed.

## Verification

Run the following from the repository root in an Alpine build environment.

```sh
python3 scripts/check.py
cd settings
cargo test --locked --workspace
uflinux-settingsctl bluetooth status
uflinux-settingsctl bluetooth scan
uflinux-settingsctl bluetooth refresh /org/bluez/hci0/dev_11_22_33_44_55_66
uflinux-settingsctl bluetooth set /org/bluez/hci0/dev_11_22_33_44_55_66 noise ANC
```

Substitute the connected path and choices from status. For isolated tests,
run [the fixture harness](../tests/bluetooth-smoke.sh) with installed binaries,
Python GObject bindings and a private D-Bus session. On hardware, also check
cold boot without an adapter, hotplug with the preference off and on, failed
pairing, reconnect after suspend, cancellation during a write, OBEX consent
and lock, and physical state after every mode change. Record model, firmware,
controller and outcome without keys, personal data or addresses.

## Protocol references

The Bluetooth clients use [BlueZ GATT](https://github.com/bluez/bluez/blob/master/doc/org.bluez.GattCharacteristic.rst),
[OBEX](https://github.com/bluez/bluez/blob/master/doc/org.bluez.obex.Agent.rst)
and the [Linux input interface](https://docs.kernel.org/input/ff.html).
Input report references include [SmartShift](https://github.com/PixlOne/logiops/blob/master/src/logid/backend/hidpp20/features/SmartShift.cpp),
[Solaar HID++ mappings](https://github.com/pwr-Solaar/Solaar/blob/master/lib/logitech_receiver/hidpp20.py),
[Linux joydev](https://github.com/torvalds/linux/blob/master/drivers/input/joydev.c)
and [dualsensectl](https://github.com/nowrep/dualsensectl/blob/main/main.c).
Sensor parsers use the GATT [heart rate](https://github.com/oesmith/gatt-xml/blob/master/org.bluetooth.characteristic.heart_rate_measurement.xml)
and [running speed and cadence](https://github.com/oesmith/gatt-xml/blob/master/org.bluetooth.characteristic.rsc_measurement.xml) layouts.
Audio packet layouts and test vectors draw on [PairFree](https://github.com/Omega-Destroyer/PairFree),
[OpenSCQ30](https://github.com/Oppzippy/OpenSCQ30) and
[JBLControl](https://github.com/ffrafat/JBLControl). Watch and accessory
protocol references include [Gadgetbridge](https://codeberg.org/Freeyourgadget/Gadgetbridge),
[WatchMate](https://github.com/azymohliad/watchmate) and
[LogiOps](https://github.com/PixlOne/logiops). The packaged helpers are Rust
implementations in this tree. These projects are not runtime dependencies.
