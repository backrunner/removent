#!/usr/bin/env python3
"""Check a local Xcode App Store export and print its non-secret release evidence."""
import argparse
import hashlib
import json
import plistlib
import subprocess
import tempfile
from datetime import UTC, datetime
from pathlib import Path

from ios_store_materials import MOBILE, PUBLIC, require


def sha256(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def output(*args):
    return subprocess.check_output(args, stderr=subprocess.PIPE)


def verify(export):
    meta = json.loads((PUBLIC / "metadata.json").read_text())
    options = plistlib.loads((export / "ExportOptions.plist").read_bytes())
    expected = plistlib.loads((MOBILE / "ExportOptionsAppStore.plist").read_bytes())
    for key in ("method", "destination", "teamID", "signingStyle", "iCloudContainerEnvironment",
                "testFlightInternalTestingOnly", "manageAppVersionAndBuildNumber"):
        require(options.get(key) == expected[key], f"Unexpected export option {key}")

    ipa = export / "RemoventMobile.ipa"
    summary, = plistlib.loads((export / "DistributionSummary.plist").read_bytes())[ipa.name]
    team = expected["teamID"]
    app_id = team + "." + meta["bundle_id"]
    with tempfile.TemporaryDirectory() as location:
        staging = Path(location)
        output("ditto", "-x", "-k", ipa, staging)
        app, = (staging / "Payload").glob("*.app")
        output("codesign", "--verify", "--all-architectures", "--deep", "--strict", app)
        detail = subprocess.run(["codesign", "-dvvv", app], check=True, capture_output=True).stderr
        require(b"Authority=Apple Distribution:" in detail, "Expected an Apple Distribution signature")
        signed = plistlib.loads(output("codesign", "-d", "--entitlements", ":-", app))
        profile = plistlib.loads(output("security", "cms", "-D", "-i", app / "embedded.mobileprovision"))
        output("codesign", "-d", "--extract-certificates=" + str(staging / "cert"), app)
        require((staging / "cert0").read_bytes() in profile["DeveloperCertificates"], "Signing certificate is outside the embedded profile")
        require("ProvisionedDevices" not in profile and not profile.get("ProvisionsAllDevices"), "Device-limited or enterprise profile")
        require(profile["TeamIdentifier"] == [team], "Unexpected provisioning team")
        expires = profile["ExpirationDate"].replace(tzinfo=UTC)
        require(expires > datetime.now(UTC), "Expired provisioning profile")
        common = {"application-identifier": app_id, "get-task-allow": False,
                  "aps-environment": "production", "beta-reports-active": True}
        for key, value in common.items():
            require(signed.get(key) == value and profile["Entitlements"].get(key) == value, f"Unexpected entitlement {key}")
        container = "iCloud.com.alkinum.removent"
        require(signed.get("com.apple.developer.team-identifier") == team, "Unexpected signing team")
        require(signed.get("com.apple.developer.icloud-services") == ["CloudKit"], "Unexpected iCloud services")
        require(signed.get("com.apple.developer.icloud-container-identifiers") == [container], "Incorrect iCloud container")
        require(container in profile["Entitlements"]["com.apple.developer.icloud-container-identifiers"], "Profile lacks the app container")
        require(signed.get("com.apple.developer.icloud-container-environment") == "Production", "Incorrect CloudKit environment")
        require(signed.get("keychain-access-groups") == [app_id], "Incorrect Keychain group")

        info = plistlib.loads((app / "Info.plist").read_bytes())
        for key, field in [("CFBundleIdentifier", "bundle_id"), ("CFBundleShortVersionString", "version"),
                           ("CFBundleVersion", "build"), ("MinimumOSVersion", "minimum_os")]:
            require(info[key] == meta[field], f"Unexpected bundle value for {key}")
        require(info["UIDeviceFamily"] == [1, 2], "Expected iPhone and iPad support")
        require(info["RemoventCloudKitEnvironment"] == "Production", "App runtime expects a different CloudKit environment")
        binary = app / info["CFBundleExecutable"]
        archs = output("lipo", "-archs", binary).decode().split()
        require(archs == ["arm64"], "Expected an arm64 device executable")
        resources = {name: sha256(app / name) for name in ("PrivacyInfo.xcprivacy", "ThirdPartyNotices.txt")}
        for name, digest in resources.items():
            require(digest == sha256(MOBILE / "Resources" / name), f"Export contains stale {name}")
    return {
        "file": ipa.name, "sha256": sha256(ipa), "size_bytes": ipa.stat().st_size,
        "bundle_id": info["CFBundleIdentifier"], "version": meta["version"], "build": meta["build"],
        "minimum_os": info["MinimumOSVersion"], "sdk": info["DTSDKName"], "architectures": archs,
        "export_method": options["method"], "certificate": summary["certificate"]["type"],
        "team": team, "profile_name": profile["Name"], "profile_expires": expires.isoformat(),
        "codesign_verified": True, "signer_in_profile": True, "device_families": info["UIDeviceFamily"],
        "entitlements": signed, "resources": resources,
    }


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("export_directory", type=Path)
    args = parser.parse_args()
    try:
        print(json.dumps(verify(args.export_directory), indent=2))
    except (OSError, KeyError, ValueError, subprocess.CalledProcessError) as error:
        parser.exit(1, f"iOS export verification failed: {error}\n")
