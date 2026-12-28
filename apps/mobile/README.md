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
reveal them. The ellipsis opens **Session actions**. Controls stay visible
while typing or using an action.

Choose the input mode and open **Touch gestures** in Settings or Session
actions. Both orientations initially fit the entire desktop. Pinch to zoom, or
choose **Fit to screen** in Session actions to reset. In Direct touch, tap a
target or slide one finger to pan the zoomed picture. In Trackpad, slide to
move the pointer and tap anywhere to click at its position. Three fingers pan
the zoomed picture in either mode. A two-finger tap right-clicks, a two-finger
swipe scrolls the computer, and a long press followed by movement drags.

Opening the keyboard keeps the current picture scale and brings the last clicked point into the space above the shortcut row. When no field has been clicked, the fitted desktop stays entirely visible so an already-focused field can be found. A manually zoomed view keeps its center. The desktop can still be panned at its fitted scale while typing. Closing the keyboard restores the previous view center. The viewport updates with the current window size, including during rotation or folding.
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
