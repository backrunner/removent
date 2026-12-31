Removent 0.2.8 adds desktop support for the keyboard and game controls in the new iPhone and iPad client. Update both devices to use these features over a native Removent connection.

### Typing on a remote desktop

- A Mac host can report the focused field or insertion point so the mobile client can keep it visible above the keyboard. Only the focus state and location are sent.
- Open the keyboard with one tap, or turn on Automatic keyboard to follow focus. Keep input visible has a separate switch.

### Game mode

- Use a paired controller, on-screen controls, or both. Windows hosts can expose an Xbox 360 controller through an existing ViGEmBus installation. Linux hosts need read and write access to `/dev/uinput` and the game needs access to the new input device.
- The Linux host refreshes held triggers when a game opens the controller, including games using SDL2. Ending the session releases virtual input.
- Use keyboard mapping on macOS. On supported hosts, you can also view input from a controller connected to the computer while it continues to control the game locally.

### Installation

- **macOS** requires Apple silicon and macOS 26 or later. Download the signed and notarized DMG from this release.
- **Windows and Linux** use the portable x86_64 archives. Quit Removent before replacing the installation directory. The Windows build is unsigned. Linux requires glibc 2.39 or later and an X11 session for hosting. See the [desktop setup guide](https://github.com/backrunner/removent/blob/desktop-v0.2.8/docs/guides/windows-linux.md).

This desktop release leaves the standalone relay unchanged. Mobile builds are distributed separately.
