#!/usr/bin/env bash
# Build → sign → notarize → staple → archive → sign manifest. No unsigned releases.
set -euo pipefail
# Signing keys are created securely by the caller before invoking this script.
# Everything created here is a public build artifact (including stapled tickets).
umask 022
cd "$(dirname "$0")/../.."
source scripts/build/macos_env.sh
VERSION=$(python3 scripts/release/release_meta.py version)
RELEASE_TAG="${RELEASE_TAG:-v${VERSION}}"
RELEASE_INCLUDE_RELAY="${RELEASE_INCLUDE_RELAY:-1}"
ZIP="dist/Removent-${VERSION}-macos-arm64.zip"
DMG="dist/Removent-${VERSION}-macos-arm64.dmg"
: "${APPLE_SIGNING_IDENTITY:?set the Developer ID Application signing identity}"
export UPDATE_SIGNING_KEY_FILE="${UPDATE_SIGNING_KEY_FILE:-$HOME/.config/removent/update-signing-key.pem}"
[ -f "$UPDATE_SIGNING_KEY_FILE" ] || { echo 'error: missing update signing key' >&2; exit 1; }
if [ -z "${NOTARY_KEYCHAIN_PROFILE:-}${APPLE_API_KEY_PATH:-}${APPLE_ID:-}" ]; then
    echo 'error: configure NOTARY_KEYCHAIN_PROFILE or notarization credentials' >&2; exit 1
fi
# Reject a mismatched key before spending time building or signing artifacts.
python3 scripts/release/gen_latest.py --check-key "$UPDATE_SIGNING_KEY_FILE"
scripts/build/package.sh
python3 scripts/qa/test_update_startup.py --bundle dist/Removent.app
scripts/release/notarize.sh "$ZIP"
xcrun stapler staple dist/Removent.app
xcrun stapler validate dist/Removent.app
spctl --assess --type execute --verbose=4 dist/Removent.app
# The update archive must contain the stapled app too, not the pre-notary copy.
rm "$ZIP"
ditto -c -k --keepParent dist/Removent.app "$ZIP"
scripts/release/make_dmg.sh
scripts/release/notarize.sh "$DMG"
REPO_URL="${GITHUB_REPO_URL:-https://github.com/backrunner/removent}"
MIN_PROTO=$(sed -n 's/.*PROTO_VERSION: u16 = \([0-9][0-9]*\).*/\1/p' packages/proto/src/constants.rs | head -1)
NOTES_FILE="docs/releases/${RELEASE_TAG}.md"
if [ ! -f "$NOTES_FILE" ]; then
    NOTES_FILE="docs/releases/v${VERSION}.md"
fi
python3 scripts/release/gen_latest.py "$VERSION" \
    "$REPO_URL/releases/download/${RELEASE_TAG}/$(basename "$ZIP")" \
    --file "$ZIP" --min-proto "$MIN_PROTO" --key "$UPDATE_SIGNING_KEY_FILE" \
    --notes-file "$NOTES_FILE" > dist/latest.json
(cd dist && shasum -a 256 "$(basename "$ZIP")" "$(basename "$DMG")" latest.json > SHA256SUMS)
RELEASE_TAG="$RELEASE_TAG" python3 scripts/release/verify_release.py
if [ "$RELEASE_INCLUDE_RELAY" = "1" ]; then
    # Ship the native relay manager with the same signed and notarized release.
    # The standalone headless relay has its own OS support policy.
    MACOSX_DEPLOYMENT_TARGET=13.0 cargo build --locked --release -p removent-relay --target aarch64-apple-darwin --target x86_64-apple-darwin
    RELAY_NOTARY_DIR=$(mktemp -d "${TMPDIR:-/tmp}/removent-relay-notary.XXXXXXXX")
    trap 'rm -rf "$RELAY_NOTARY_DIR"' EXIT
    lipo -create target/aarch64-apple-darwin/release/removent-relay target/x86_64-apple-darwin/release/removent-relay -output "$RELAY_NOTARY_DIR/removent-relay"
    codesign --force --timestamp --options runtime --sign "$APPLE_SIGNING_IDENTITY" "$RELAY_NOTARY_DIR/removent-relay"
    python3 scripts/relay/test_relay_launchd.py --live --binary "$RELAY_NOTARY_DIR/removent-relay"
    ditto -c -k --keepParent "$RELAY_NOTARY_DIR/removent-relay" "$RELAY_NOTARY_DIR/removent-relay.zip"
    scripts/release/notarize.sh "$RELAY_NOTARY_DIR/removent-relay.zip"
    # The packager checks both architectures against the Developer ID requirement.
    python3 scripts/release/package_relay.py --version "v${VERSION}" --platform macos-universal --binary "$RELAY_NOTARY_DIR/removent-relay"
fi
echo "Release ${RELEASE_TAG} verified and ready to publish."
