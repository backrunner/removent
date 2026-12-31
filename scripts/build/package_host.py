#!/usr/bin/env python3
"""Give the capture process its own stable app identity for macOS TCC."""
from pathlib import Path
import hashlib
import os
import plistlib
import shutil
import subprocess
import sys
import tarfile

app, executable, version, build = sys.argv[1:]
app = Path(app)
host = app / 'Contents/Helpers/RemoventHost.app'
(host / 'Contents/MacOS').mkdir(parents=True)
(host / 'Contents/Resources/zh-Hans.lproj').mkdir(parents=True)
shutil.copy2(executable, host / 'Contents/MacOS/removentd')
if archive := os.environ.get('REMOVENT_CUA_DRIVER_ARCHIVE'):
    expected = '3b0d65c38e43c7e9b57a6306973667b2d74483757fc9d6019b8bf6c0464693cd'
    with open(archive, 'rb') as source:
        if hashlib.file_digest(source, 'sha256').hexdigest() != expected:
            raise ValueError('Cua Driver archive does not match the pinned 0.70.5 SHA-256')
        source.seek(0)
        with tarfile.open(fileobj=source, mode='r:gz') as package:
            root = 'cua-driver-rs-0.70.5-darwin-arm64'
            for filename, target in [
                ('cua-driver', host / 'Contents/MacOS/cua-driver'),
                ('LICENSE', host / 'Contents/Resources/CuaDriver-LICENSE.txt'),
                ('THIRD_PARTY_NOTICES.md', host / 'Contents/Resources/CuaDriver-THIRD_PARTY_NOTICES.md'),
            ]:
                member = package.getmember(f'{root}/{filename}')
                if not member.isfile():
                    raise ValueError(f'Cua Driver archive member is not a regular file: {filename}')
                with package.extractfile(member) as content, target.open('wb') as output:
                    shutil.copyfileobj(content, output)
            driver = host / 'Contents/MacOS/cua-driver'
            thin = driver.with_suffix('.arm64')
            subprocess.run(['/usr/bin/lipo', '-thin', 'arm64', str(driver), '-output', str(thin)], check=True)
            thin.replace(driver)
            driver.chmod(0o755)
shutil.copy2('assets/branding/AppIcon.icns', host / 'Contents/Resources/AppIcon.icns')
(host / 'Contents/Info.plist').write_bytes(plistlib.dumps({
    'CFBundleIdentifier': 'com.alkinum.removent.host',
    'CFBundleExecutable': 'removentd',
    'CFBundleName': 'Removent Host',
    'CFBundleDisplayName': 'Removent Host',
    'CFBundlePackageType': 'APPL',
    'CFBundleVersion': build,
    'CFBundleShortVersionString': version,
    'CFBundleIconFile': 'AppIcon',
    'CFBundleDevelopmentRegion': 'en',
    'CFBundleLocalizations': ['en', 'zh-Hans'],
    'LSMinimumSystemVersion': '26.0',
    'LSUIElement': True,
    'GCSupportedGameControllers': [{'ProfileName': 'ExtendedGamepad'}],
    'NSScreenCaptureUsageDescription': 'Share your screen with devices you approve.',
    'NSAccessibilityUsageDescription': 'Let approved devices control this Mac.',
}))
(host / 'Contents/Resources/zh-Hans.lproj/InfoPlist.strings').write_text(
    '"CFBundleDisplayName" = "Removent 屏幕共享";\n'
    '"NSScreenCaptureUsageDescription" = "向你批准的设备共享本机屏幕。";\n'
    '"NSAccessibilityUsageDescription" = "允许你批准的设备控制本机。";\n')
# Preserve the CLI/desktop's adjacent-executable lookup. Service::plist
# canonicalizes this path, so launchd runs the actual helper-bundle executable.
(app / 'Contents/MacOS/removentd').symlink_to('../Helpers/RemoventHost.app/Contents/MacOS/removentd')
