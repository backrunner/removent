Removent 0.2.7 improves how native desktop sessions handle sudden bandwidth changes and packet loss.

### Video and input

- When bandwidth falls sharply, the host can use acknowledgements, queueing delay and loss together to reduce video traffic sooner. After congestion, fresh measurements guide the return to higher quality.
- Video frames are paced to limit buffering. The viewer gives reordered packets time to arrive and can request missing pieces on short round trips when a repair can still arrive in time.
- On long or lossy QUIC connections, the viewer can send a small extra copy of key and mouse button events. The host checks the order and discards duplicates. Reliable delivery remains enabled.

Update both ends for the new feedback, repair and input features. Older peers retain the existing transport. Video quality and control response can still vary on severely congested links.

### Installation

- **macOS** requires Apple silicon and macOS 26 or later. Download the signed and notarized DMG from this release.
- **Windows and Linux** use the portable x86_64 archives. Quit Removent before replacing the installation directory. The Windows build is unsigned. Linux requires glibc 2.39 or later and an X11 session for hosting. See the [desktop setup guide](https://github.com/backrunner/removent/blob/desktop-v0.2.7/docs/guides/windows-linux.md).

This desktop release leaves the standalone relay unchanged. Mobile builds are distributed separately.
