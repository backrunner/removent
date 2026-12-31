#!/usr/bin/env python3
"""Release startup gate: real packaged GUI/host, disposable data, no TCC prompts."""
import argparse
import json
import os
from pathlib import Path
import plistlib
import re
import signal
import socket
import subprocess
import tempfile
import time


def health(data):
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as stream:
        stream.settimeout(2)
        stream.connect(str(data / 'run/removentd.sock'))
        stream.sendall(b'{"type":"update_health"}\n')
        with stream.makefile('rb') as reader:
            for _ in range(64):
                reply = json.loads(reader.readline(1024 * 1024))
                if reply.get('type') == 'update_health':
                    return reply
    raise AssertionError('Host did not return update health')


def verify_dock_policy(policy, roles):
    # AppKit is observable even when a hosted runner's Launch Services
    # session does not enumerate the process. Reject any foreground sample.
    samples = policy.split()
    assert len(samples) == 2 and set(samples) <= {'accessory', 'prohibited'}, (
        f'Expected Dock-free AppKit policies at first frame and exit, saw {samples}')
    assert roles <= {'UIElement', 'BackgroundOnly'}, f'Unexpected Launch Services roles: {roles}'
    print(f'AppKit policies {samples}, Launch Services roles {sorted(roles)}', flush=True)


def desktop_smoke(bundle, data, env):
    """Check AppKit at first frame and exit, plus any visible Launch Services roles."""
    log = data / 'desktop-output.log'
    with log.open('w') as output:
        desktop = subprocess.Popen([bundle / 'Contents/MacOS/removent', '--update-smoke'],
                                   env=env, stdout=output, stderr=output)
        try:
            deadline = time.monotonic() + 40
            roles = set()
            while desktop.poll() is None:
                assert time.monotonic() < deadline, 'Desktop startup probe timed out'
                info = subprocess.run(['/usr/bin/lsappinfo', 'info', '-only', 'ApplicationType',
                                       '-only', 'pid', str(desktop.pid)],
                                      capture_output=True, text=True, timeout=5)
                if match := re.search(r'type="([^"]+)"', info.stdout):
                    roles.add(match[1])
                time.sleep(0.25)
            assert desktop.returncode == 0, log.read_text()[-2000:]
            verify_dock_policy((data / 'run/update-smoke-policy').read_text(), roles)
        finally:
            if desktop.poll() is None:
                desktop.kill()
                desktop.wait()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--bundle', type=Path, default=Path('dist/Removent.app'))
    args = parser.parse_args()
    bundle = args.bundle.resolve()
    version = plistlib.loads((bundle / 'Contents/Info.plist').read_bytes())['RemoventReleaseVersion']
    with tempfile.TemporaryDirectory(prefix='rv-start-', dir='/tmp') as temporary:
        data = Path(temporary)
        (data / 'settings.toml').write_text('host_enabled = false\nupdate_check_enabled = false\nupdate_auto_install = false\n')
        env = dict(os.environ, REMOVENT_DATA_DIR=str(data))
        desktop_smoke(bundle, data, env)
        assert (data / 'run/update-smoke-ok').read_text().strip() == version
        print(f'PASS: packaged desktop {version} rendered a frame without a Dock icon, survived ten seconds, and exited cleanly', flush=True)
        with (data / 'host-output.log').open('w') as log:
            host = subprocess.Popen([bundle / 'Contents/MacOS/removentd'], env=env, stdout=log, stderr=log)
            try:
                deadline = time.monotonic() + 15
                while True:
                    assert host.poll() is None, 'Packaged host crashed on startup'
                    try:
                        reply = health(data)
                        break
                    except (OSError, ValueError):
                        assert time.monotonic() < deadline, 'Packaged host did not become responsive'
                        time.sleep(0.1)
                for _ in range(10):
                    reply = health(data)
                    assert reply['version'] == version and reply['pid'] == host.pid
                    assert reply['status']['running'] is False
                    assert host.poll() is None
                    time.sleep(1)
                host.send_signal(signal.SIGTERM)
                assert host.wait(timeout=10) == 0
                print(f'PASS: packaged host {version} answered real IPC for ten seconds and shut down cleanly', flush=True)
            finally:
                if host.poll() is None:
                    host.kill()
                    host.wait()
        result = subprocess.run([bundle / 'Contents/MacOS/removent-update', '--self-test'],
                                capture_output=True, text=True, timeout=10, check=True)
        assert version in result.stdout
        print('PASS: independent updater starts without the desktop or host', flush=True)


if __name__ == '__main__':
    main()
