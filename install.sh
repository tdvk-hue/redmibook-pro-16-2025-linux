#!/usr/bin/env bash
# Installer for REDMI Book Pro 16 2025 (TM2409) Linux Hardware & Control Center
# Usage:
#   ./install.sh --all        Install everything (kernel driver + audio + ambient + Omarchy widget)
#   ./install.sh --kernel     Install only the redmi_tm2409 DKMS kernel driver (needs sudo)
#   ./install.sh --audio      Install only the PipeWire speaker tuning (needs lsp-plugins-lv2)
#   ./install.sh --ambient    Install only the ambient light / True Tone daemon
#   ./install.sh --omarchy    Install only the Omarchy top-bar Control Center plugin
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

DO_KERNEL=0
DO_AUDIO=0
DO_AMBIENT=0
DO_OMARCHY=0

if [[ $# -eq 0 ]]; then
  DO_KERNEL=1; DO_AUDIO=1; DO_AMBIENT=1; DO_OMARCHY=1
else
  for arg in "$@"; do
    case "$arg" in
      --all)     DO_KERNEL=1; DO_AUDIO=1; DO_AMBIENT=1; DO_OMARCHY=1 ;;
      --kernel)  DO_KERNEL=1 ;;
      --audio)   DO_AUDIO=1 ;;
      --ambient) DO_AMBIENT=1 ;;
      --omarchy) DO_OMARCHY=1 ;;
      -h|--help)
        sed -n '2,8p' "$0"
        exit 0
        ;;
      *) echo "Unknown option: $arg" >&2; exit 2 ;;
    esac
  done
fi

install_cli() {
  install -d "$HOME/.local/bin"
  install -m 0755 "$ROOT/bin/redmi-ctrl" "$HOME/.local/bin/redmi-ctrl"
}

if (( DO_KERNEL )); then
  echo "==> Installing redmi_tm2409 DKMS kernel module (requires sudo)..."
  sudo install -m 0644 "$ROOT/kernel/blacklist-bitland-mifs-wmi.conf" /etc/modprobe.d/blacklist-bitland-mifs-wmi.conf
  sudo modprobe -r bitland_mifs_wmi 2>/dev/null || true

  if sudo dkms status redmi-tm2409/1.0 2>/dev/null | grep -q redmi-tm2409; then
    sudo dkms remove redmi-tm2409/1.0 --all || true
  fi
  sudo rm -rf /usr/src/redmi-tm2409-1.0
  sudo install -d -m 0755 /usr/src/redmi-tm2409-1.0
  sudo install -m 0644 "$ROOT/kernel/redmi_tm2409.c" "$ROOT/kernel/Makefile" "$ROOT/kernel/dkms.conf" /usr/src/redmi-tm2409-1.0/
  sudo dkms add redmi-tm2409/1.0
  sudo dkms build redmi-tm2409/1.0
  sudo dkms install redmi-tm2409/1.0
  echo "redmi_tm2409" | sudo tee /etc/modules-load.d/redmi-tm2409.conf >/dev/null
  sudo modprobe redmi_tm2409

  sudo modprobe -r redmi_wmi 2>/dev/null || true
  sudo modprobe redmi_wmi 2>/dev/null || true

  sudo install -m 0644 "$ROOT/kernel/99-redmi-tm2409.rules" /etc/udev/rules.d/99-redmi-tm2409.rules
  sudo install -m 0644 "$ROOT/kernel/redmi-tm2409.conf" /etc/tmpfiles.d/redmi-tm2409.conf
  sudo install -m 0644 "$ROOT/kernel/redmi-power-opt.conf" /etc/tmpfiles.d/redmi-power-opt.conf
  sudo udevadm control --reload-rules
  sudo systemd-tmpfiles --create /etc/tmpfiles.d/redmi-tm2409.conf /etc/tmpfiles.d/redmi-power-opt.conf || true
  sudo systemctl restart power-profiles-daemon.service 2>/dev/null || true
  echo "    redmi_tm2409 installed."
fi

if (( DO_AUDIO )); then
  echo "==> Installing PipeWire Dolby-calibrated speaker tuning..."
  if [[ ! -d /usr/lib/lv2/lsp-plugins.lv2 ]]; then
    echo "    NOTE: lsp-plugins-lv2 is required (Arch: sudo pacman -S lsp-plugins-lv2; Fedora: sudo dnf install lsp-plugins-lv2; Ubuntu: sudo apt install lsp-plugins-lv2)"
  fi
  install_cli
  install -d "$HOME/.local/share/redmi-control" "$HOME/.config/redmi-control" "$HOME/.config/systemd/user"
  install -m 0755 "$ROOT/audio/gen-ir.py" "$HOME/.local/share/redmi-control/gen-ir.py"
  python3 "$HOME/.local/share/redmi-control/gen-ir.py"
  install -m 0644 "$ROOT/audio/redmi-dolby.service" "$HOME/.config/systemd/user/redmi-dolby.service"
  install -m 0644 "$ROOT/audio/ai-mic-pipewire.conf" "$HOME/.config/redmi-control/ai-mic-pipewire.conf"
  install -m 0644 "$ROOT/audio/redmi-ai-mic.service" "$HOME/.config/systemd/user/redmi-ai-mic.service"
  systemctl --user daemon-reload
  "$HOME/.local/bin/redmi-ctrl" audio dynamic
  echo "    PipeWire speaker tuning enabled (mode: dynamic) + AI mic service ready."
fi

if (( DO_AMBIENT )); then
  echo "==> Installing ambient light / True Tone daemon..."
  install_cli
  install -d "$HOME/.local/bin" "$HOME/.config/systemd/user"
  install -m 0755 "$ROOT/ambient/redmi-ambient" "$HOME/.local/bin/redmi-ambient"
  install -m 0644 "$ROOT/ambient/redmi-ambient.service" "$HOME/.config/systemd/user/redmi-ambient.service"
  systemctl --user daemon-reload
  systemctl --user enable --now redmi-ambient.service
  echo "    redmi-ambient.service active."
fi

if (( DO_OMARCHY )); then
  echo "==> Installing Omarchy top-bar Control Center plugin (tad.redmi)..."
  install_cli
  PLUG="$HOME/.config/omarchy/plugins/tad.redmi"
  install -d "$PLUG/i18n"
  install -m 0644 "$ROOT/omarchy/tad.redmi/manifest.json" "$ROOT/omarchy/tad.redmi/BarWidget.qml" "$PLUG/"
  install -m 0644 "$ROOT/omarchy/tad.redmi/i18n/"*.json "$PLUG/i18n/"
  if command -v omarchy >/dev/null 2>&1; then
    omarchy bar put tad.redmi --section right 2>/dev/null || true
    omarchy restart shell 2>/dev/null || true
  fi
  echo "    Omarchy plugin installed to $PLUG."
fi

echo "Done!"
