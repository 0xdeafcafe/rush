#!/bin/bash
# Archives Rush and uploads it to App Store Connect for TestFlight, signing
# automatically through the App Store Connect API key in ASC_KEY_ID and
# ASC_ISSUER_ID. The build number is the commit count, so each upload is new.
set -euo pipefail
cd "$(dirname "$0")"
: "${ASC_KEY_ID:?set ASC_KEY_ID}" "${ASC_ISSUER_ID:?set ASC_ISSUER_ID}"
KEY="$HOME/.appstoreconnect/private_keys/AuthKey_$ASC_KEY_ID.p8"
OUT="${TMPDIR:-/tmp}/rush-ios-release"
BUILD="${BUILD_NUMBER:-$(git rev-list --count HEAD)}"
AUTH=(-allowProvisioningUpdates -authenticationKeyPath "$KEY" -authenticationKeyID "$ASC_KEY_ID" -authenticationKeyIssuerID "$ASC_ISSUER_ID")

xcodegen generate >/dev/null
rm -rf "$OUT" && mkdir -p "$OUT"
xcodebuild -project Rush.xcodeproj -scheme Rush -configuration Release \
  -destination 'generic/platform=iOS' -archivePath "$OUT/Rush.xcarchive" \
  -derivedDataPath "$OUT/dd" CURRENT_PROJECT_VERSION="$BUILD" "${AUTH[@]}" archive | tail -3

cat > "$OUT/export.plist" <<P
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>method</key><string>app-store-connect</string>
  <key>destination</key><string>upload</string>
  <key>teamID</key><string>6Z49PF6642</string>
  <key>signingStyle</key><string>automatic</string>
  <key>manageAppVersionAndBuildNumber</key><false/>
</dict></plist>
P
xcodebuild -exportArchive -archivePath "$OUT/Rush.xcarchive" -exportOptionsPlist "$OUT/export.plist" \
  -exportPath "$OUT/export" "${AUTH[@]}" | tail -3
echo "uploaded build $BUILD"
