#!/usr/bin/env python3
"""Supported public release channels, Apple-compatible bundle versions, and per-platform tags."""
import re
import sys

NUMBER = r"(?:0|[1-9][0-9]*)"
VERSION_PATTERN = rf"({NUMBER})\.({NUMBER})\.({NUMBER})(?:-beta\.([1-9][0-9]*))?"
PLATFORM_TAG_PATTERN = rf"(?:(desktop|android|relay|ios)-)?v({VERSION_PATTERN})"


def release_metadata(version, build="1"):
    match = re.fullmatch(VERSION_PATTERN, version)
    if not match:
        raise ValueError("release version must be MAJOR.MINOR.PATCH or MAJOR.MINOR.PATCH-beta.N")
    if not re.fullmatch(r"[1-9][0-9]{0,3}", build):
        raise ValueError("RELEASE_BUILD_NUMBER must be a positive Apple build number (1–9999)")
    return {
        "version": version,
        "base": ".".join(match.group(i) for i in (1, 2, 3)),
        "build": build,
        "channel": "beta" if match.group(4) else "stable",
        "tag": f"v{version}",
    }


def parse_platform_tag(tag, build="1"):
    """Parse v<semver> (all) or <platform>-v<semver> (desktop|android|relay|ios)."""
    match = re.fullmatch(PLATFORM_TAG_PATTERN, tag)
    if not match:
        raise ValueError(
            "release tag must be v<semver> or <desktop|android|relay|ios>-v<semver>"
        )
    platform = match.group(1) or "all"
    version = match.group(2)
    meta = release_metadata(version, build)
    return {
        **meta,
        "platform": platform,
        "tag": tag,
        "semver_tag": f"v{version}",
        "is_latest": platform == "all" and meta["channel"] == "stable",
    }


if __name__ == "__main__":
    if len(sys.argv) < 2:
        raise SystemExit("Usage: release_version.py <tag> [field]")
    parsed = parse_platform_tag(sys.argv[1])
    field = sys.argv[2] if len(sys.argv) > 2 else "version"
    value = parsed[field]
    print("true" if value is True else "false" if value is False else value)
