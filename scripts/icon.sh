#!/bin/bash
# Rebuilds assets/compiled and the menu bar symbol after a change to the icon. Needs Xcode 26 or later and rsvg-convert.
# The results are in the repository, so building the app does not need either.
set -euo pipefail
cd "$(dirname "$0")/../assets"

rsvg-convert -f pdf -o menubar.pdf menubar.svg
mkdir -p compiled
xcrun actool Assets.xcassets AppIcon.icon --compile compiled --platform macosx --minimum-deployment-target 14.4 \
  --app-icon AppIcon --accent-color AccentColor --output-partial-info-plist /dev/null --output-format human-readable-text
