#!/bin/bash
# Builds "target/Shushed.app". macOS grants the audio permission to an app, so the filter has to run as one.
set -euo pipefail
cd "$(dirname "$0")/.."

if [[ "$(sysctl -n hw.optional.arm64 2>/dev/null)" != 1 ]]; then
  echo "This needs a Mac with Apple silicon, an M1 or later. The library of the networks does not exist for Intel."
  exit 1
fi
if ! command -v cargo >/dev/null; then
  echo "Rust is missing. Install it from https://rustup.rs and run this again."
  exit 1
fi
if pgrep -f "$PWD/target/Shushed.app/Contents/MacOS/" >/dev/null; then
  echo "Shushed is running. Quit it first, from its menu bar item, and run this again."
  exit 1
fi
if ! shasum -a 256 -c --status scripts/models.sha256 2>/dev/null; then
  echo "Downloading the voice network and the speaker model (43 MB)."
  ./scripts/fetch-models.sh
fi
cargo build --release

app="target/Shushed.app"
rm -rf "target/Shushed.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources/models"
cp target/release/shushed "$app/Contents/MacOS/"
cp models/{dpdfnet2_48khz_hr.onnx,enroll.onnx,chunk_int8.onnx,LICENSE,NOTICE} "$app/Contents/Resources/models/"
cp scripts/Info.plist "$app/Contents/Info.plist"
python3 scripts/licenses.py "$app/Contents/Resources/Licenses.txt"
cp assets/compiled/Assets.car assets/compiled/AppIcon.icns assets/Credits.rtf "$app/Contents/Resources/"

# macOS ties the permission to the signature. With a real identity it survives rebuilds. An ad-hoc signature changes
# every time, and macOS then has to be told again.
identity="$(security find-identity -v -p codesigning | awk '/"Apple Development|"Developer ID Application/ { print $2; exit }' || true)"
if [[ -z "$identity" ]]; then
  echo "No signing identity found. Signing ad hoc: macOS will ask for the audio permission after every build."
fi
codesign --force --options runtime --sign "${identity:--}" "$app"
codesign --verify --strict "$app"
echo "Built $app"
