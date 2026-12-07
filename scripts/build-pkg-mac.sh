#!/bin/bash
# Gera o instalador .pkg do Decupagem a partir do .app já compilado.
# Uso: bash scripts/build-pkg-mac.sh [saida-dir]
set -euo pipefail
cd "$(dirname "$0")/.."
OUT="${1:-dist-pkg}"
APP="src-tauri/target/release/bundle/macos/Decupagem.app"
[ -d "$APP" ] || { echo "❌ $APP não existe. Rode antes: npm run tauri build"; exit 1; }

VERSION=$(node -p "require('./src-tauri/tauri.conf.json').package.version")
ID=$(node -p "require('./src-tauri/tauri.conf.json').tauri.bundle.identifier")
ARCH=$(uname -m); [ "$ARCH" = "x86_64" ] && ARCH=intel || ARCH=apple-silicon

WORK=$(mktemp -d); mkdir -p "$WORK/root" "$OUT"
ditto "$APP" "$WORK/root/Decupagem.app"

# Instala sempre em /Applications (não "procura" cópias antigas em outro lugar)
pkgbuild --analyze --root "$WORK/root" "$WORK/comp.plist" >/dev/null
plutil -replace 0.BundleIsRelocatable -bool NO "$WORK/comp.plist"

pkgbuild --root "$WORK/root" --component-plist "$WORK/comp.plist" \
  --install-location /Applications --identifier "$ID" --version "$VERSION" \
  "$WORK/Decupagem-component.pkg" >/dev/null

PKG="$OUT/Decupagem-$VERSION-macOS-$ARCH.pkg"
productbuild --package "$WORK/Decupagem-component.pkg" "$PKG" >/dev/null
rm -rf "$WORK"
echo "✅ $PKG ($(du -h "$PKG" | cut -f1))"
