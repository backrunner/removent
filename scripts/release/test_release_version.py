import unittest

from package_relay import asset_name
from release_version import parse_platform_tag, release_metadata


class ReleaseVersionTests(unittest.TestCase):
    def test_stable_and_beta_keep_full_semver_with_numeric_apple_versions(self):
        stable = release_metadata("0.1.3", "19")
        beta = release_metadata("0.1.3-beta.2", "20")
        self.assertEqual(stable["channel"], "stable")
        self.assertEqual(beta, {
            "version": "0.1.3-beta.2", "base": "0.1.3", "build": "20",
            "tag": "v0.1.3-beta.2", "channel": "beta",
        })
        self.assertEqual(asset_name(beta["tag"], "macos-universal"),
                         "removent-relay-v0.1.3-beta.2-macos-universal.tar.gz")

    def test_platform_tags_distinguish_clients_and_latest_promotion(self):
        full = parse_platform_tag("v0.2.0")
        self.assertEqual((full["platform"], full["version"], full["is_latest"]), ("all", "0.2.0", True))

        desktop = parse_platform_tag("desktop-v0.2.1")
        self.assertEqual((desktop["platform"], desktop["version"], desktop["semver_tag"], desktop["is_latest"]),
                         ("desktop", "0.2.1", "v0.2.1", False))

        android = parse_platform_tag("android-v0.2.0-beta.1")
        self.assertEqual((android["platform"], android["channel"], android["is_latest"]),
                         ("android", "beta", False))

        relay = parse_platform_tag("relay-v0.2.0")
        self.assertEqual((relay["platform"], relay["version"], relay["is_latest"]), ("relay", "0.2.0", False))

        ios = parse_platform_tag("ios-v0.2.0")
        self.assertEqual((ios["platform"], ios["version"], ios["is_latest"]), ("ios", "0.2.0", False))

        for bad in ("web-v0.2.0", "android-0.2.0", "android/v0.2.0", "v0.2"):
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                parse_platform_tag(bad)

    def test_ambiguous_versions_and_invalid_apple_builds_are_rejected(self):
        for version in ("01.1.3", "0.1", "v0.1.3", "0.1.3-beta", "0.1.3-beta.0",
                        "0.1.3-beta.01", "0.1.3-preview.1", "0.1.3+build", "0.1.3;false"):
            with self.subTest(version=version), self.assertRaises(ValueError):
                release_metadata(version)
        for build in ("0", "01", "-1", "10000", "1beta"):
            with self.subTest(build=build), self.assertRaises(ValueError):
                release_metadata("0.1.3-beta.1", build)


if __name__ == "__main__":
    unittest.main()
