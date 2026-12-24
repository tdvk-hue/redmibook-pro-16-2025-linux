#!/usr/bin/env bash
# Cleanly uninstall REDMI Book Pro 16 2025 (TM2409) Linux components
set -euo pipefail

echo "==> Disabling user services..."
systemctl --user disable --now redmi-dolby.service 2>/dev/null || true
systemctl --user disable --now redmi-ambient.service 2>/dev/null || true
rm -f "$HOME/.config/systemd/user/redmi-dolby.service" \
      "$HOME/.config/systemd/user/redmi-ambient.service"
systemctl --user daemon-reload

echo "==> Removing user CLI, data, and Omarchy plugin..."
rm -f "$HOME/.local/bin/redmi-ctrl" "$HOME/.local/bin/redmi-ambient"
rm -rf "$HOME/.local/share/redmi-control" "$HOME/.config/redmi-control" "$HOME/.local/state/redmi-control"
rm -rf "$HOME/.config/omarchy/plugins/tad.redmi"

if [[ "${1:-}" == "--with-kernel" ]]; then
  echo "==> Removing redmi_tm2409 DKMS kernel driver (requires sudo)..."
  sudo modprobe -r redmi_tm2409 2>/dev/null || true
  sudo dkms remove redmi-tm2409/1.0 --all 2>/dev/null || true
  sudo rm -rf /usr/src/redmi-tm2409-1.0 \
    /etc/modules-load.d/redmi-tm2409.conf \
    /etc/modprobe.d/blacklist-bitland-mifs-wmi.conf \
    /etc/udev/rules.d/99-redmi-tm2409.rules \
    /etc/tmpfiles.d/redmi-tm2409.conf
  sudo udevadm control --reload-rules
fi

echo "Done! (Pass --with-kernel to also remove the DKMS kernel driver.)"
