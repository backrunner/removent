#!/usr/bin/env python3
"""Validate public iOS templates and assemble an ignored, private review package."""
import argparse
import hashlib
import json
import os
import plistlib
import re
import shutil
import struct
import subprocess
import tempfile
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
PUBLIC = ROOT / "docs/app-store/ios"
MOBILE = ROOT / "apps/mobile"
INFO = plistlib.loads((MOBILE / "Info.plist").read_bytes())
OUTPUT = ROOT / "dist/app-store-ios" / f"{INFO['CFBundleShortVersionString']}-{INFO['CFBundleVersion']}"
KINDS = {"connections", "connection-form", "remote-screen", "landscape-keyboard", "settings"}
LOCALES = {"en-US", "zh-Hans"}
PORTRAIT_SIZES = {"iPhone": (1206, 2622), "iPhone-large": (1320, 2868), "iPad": (2064, 2752)}
IDENTITY_FIELDS = ("version", "build", "bundle_id")
PUBLIC_DOCUMENTS = (
    "README.md", "compliance.md", "dependency-licenses.json", "license-notice-audit.json",
    "metadata.json", "review-guide.zh-CN.md", "review-notes.en.txt",
)
LOCALIZED_COPY = ("description.txt", "testflight-description.txt", "what-to-test.txt")


def require(condition, message):
    if not condition:
        raise ValueError(message)


def png_size(path):
    data = path.read_bytes()[:24]
    require(data[:8] == bytes([137, 80, 78, 71, 13, 10, 26, 10]), "Screenshot is not PNG")
    return struct.unpack(">II", data[16:24])


def load_private(path):
    require(path.is_file(), "Private review configuration is missing")
    result = subprocess.run(["git", "check-ignore", "--quiet", str(path)], cwd=ROOT)
    require(result.returncode == 0, "Private configuration must be Git ignored")
    require(path.stat().st_mode & 0o077 == 0, "Private configuration must use mode 0600")
    data = json.loads(path.read_text())
    contact = data.get("review_contact", {})
    require(all(isinstance(contact.get(k), str) and contact[k].strip() for k in ["first_name", "last_name", "email", "phone"]), "Private review contact is incomplete")
    require(re.fullmatch(r"[^\s@]+@[^\s@]+[.][^\s@]+", contact["email"]), "Private review email is invalid")
    require(re.match(r"^\+[1-9]\d", contact["phone"]), "Review phone needs an international country code")
    return data


def verify_public(private=None):
    meta = json.loads((PUBLIC / "metadata.json").read_text())
    require((meta["version"], meta["build"]) == (INFO["CFBundleShortVersionString"], INFO["CFBundleVersion"]), "Materials version differs from the app")
    require(meta["operator"] == "Alkinum" and meta["copyright"] == "2026 Alkinum", "Public operator must be Alkinum")
    require(set(meta["localizations"]) == LOCALES, "Both store localizations are required")
    for locale, fields in meta["localizations"].items():
        for key, maximum in [("name", 30), ("subtitle", 30), ("promotional_text", 170)]:
            require(0 < len(fields[key]) <= maximum, "Store field exceeds its limit: " + locale + "/" + key)
        require(0 < len(fields["keywords"].encode("utf-8")) <= 100, locale + " keywords must fit in 100 UTF-8 bytes")
        for name in LOCALIZED_COPY:
            require(0 < len((PUBLIC / locale / name).read_text().strip()) <= 4000, "Check " + locale + "/" + name)
        for key in ["support_url", "privacy_url", "marketing_url"]:
            require(fields[key].startswith("https://removent.pwp.sh/"), "Unexpected public URL")
    notes = (PUBLIC / "review-notes.en.txt").read_text()
    require(notes.startswith(f"Removent {meta['version']} ({meta['build']}), {meta['bundle_id']}\n"), "Reviewer notes differ from the candidate")
    require(len(notes.encode("utf-8")) <= 4000, "Review notes exceed 4000 UTF-8 bytes")
    inventory = json.loads((PUBLIC / "dependency-licenses.json").read_text())
    require(inventory["cargo_lock_sha256"] == hashlib.sha256((ROOT / "Cargo.lock").read_bytes()).hexdigest(), "Refresh the iOS dependency inventory")
    audit = json.loads((PUBLIC / "license-notice-audit.json").read_text())
    require(audit["bundled_notices_sha256"] == hashlib.sha256((MOBILE / "Resources/ThirdPartyNotices.txt").read_bytes()).hexdigest(), "Refresh the bundled notice audit")
    files = subprocess.check_output(["git", "ls-files", "--cached", "--others", "--exclude-standard", "docs/app-store/ios", "apps/mobile", "apps/website", "scripts/release/ios_store_materials.py"], cwd=ROOT, text=True).splitlines()
    secrets = []
    if private:
        contact = private["review_contact"]
        secrets = [contact[k] for k in ["first_name", "phone", "email"]]
    for name in files:
        file = ROOT / name
        if not file.is_file() or file.suffix.lower() in {".png", ".jpg", ".woff2", ".ico"}:
            continue
        text = file.read_text(errors="replace")
        require(not any(value and value.lower() in text.lower() for value in secrets), "Private review data in a public file: " + name)
    manifest = plistlib.loads((ROOT / "apps/mobile/Resources/PrivacyInfo.xcprivacy").read_bytes())
    require(manifest.get("NSPrivacyTracking") is False, "Unexpected tracking declaration")
    return meta


def verify_visuals():
    path = OUTPUT / "screenshot-manifest.json"
    require(path.is_file(), "Screenshot manifest is missing")
    manifest = json.loads(path.read_text())
    meta = json.loads((PUBLIC / "metadata.json").read_text())
    require((manifest.get("version"), manifest.get("build"), manifest.get("bundle_id")) == (meta["version"], meta["build"], meta["bundle_id"]), "Visual provenance differs from the app")
    for name, digest in manifest.get("source_file_hashes", {}).items():
        source = Path(name)
        require(not source.is_absolute() and ".." not in source.parts, "Unsafe source provenance path")
        require(hashlib.sha256((ROOT / source).read_bytes()).hexdigest() == digest, "App source changed since capture: " + name)
    seen = set()
    for item in manifest["screenshots"]:
        relative = Path(item["file"])
        require(not relative.is_absolute() and ".." not in relative.parts, "Unsafe screenshot path")
        file = OUTPUT / relative
        dimensions = png_size(file)
        require(item["device"] in PORTRAIT_SIZES, "Unknown screenshot device")
        require(item["locale"] in LOCALES and item["kind"] in KINDS, "Unknown screenshot classification")
        require(relative == Path("screenshots", item["locale"], item["device"], item["kind"] + ".png"), "Screenshot file does not match its classification")
        expected = PORTRAIT_SIZES[item["device"]]
        if item["kind"] == "landscape-keyboard" or (item["kind"] == "remote-screen" and dimensions[0] > dimensions[1]):
            expected = tuple(reversed(expected))
        require(dimensions == expected, "Screenshot has the wrong size: " + item["file"])
        require(hashlib.sha256(file.read_bytes()).hexdigest() == item["sha256"], "Screenshot hash changed")
        classification = (item["locale"], item["device"], item["kind"])
        require(classification not in seen, "Duplicate screenshot classification")
        seen.add(classification)
    devices = {"iPhone", "iPad"}
    if any(device == "iPhone-large" for _, device, _ in seen):
        devices.add("iPhone-large")
    require(seen == {(l, d, k) for l in LOCALES for d in devices for k in KINDS}, "Incomplete screenshot set")
    require(manifest.get("source_file_hashes"), "Missing capture source hashes")
    video = OUTPUT / "review-demo.mp4"
    require(video.is_file() and video.stat().st_size > 0, "Review demonstration video is missing")
    require(hashlib.sha256(video.read_bytes()).hexdigest() == manifest["video"]["sha256"], "Review video hash changed")
    return manifest


def verify_evidence(meta):
    visuals = verify_visuals()
    readiness = json.loads((OUTPUT / "readiness.json").read_text())
    require(all(readiness.get(key) == meta[key] for key in IDENTITY_FIELDS), "Readiness evidence differs from the candidate")
    if "signed_distribution" in readiness:
        signed = json.loads((OUTPUT / "distribution/signed-export.json").read_text())
        require(signed == readiness["signed_distribution"], "Refresh the signed export evidence")
        require(all(signed.get(key) == meta[key] for key in IDENTITY_FIELDS), "Signed export is for another candidate")
        ipa = OUTPUT / "distribution/app-store/RemoventMobile.ipa"
        require(signed.get("codesign_verified") and signed.get("sha256") == hashlib.sha256(ipa.read_bytes()).hexdigest(),
                "Signed IPA has changed since verification")
    for name in ["public-url-checks.json", "visual-privacy-check.json"]:
        require((OUTPUT / name).is_file(), "Missing evidence: " + name)
    return visuals


def package(private_path):
    private = load_private(private_path)
    meta = verify_public(private)
    visuals = verify_evidence(meta)
    # Fresh staging prevents files from an earlier contact/package being retained.
    with tempfile.TemporaryDirectory(prefix="private-package-", dir=OUTPUT) as temporary:
        assemble(Path(temporary), private, meta, visuals)


def copy_public_templates(materials):
    materials.mkdir()
    for name in PUBLIC_DOCUMENTS:
        shutil.copy2(PUBLIC / name, materials / name)
    for locale in LOCALES:
        target = materials / locale
        target.mkdir()
        for name in LOCALIZED_COPY:
            shutil.copy2(PUBLIC / locale / name, target / name)


def assemble(staging, private, meta, visuals):
    materials = staging / "materials"
    copy_public_templates(materials)
    for name in ["screenshot-manifest.json", "review-demo.mp4", "readiness.json", "public-url-checks.json", "visual-privacy-check.json"]:
        shutil.copy2(OUTPUT / name, staging / name)
    for item in visuals["screenshots"]:
        target = staging / item["file"]
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(OUTPUT / item["file"], target)
    resources = MOBILE / "Resources"
    shutil.copy2(resources / "Assets.xcassets/AppIcon.appiconset/AppIcon.png", staging / "AppIcon.png")
    for name in ["ThirdPartyNotices.txt", "PrivacyInfo.xcprivacy"]:
        shutil.copy2(resources / name, materials / name)
    for locale, site_locale in [("en-US", "en"), ("zh-Hans", "zh")]:
        shutil.copy2(ROOT / "apps/website/content/pages" / site_locale / "privacy.md", materials / locale / "privacy.md")
    payload = {**meta, "review_contact": private["review_contact"], "seller_legal_name": private.get("seller_legal_name"), "review_notes": (PUBLIC / "review-notes.en.txt").read_text()}
    contact_file = staging / "connect-payload.private.json"
    contact_file.write_text(json.dumps(payload, ensure_ascii=False, indent=2) + "\n")
    os.chmod(contact_file, 0o600)
    inventory = {str(p.relative_to(staging)): hashlib.sha256(p.read_bytes()).hexdigest() for p in staging.rglob("*") if p.is_file()}
    (staging / "package-manifest.json").write_text(json.dumps(inventory, indent=2) + "\n")
    archive = OUTPUT / ("Removent-iOS-" + meta["version"] + "-" + meta["build"] + "-private.zip")
    files = sorted(file for file in staging.rglob("*") if file.is_file())
    temporary = staging / "delivery.zip"
    with zipfile.ZipFile(temporary, "x", zipfile.ZIP_DEFLATED) as z:
        for file in files:
            z.write(file, str(file.relative_to(staging)))
    temporary.chmod(0o600)
    temporary.replace(archive)
    print(f"Private package prepared: {archive.name} (mode 0600).")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--check", action="store_true")
    parser.add_argument("--templates-only", action="store_true")
    parser.add_argument("--package", action="store_true")
    parser.add_argument("--private-config", type=Path, default=ROOT / "userdata/release/ios-review.private.json")
    args = parser.parse_args()
    try:
        if args.package:
            package(args.private_config.resolve())
        else:
            private = load_private(args.private_config.resolve()) if args.private_config.exists() else None
            meta = verify_public(private)
            if not args.templates_only:
                verify_evidence(meta)
            print("iOS store materials validation passed.")
    except (ValueError, KeyError, OSError, json.JSONDecodeError) as error:
        parser.exit(1, "Materials validation failed: " + str(error) + "\n")


if __name__ == "__main__":
    main()
