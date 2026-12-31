# Removent Mobile

The iPhone and iPad app is a controller only. The Mac remains the controlled
host; the mobile app shares the Rust controller session engine with Removent
desktop and presents it through a small SwiftUI shell.

The controller supports native Removent/RVP, VNC / Apple Remote Desktop, and
RDP connection forms. Native sessions follow the desktop host authentication policy: system account (default), pairing code,
access password, authenticator OTP, or no authentication. System account authentication
uses the username and login password of the account running Removent on the Mac;
the controller first verifies the host certificate. System account and access password prompts
offer an opt-in Keychain switch. Credentials are saved only after a successful session and
reused automatically for the same local identity, verified host certificate and authentication
method. Edit a saved connection to update or remove them. Cancelling the form
discards the edits. If **Save changes on connect** is off, the app asks before
applying any separate Keychain edits. Unchanged credentials are left alone.
Failed authentication preserves the stored credentials and asks you to edit the connection.
OTP and pairing codes are never remembered. Native credentials stay separate from relay access
passwords, bookmarks and iCloud data. Policy and OTP setup live in
desktop Settings → Security; the mobile app prompts only for the required credential.
Desktop Security settings also choose whether paired controllers must pair each connection.
Enter a host-generated 12-digit connection code in the address field to connect by Bonjour on
LAN, or select the same relay and use that code instead of the room. No host fingerprint is
needed before invitation pairing. After success, **Remember this computer** saves the resolved
destination and verified fingerprint, never the temporary code.
Native sessions include mutual certificate
pinning, relay routing, adaptive video receive, touch/mouse and keyboard input,
text clipboard, optional Opus playback, saved connections in Keychain, Bonjour
discovery without subnet or port scans, one quick resume, and explicit foreground/background session state.

Search saved and nearby computers by name, address, port, protocol or relay address.
The list hides Bonjour devices that match a saved protocol, port and advertised
address or hostname. Removing a bookmark restores any still-advertised computer.
Tap a saved row to connect. Use its menu, a long press or a swipe to edit or
delete it. Otherwise identical RDP and VNC rows show the account so the user
can tell them apart. Usernames are excluded from search. The deletion prompt
identifies the selected account when needed and explains the effect on other
devices for an account linked to iCloud. If the connection changes while the
prompt is open, review it again before deleting.

The address field accepts a hostname, an IP address, `host:port`,
`[IPv6]:port` or a native `removent://` address. A bare IPv6 address uses the
separate port field. When an address includes its own port or an invitation
code, the form skips the separate port. Errors appear beside the affected field.
Adding an existing destination and account preserves the saved configuration and
password. Choose **Edit saved connection** to update them or **Connect once**
to use the new form for this session.

Requires iOS/iPadOS 26 or newer and Xcode 26 or newer (validated with Xcode 27).
Controls use native Liquid Glass directly. The connection forms support Dynamic
Type and iPad sheets. The floating keyboard controls use one glass surface with
44-point targets.
Session chrome caps text scaling at XXXL so controls stay above the landscape
keyboard; forms and sheets retain full Dynamic Type, and key labels fit their rows.
Connected sessions show the desktop behind floating controls, which fade after
four idle seconds. Tap the up chevron to hide them and the down chevron to
reveal them. The keyboard button stays beside the down chevron so one tap
opens the keyboard even when the other controls are hidden. The ellipsis
opens **Session actions**. Controls stay visible while typing or using an action.

Choose the input mode and open **Touch gestures** in Settings or Session
actions. Both orientations initially fit the entire desktop. Pinch to zoom, or
choose **Fit to screen** in Session actions to reset. In Direct touch, tap a
target or slide one finger to pan the zoomed picture. In Trackpad, slide to
move the pointer and tap anywhere to click at its position. Three fingers pan
the zoomed picture in either mode. A two-finger tap right-clicks, a two-finger
swipe scrolls the computer, and a long press followed by movement drags.
Native touch on a supported mobile host sends touchscreen contacts.

On iOS, turn on **Session actions → Game mode** to play using a connected
extended gamepad, the on-screen controls, or both. Game mode starts off for
each session. Tap the gamepad icon to hide the controls while keeping the
physical controller active. The keyboard button temporarily switches to
typing, and the close button exits game mode. Automatic keyboard opening
pauses while playing. The layout and opacity settings persist on this device.

- **Gamepad** sends one controller to a compatible Removent computer. It
  preserves both sticks, analog triggers, directional pad and 10 buttons.
  Windows uses an existing ViGEmBus installation to expose an Xbox 360
  controller. Linux uses the kernel's uinput driver. The host service needs
  read/write access to `/dev/uinput` and the game needs access to the resulting
  input device. Removent does not install drivers or change device permissions.
  An attachment failure stops controller output until you select another mode.
  Linux refreshes held triggers when a game opens the controller so SDL2
  can pick up the current pressure without another press.
- **Keyboard mapping** is available on keyboard-capable connections including
  macOS, older hosts, VNC and RDP. The left stick sends WASD. The right stick and
  directional pad share the arrow keys. A, B, X and Y send Space, Esc, E and F.
  The remaining controls show their assigned keys. This mode has no analog
  output or independent second player.
- **Show computer controller input** subscribes to one local physical pad on
  supported Removent hosts. **Receive only** disables outgoing controls.
  The computer continues to receive its own hardware input directly. The
  host reads Game Controller on macOS, XInput on Windows or readable evdev
  devices on Linux. Cyan shows the received state. The iOS app also drives
  an app-local [virtual controller](https://developer.apple.com/documentation/gamecontroller/gcvirtualcontroller)
  for the two sticks, face buttons, shoulders and triggers. The D-pad,
  stick clicks and menu buttons remain visible on the custom overlay. Other
  iOS apps do not receive input. No remote state feeds back to the computer.

**Automatic keyboard** is off by default. Turn it on in **Settings → Remote
session** or **Session actions → Control** to show the keyboard when a text
field gains focus and hide it on blur. This preference applies to supported
connections on this device. A keyboard opened manually stays open until
dismissed. After a manual dismissal, tap a field or press Tab or Shift-Tab
to resume automatic opening. Losing focus also clears the dismissal.

**Keep input visible** is on by default in the same two menus. This setting
works independently of automatic opening. Turn it off to keep the picture
stationary when the keyboard opens. Both settings persist on this device.

Updated Removent hosts on macOS can report the focused field or insertion
rectangle using Accessibility. In an active session the controller requests
this when automatic mode is on, or when the keyboard is open with **Keep
input visible** enabled. Turning both options off stops focus queries. The
notification contains geometry and focus state only. Some apps do not expose
editable fields. VNC, RDP and hosts without focus reporting use manual opening.

With **Keep input visible** on, the picture avoids the keyboard and shortcut
row. It follows focus changes, including Tab and Shift-Tab, and uses the
last click or native tap when
field geometry is unavailable. With no target, the fitted desktop stays
entirely visible and a manually zoomed view keeps its center. Pan even at
fitted scale while typing. Closing the keyboard restores the previous view
center. The viewport updates during rotation and window resizing.
The session uses the system keyboard. Ordinary characters go directly to the
computer, and input methods such as Pinyin forward text when it is committed.
Hardware keyboards use US key positions and retain remote
shortcuts, arrows and other special keys. Connection credentials and the
clipboard editor keep their normal system keyboards.
See the [full-screen and direct-input validation](../../docs/validation/mobile-session-2026-10-02.md)
for simulator evidence and remaining device checks.
Editing a saved connection keeps its Keychain password unless explicitly
replaced. Changing the computer or account requires entering the password again.
After a failed connection, choose **Reconnect** to retry or **Edit connection**
to correct the destination. Editing a temporary attempt keeps saving off and
clears passwords and temporary codes. A saved connection opens its own record
even if another computer has the same name. Known network and VNC errors have
recovery advice and expandable technical details.

Regenerate the Xcode project after changing `project.yml` or adding Swift files.

```sh
xcodegen generate --spec apps/mobile/project.yml
```

Build the Rust static library for a simulator or a device:

```sh
scripts/build/build_mobile.sh --platform iphonesimulator --configuration Debug
scripts/build/build_mobile.sh --platform iphoneos --configuration Release
```

Then open `apps/mobile/RemoventMobile.xcodeproj` in Xcode. The Rust library is
generated into `apps/mobile/Libraries/` and is intentionally ignored by Git; a
clean checkout rebuilds it through the Xcode pre-build script.

The synthetic loopback host used by the RVP UI test is opt-in.

```sh
cargo run -p removent-host --example mobile_fixture
python3 scripts/fixtures/mobile_vnc_fixture.py
xcodebuild -project apps/mobile/RemoventMobile.xcodeproj -scheme RemoventMobile \
  -destination 'platform=iOS Simulator,name=Removent-Mobile-Review' \
  -parallel-testing-enabled NO -collect-test-diagnostics never test
```

Run each fixture in a separate terminal. RVP and VNC listen on loopback by
default. The RVP test checks decoded frames, touch, software keyboard input and
reconnection after backgrounding. VNC uses raw RFB frames and records input
without controlling the computer. Set `REMOVENT_FIXTURE_INVITATION=loopback`
for the one-time code test with local-only Bonjour registration. The separate
`REMOVENT_FIXTURE_INVITATION=1` mode advertises over the LAN and listens on
IPv4 interfaces.

For the game mode and focus tests, run a desktop fixture with synthetic
controller and text input events. No physical HID device is created.

```sh
REMOVENT_FIXTURE_AUTH=none REMOVENT_FIXTURE_GAMEPAD=1 REMOVENT_FIXTURE_TEXT_FOCUS=1 \
  cargo run --locked -p removent-host --example mobile_fixture
```

To check native controller output, run the matching test on an isolated host
with games closed. It connects a temporary device, presses buttons, moves
sticks and triggers, checks the OS-reported state, then disconnects. Linux
requires read/write access to `/dev/uinput` and read access to the created
event device. Windows requires ViGEmBus and a free XInput slot.

```sh
# Linux
cargo test --locked -p removent-host --lib gamepad::linux::tests::uinput_roundtrip -- --ignored --exact
# Windows
cargo test --locked -p removent-host --lib gamepad::windows::tests::vigem_xinput_roundtrip -- --ignored --exact
```

For `testRDPVideoAndInput`, start the one-shot loopback RDP server immediately
before running that test. It serves synthetic frames, uses an ephemeral
self-signed certificate, and checks that the client sends Esc. It stops after
one session or three minutes.

```sh
cargo test --locked -p removent-client --test rdp_interop -- mobile_rdp_fixture --ignored --exact --nocapture
```

Set `REMOVENT_FIXTURE_MOBILE_HOST=1` and `REMOVENT_FIXTURE_AUTH=otp` to run
`testUnattendedAuthenticationVideoAndInput` with native multi-touch. The fixture
records touch coordinates, contact counts and system actions.

For `testAutomaticKeyboardFollowsRemoteFocus`, run the loopback host with
`REMOVENT_FIXTURE_AUTH=none REMOVENT_FIXTURE_TEXT_FOCUS=1`. It simulates
two editable fields with click, Tab and blur events without reading the Mac's UI.
The test checks all four combinations of the two settings. The fixture counts
focus queries to verify that disabling both options stops polling.

The suite also captures portrait, landscape, Chinese, and maximum Dynamic Type
layouts. Repeat on an iPad simulator with dark appearance for tablet coverage.
See the [iOS interaction review](../../docs/validation/mobile-ui-2026-12-28.md)
for test coverage, local fixtures and remaining device checks.

The app requests Local Network access for Bonjour discovery and uses the mobile
Keychain access group declared in `RemoventMobile.entitlements`. It does not
store passwords in `connections.json`.

Saved connections can sync with the macOS app through the same user's private
CloudKit database after both builds are provisioned for
`iCloud.com.alkinum.removent`. Enable Settings → iCloud → Sync saved connections.
Passwords and pairing remain local. Imported connections that require credentials
open their form for review. Sync status and recovery instructions appear separately.
If one side of a conflict is a deletion, the app identifies the affected copy and
asks for confirmation. A choice applies only to the two versions displayed.
Builds without CloudKit provisioning keep local connections available and hide
the ineffective **Sync now** action. Setup, conflict handling and remaining live
acceptance are documented in [`docs/architecture/cloudkit-sync-design.md`](../../docs/architecture/cloudkit-sync-design.md).

The Rust build script currently produces arm64 libraries for physical devices and
Apple Silicon simulators. The Xcode project declares that supported architecture.

The synthetic RVP fixture also accepts `REMOVENT_FIXTURE_AUTH=password|otp|none`.
Password is `fixture-password`; OTP setup secret is `GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ`
(TOTP, SHA-1, 6 digits, 30 seconds). These are synthetic loopback-only test credentials.

Relay setup uses the relay address and optional SNI (empty uses the address
hostname). The form does not expose certificate fingerprint fields. **Relay access
password** is optional and supplied by the relay administrator when access is
restricted. The first connection asks the user to trust the computer, and an
unknown QUIC relay is confirmed separately before any relay access password is
sent. Cancelling stops the connection. Successful connections remember the exact
certificate locally; subsequent connections check it and reject changes.
Certificate verification exceptions remain local when connections sync.
