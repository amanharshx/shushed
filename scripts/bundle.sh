#!/bin/bash
# Builds "target/Vaccuum BG.app". macOS grants the audio permission to an app, so the filter has to run as one.
set -euo pipefail
cd "$(dirname "$0")/.."

shasum -a 256 -c --status scripts/models.sha256 2>/dev/null || ./scripts/fetch-models.sh
cargo build --release

app="target/Vaccuum BG.app"
rm -rf "target/Vaccuum BG.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources/models"
cp target/release/vaccuum-bg "$app/Contents/MacOS/"
cp models/* "$app/Contents/Resources/models/"
cp scripts/Info.plist "$app/Contents/Info.plist"
cp assets/compiled/Assets.car assets/compiled/AppIcon.icns assets/Credits.rtf "$app/Contents/Resources/"

# macOS ties the permission to the signature. With a real identity it survives rebuilds. An ad-hoc signature changes
# every time, and macOS then has to be told again.
identity="$(security find-identity -v -p codesigning | awk '/"Apple Development|"Developer ID Application/ { print $2; exit }')"
if [[ -z "$identity" ]]; then
  echo "No signing identity found. Signing ad hoc: macOS will ask for the audio permission after every build."
fi
codesign --force --options runtime --sign "${identity:--}" "$app"
codesign --verify --strict "$app"
echo "Built $app"
