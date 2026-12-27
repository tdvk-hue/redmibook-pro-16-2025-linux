#!/usr/bin/env bash
# Cleanly uninstall REDMI Book Pro 16 2025 (TM2409) Linux components
set -euo pipefail

if [[ $EUID -eq 0 ]]; then
  echo "ERROR: Do not run uninstall.sh as root (sudo is invoked only for --with-kernel)." >&2
  exit 1
fi

if systemctl --user is-active --quiet redmi-dolby.service \
  && ! pactl list short sinks 2>/dev/null | grep -q 'HiFi__Speaker__sink'; then
  echo "ERROR: unplug the headphones first, so the speakers can be set back to your volume." >&2
  exit 1
fi

echo "==> Disabling user services..."
systemctl --user disable --now redmi-dolby.service 2>/dev/null || true
systemctl --user disable --now redmi-ai-mic.service 2>/dev/null || true
systemctl --user disable --now redmi-ambient.service 2>/dev/null || true
rm -f "$HOME/.config/systemd/user/redmi-dolby.service" \
      "$HOME/.config/systemd/user/redmi-ai-mic.service" \
      "$HOME/.config/systemd/user/redmi-ambient.service"
# The rule file first: WirePlumber refuses to start if it names a missing script.
rm -f "${XDG_CONFIG_HOME:-$HOME/.config}/wireplumber/wireplumber.conf.d/60-redmi-dolby.conf"
rm -f "${XDG_DATA_HOME:-$HOME/.local/share}/wireplumber/scripts/redmi-dolby.lua"
systemctl --user daemon-reload
systemctl --user restart wireplumber.service 2>/dev/null || true

echo "==> Removing user CLI, configs, runtime caches, and Omarchy plugin..."
if command -v omarchy >/dev/null 2>&1; then
  omarchy bar remove tad.redmi 2>/dev/null || true
fi
[[ -f "$HOME/.config/hypr/hyprland.lua" ]] && sed -i '/^require("hypr\.redmi-display")$/d' "$HOME/.config/hypr/hyprland.lua"
# The Shift+Mute shortcut install.sh added.
BIND="$HOME/.config/hypr/bindings.lua"
if [[ -f "$BIND" ]] && grep -q 'redmi-control/bin:.*omarchy-audio-output-switch' "$BIND"; then
  sed -i '/^-- Shift+Mute: go to the next sound output\./,/redmi-control\/bin:.*omarchy-audio-output-switch/d' "$BIND"
fi
rm -f "$HOME/.local/bin/redmi-ctrl" \
      "$HOME/.local/bin/redmi-ambient" \
      "$HOME/.config/hypr/redmi-display.lua" \
      "${XDG_RUNTIME_DIR:-/run/user/$UID}/redmi-ambient.pid" \
      "${XDG_RUNTIME_DIR:-/run/user/$UID}/redmi-dolby.node"
rm -rf "$HOME/.local/share/redmi-control" \
       "$HOME/.config/redmi-control" \
       "$HOME/.local/state/redmi-control" \
       "$HOME/.config/omarchy/plugins/tad.redmi"

if [[ "${1:-}" == "--with-kernel" ]]; then
  echo "==> Removing redmi_tm2409 DKMS driver, redmi-keysd, and power rules (requires sudo)..."
  sudo systemctl disable --now redmi-settings-key.service 2>/dev/null || true
  sudo rm -f /etc/systemd/system/redmi-settings-key.service \
             /usr/local/libexec/redmi-keysd \
             /run/redmi-keys.fifo
  sudo systemctl daemon-reload 2>/dev/null || true
  sudo modprobe -r redmi_tm2409 2>/dev/null || true
  sudo dkms remove redmi-tm2409/1.0 --all 2>/dev/null || true
  sudo rm -rf /usr/src/redmi-tm2409-1.0 \
    /etc/modules-load.d/redmi-tm2409.conf \
    /etc/modprobe.d/blacklist-bitland-mifs-wmi.conf \
    /etc/udev/rules.d/99-redmi-tm2409.rules \
    /etc/tmpfiles.d/redmi-tm2409.conf \
    /etc/tmpfiles.d/redmi-power-opt.conf
  sudo udevadm control --reload-rules
fi

echo "Done! (Pass --with-kernel to also remove the DKMS kernel driver and redmi-keysd.)"
