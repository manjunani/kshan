#!/usr/bin/env bash
# Signs build/Kshan.app with a Developer ID (hardened runtime) and, after the DMG is made,
# notarizes and staples it. Used by .github/workflows/release.yml when the signing secrets exist.
#
#   scripts/sign-and-notarize.sh sign                 # sign the app bundle
#   scripts/sign-and-notarize.sh notarize <file.dmg>  # sign the DMG, notarize, staple
#
# Environment:
#   SIGN_IDENTITY   e.g. "Developer ID Application: Example (TEAMID1234)"
#   NOTARY_KEY_ID, NOTARY_ISSUER_ID, NOTARY_KEY_PATH   App Store Connect API key for notarytool
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
APP="$ROOT/build/Kshan.app"
ENT="$ROOT/app/Resources/Kshan.entitlements"
: "${SIGN_IDENTITY:?set SIGN_IDENTITY}"

case "${1:-}" in
  sign)
    # Inner executables first, then the bundle (no --deep: each part gets the right options).
    for bin in ffmpeg ffprobe kshan-mcp; do
      [[ -f "$APP/Contents/MacOS/$bin" ]] && codesign --force --timestamp --options runtime \
        --sign "$SIGN_IDENTITY" "$APP/Contents/MacOS/$bin"
    done
    codesign --force --timestamp --options runtime --entitlements "$ENT" \
      --sign "$SIGN_IDENTITY" "$APP"
    codesign --verify --strict --verbose=2 "$APP"
    ;;
  notarize)
    DMG="${2:?usage: notarize <file.dmg>}"
    : "${NOTARY_KEY_ID:?}" "${NOTARY_ISSUER_ID:?}" "${NOTARY_KEY_PATH:?}"
    codesign --force --timestamp --sign "$SIGN_IDENTITY" "$DMG"
    xcrun notarytool submit "$DMG" --key "$NOTARY_KEY_PATH" --key-id "$NOTARY_KEY_ID" \
      --issuer "$NOTARY_ISSUER_ID" --wait
    xcrun stapler staple "$DMG"
    spctl --assess --type open --context context:primary-signature --verbose "$DMG"
    ;;
  *) echo "usage: $0 sign | notarize <file.dmg>" >&2; exit 2 ;;
esac
