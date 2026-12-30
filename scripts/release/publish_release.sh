#!/usr/bin/env bash
# Publish only the exact, verified tagged source. Use immutable version tags.
set -euo pipefail
cd "$(dirname "$0")/../.."
source scripts/build/macos_env.sh
VERSION=$(python3 scripts/release/release_meta.py version)
SEMVER_TAG="v${VERSION}"
TAG="${RELEASE_TAG:-$SEMVER_TAG}"
RELEASE_INCLUDE_RELAY="${RELEASE_INCLUDE_RELAY:-1}"
CHANNEL=$(python3 scripts/release/release_meta.py channel)
test -z "$(git status --porcelain)" || { echo 'error: commit the release source before publishing' >&2; exit 1; }
test "$(git rev-parse "$TAG^{commit}")" = "$(git rev-parse HEAD)"
REMOTE_SHA=$(git ls-remote --tags origin "refs/tags/$TAG^{}" "refs/tags/$TAG" | awk 'END {print $1}')
test "$REMOTE_SHA" = "$(git rev-parse HEAD)" || { echo 'error: push the matching tag before publishing' >&2; exit 1; }
RELEASE_TAG="$TAG" python3 scripts/release/verify_release.py
python3 scripts/release/verify_portable.py
# Bash 3.2 treats a declared but empty array as unset under nounset.
# Start with the desktop assets shared by both release modes.
ASSETS=(
    "dist/Removent-${VERSION}-macos-arm64.dmg"
    "dist/Removent-${VERSION}-macos-arm64.zip"
    dist/latest.json
    dist/SHA256SUMS
    dist/portable/Removent-windows-x86_64.zip
    dist/portable/Removent-windows-x86_64.zip.sha256
    dist/portable/Removent-linux-x86_64.tar.gz
    dist/portable/Removent-linux-x86_64.tar.gz.sha256
)
if [ "$RELEASE_INCLUDE_RELAY" = "1" ]; then
    python3 scripts/release/package_relay.py --version "$SEMVER_TAG" --verify
    python3 scripts/release/gen_relay_updates.py --version "$VERSION" --release-tag "$TAG" --key "${UPDATE_SIGNING_KEY_FILE:-$HOME/.config/removent/update-signing-key.pem}"
    for RELAY_PLATFORM in linux-x86_64 linux-aarch64 macos-universal; do
        RELAY_ASSET="dist/relay/removent-relay-${SEMVER_TAG}-${RELAY_PLATFORM}.tar.gz"
        ASSETS+=("$RELAY_ASSET" "$RELAY_ASSET.sha256" "dist/relay/relay-latest-${RELAY_PLATFORM}.json")
    done
fi
NOTES_FILE="docs/releases/${TAG}.md"
if [ ! -f "$NOTES_FILE" ]; then
    NOTES_FILE="docs/releases/${SEMVER_TAG}.md"
fi
RELEASE_FLAGS=(--latest=false)
if [[ "$CHANNEL" == beta ]]; then
    RELEASE_FLAGS=(--prerelease --latest=false)
elif [[ "$TAG" == "$SEMVER_TAG" && "$RELEASE_INCLUDE_RELAY" == "1" ]]; then
    RELEASE_FLAGS=(--latest)
fi
gh release create "$TAG" --repo backrunner/removent \
    "${ASSETS[@]}" \
    --verify-tag --title "Removent $TAG" \
    --notes-file "$NOTES_FILE" "${RELEASE_FLAGS[@]}"
