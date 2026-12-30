"""Exercise the real asset list on the macOS system Bash without network access."""
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest


class PublishReleaseTests(unittest.TestCase):
    def publish(self, include_relay):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            script = root / "scripts/release/publish_release.sh"
            script.parent.mkdir(parents=True)
            shutil.copyfile(Path(__file__).with_name(script.name), script)
            env_script = root / "scripts/build/macos_env.sh"
            env_script.parent.mkdir()
            # The script sources this before any git, Python or gh invocation.
            env_script.write_text("""\
git() {
    case "$1" in
        status) ;;
        rev-parse|ls-remote) echo release-sha ;;
        *) return 1 ;;
    esac
}
python3() {
    case "$1" in
        */release_meta.py) if [ "$2" = version ]; then echo 0.2.7; else echo stable; fi ;;
        */verify_release.py|*/verify_portable.py|*/package_relay.py|*/gen_relay_updates.py) ;;
        *) return 1 ;;
    esac
}
gh() { printf '%s\\n' "$@"; }
""")
            tag = "v0.2.7" if include_relay else "desktop-v0.2.7"
            env = {"PATH": os.defpath, "HOME": directory, "RELEASE_TAG": tag,
                   "RELEASE_INCLUDE_RELAY": str(int(include_relay))}
            return subprocess.check_output(["/bin/bash", str(script)], env=env, text=True).splitlines()

    def test_desktop_and_full_releases(self):
        desktop = self.publish(False)
        full = self.publish(True)
        self.assertIn("--latest=false", desktop)
        self.assertIn("--latest", full)
        files = [arg for arg in desktop if arg.startswith("dist/")]
        self.assertEqual(len(set(files)), 8)
        self.assertNotIn("", desktop)
        self.assertFalse(any(path.startswith("dist/relay/") for path in files))
        self.assertTrue(set(files).issubset(full))
        self.assertEqual(len({arg for arg in full if arg.startswith("dist/relay/")}), 9)


if __name__ == "__main__":
    unittest.main()
