#!/usr/bin/env bash
set -euo pipefail

VERSION="${1:-0.1.1}"
VERSION="${VERSION#v}"

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/../.." && pwd)"
DIST_DIR="${REPO_ROOT}/dist"
WORK_DIR="${DIST_DIR}/macos-stage-${VERSION}"
APP_DIR="${WORK_DIR}/Ruvia.app"
DMG_STAGE="${WORK_DIR}/dmg"
ICONSET_DIR="${WORK_DIR}/Ruvia.iconset"
ICON_SRC="${REPO_ROOT}/assets/Emblem Chibi Gadis Ceria Berpita.png"

mkdir -p "${DIST_DIR}"
rm -rf "${WORK_DIR}"
mkdir -p "${APP_DIR}/Contents/MacOS" "${APP_DIR}/Contents/Resources" "${DMG_STAGE}"

ARM_RUVIA="${REPO_ROOT}/target/aarch64-apple-darwin/release/ruvia"
X64_RUVIA="${REPO_ROOT}/target/x86_64-apple-darwin/release/ruvia"
ARM_MCP="${REPO_ROOT}/target/aarch64-apple-darwin/release/ruvia-mcp"
X64_MCP="${REPO_ROOT}/target/x86_64-apple-darwin/release/ruvia-mcp"

if [[ -f "${ARM_RUVIA}" && -f "${X64_RUVIA}" && -f "${ARM_MCP}" && -f "${X64_MCP}" ]]; then
  echo "Packaging Universal macOS binary (arm64 + x86_64)..."
  ARCH_TAG="universal"
  lipo -create "${ARM_RUVIA}" "${X64_RUVIA}" -output "${APP_DIR}/Contents/MacOS/ruvia"
  lipo -create "${ARM_MCP}" "${X64_MCP}" -output "${APP_DIR}/Contents/MacOS/ruvia-mcp"
else
  HOST_ARCH="$(uname -m)"
  echo "Packaging single-arch macOS binary (${HOST_ARCH})..."
  ARCH_TAG="${HOST_ARCH}"
  cp "${REPO_ROOT}/target/release/ruvia" "${APP_DIR}/Contents/MacOS/ruvia"
  cp "${REPO_ROOT}/target/release/ruvia-mcp" "${APP_DIR}/Contents/MacOS/ruvia-mcp"
fi

chmod +x "${APP_DIR}/Contents/MacOS/ruvia" "${APP_DIR}/Contents/MacOS/ruvia-mcp"

# Generate native macOS .icns icon from the Ruvia emblem PNG.
mkdir -p "${ICONSET_DIR}"
for size in 16 32 128 256 512; do
  sips -z "${size}" "${size}" "${ICON_SRC}" --out "${ICONSET_DIR}/icon_${size}x${size}.png" >/dev/null
  double=$((size * 2))
  sips -z "${double}" "${double}" "${ICON_SRC}" --out "${ICONSET_DIR}/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil -c icns "${ICONSET_DIR}" -o "${APP_DIR}/Contents/Resources/Ruvia.icns"

# Write macOS bundle Info.plist.
cat > "${APP_DIR}/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key>
  <string>Ruvia</string>
  <key>CFBundleDisplayName</key>
  <string>Ruvia</string>
  <key>CFBundleIdentifier</key>
  <string>dev.ruvia.app</string>
  <key>CFBundleVersion</key>
  <string>${VERSION}</string>
  <key>CFBundleShortVersionString</key>
  <string>${VERSION}</string>
  <key>CFBundleExecutable</key>
  <string>ruvia</string>
  <key>CFBundleIconFile</key>
  <string>Ruvia</string>
  <key>CFBundlePackageType</key>
  <string>APPL</string>
  <key>LSMinimumSystemVersion</key>
  <string>11.0</string>
  <key>NSHighResolutionCapable</key>
  <true/>
  <key>NSPrincipalClass</key>
  <string>NSApplication</string>
</dict>
</plist>
EOF

# Ad-hoc sign the app bundle (required on Apple Silicon after lipo).
codesign --force --deep --sign - "${APP_DIR}"

# Assemble drag-and-drop DMG staging folder.
cp -R "${APP_DIR}" "${DMG_STAGE}/Ruvia.app"
ln -s /Applications "${DMG_STAGE}/Applications"
cp "${REPO_ROOT}/README.md" "${DMG_STAGE}/README.md"

DMG_OUT="${DIST_DIR}/Ruvia-${VERSION}-macos-${ARCH_TAG}.dmg"
rm -f "${DMG_OUT}"
hdiutil create \
  -volname "Ruvia" \
  -srcfolder "${DMG_STAGE}" \
  -ov \
  -format UDZO \
  "${DMG_OUT}"

rm -rf "${WORK_DIR}"
echo "Created ${DMG_OUT}"
ls -lh "${DMG_OUT}"
