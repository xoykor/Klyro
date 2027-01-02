#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
APP_DIR="${XDG_DATA_HOME:-$HOME/.local/share}/applications"
ICON_BASE="${XDG_DATA_HOME:-$HOME/.local/share}/icons/hicolor"
ICON_DIR="${ICON_BASE}/scalable/apps"

mkdir -p "$APP_DIR" "$ICON_DIR"

cp "$ROOT_DIR/assets/br.klyro.Browser.svg" "$ICON_DIR/br.klyro.Browser.svg"
if command -v rsvg-convert >/dev/null 2>&1; then
    for sz in 16 24 32 48 64 96 128 256 512; do
        mkdir -p "${ICON_BASE}/${sz}x${sz}/apps"
        rsvg-convert -w "$sz" -h "$sz" "$ROOT_DIR/assets/br.klyro.Browser.svg" -o "${ICON_BASE}/${sz}x${sz}/apps/br.klyro.Browser.png"
    done
fi
sed "s|/home/x/Documentos/Navegador|$ROOT_DIR|g" "$ROOT_DIR/assets/br.klyro.Browser.desktop" > "$APP_DIR/br.klyro.Browser.desktop"
chmod +x "$APP_DIR/br.klyro.Browser.desktop"

if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database "$APP_DIR" || true
fi
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache -f -t "${XDG_DATA_HOME:-$HOME/.local/share}/icons/hicolor" || true
fi

echo "Instalado: $APP_DIR/br.klyro.Browser.desktop"
echo "Ícone:     $ICON_DIR/br.klyro.Browser.svg"
