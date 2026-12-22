#!/usr/bin/env bash
set -euo pipefail

# A crate `cef-dll-sys` (v158.1.1+158.0.7) baixa, verifica e copia automaticamente
# os binários oficiais do CEF compatíveis para CEF_PATH e para target/{debug,release}/.

if [[ -z "${CEF_PATH:-}" && -f "/usr/lib/cef/libcef.so" ]]; then
    CEF_DIR="/usr/lib/cef"
    echo "==> Usando CEF oficial do sistema em $CEF_DIR (extra/cef)..."
else
    CEF_DIR="${CEF_PATH:-$HOME/.local/share/cef}"
    mkdir -p "$CEF_DIR"
    echo "==> Baixando CEF e compilando Klyro com motor Chromium real..."
fi
CEF_PATH="$CEF_DIR" cargo build --release --features klyro/cef-backend

echo ""
echo "Pronto! Execute o Klyro com:"
echo "  ./scripts/run-klyro.sh"
