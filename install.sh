#!/usr/bin/env bash
# Installer for REDMI Book Pro 16 2025 (TM2409) Linux Hardware & Control Center
# Zero-dependency Rust CLI & daemons + DKMS kernel driver + PipeWire DSP + Omarchy UI.
# Usage:
#   ./install.sh --all        Install everything (kernel + keys + audio + ambient + Omarchy)
#   ./install.sh --kernel     Install only the redmi_tm2409 DKMS driver & power rules (needs sudo)
#   ./install.sh --keys       Install only the Rust redmi-keysd hotkey & Mic-Mute LED daemon (needs sudo)
#   ./install.sh --audio      Install only the PipeWire Dolby speaker tuning & AI mic service
#   ./install.sh --ambient    Install only the Rust ambient light / True Tone / Smart AC daemon
#   ./install.sh --omarchy    Install only the Omarchy top-bar Control Center plugin
set -euo pipefail

if [[ $EUID -eq 0 ]]; then
  echo "ERROR: Do not run install.sh as root (sudo is invoked only for system steps)." >&2
  exit 1
fi

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

DO_KERNEL=0
DO_KEYS=0
DO_AUDIO=0
DO_AMBIENT=0
DO_OMARCHY=0
BUILT_RUST=0

if [[ $# -eq 0 ]]; then
  DO_KERNEL=1; DO_KEYS=1; DO_AUDIO=1; DO_AMBIENT=1; DO_OMARCHY=1
else
  for arg in "$@"; do
    case "$arg" in
      --all)     DO_KERNEL=1; DO_KEYS=1; DO_AUDIO=1; DO_AMBIENT=1; DO_OMARCHY=1 ;;
      --kernel)  DO_KERNEL=1 ;;
      --keys)    DO_KEYS=1 ;;
      --audio)   DO_AUDIO=1 ;;
      --ambient) DO_AMBIENT=1 ;;
      --omarchy) DO_OMARCHY=1 ;;
      -h|--help)
        sed -n '2,10p' "$0"
        exit 0
        ;;
      *) echo "Unknown option: $arg" >&2; exit 2 ;;
    esac
  done
fi

detect_admin_group() {
  if getent group wheel >/dev/null 2>&1; then
    echo "wheel"
  elif getent group sudo >/dev/null 2>&1; then
    echo "sudo"
  else
    id -gn
  fi
}

find_rnnoise_so() {
  for p in /usr/lib/ladspa/librnnoise_ladspa.so \
           /usr/lib64/ladspa/librnnoise_ladspa.so \
           /usr/lib/x86_64-linux-gnu/ladspa/librnnoise_ladspa.so; do
    [[ -f "$p" ]] && { echo "$p"; return; }
  done
  echo "/usr/lib/ladspa/librnnoise_ladspa.so"
}

has_lsp_lv2() {
  for d in /usr/lib/lv2/lsp-plugins.lv2 \
           /usr/lib64/lv2/lsp-plugins.lv2 \
           /usr/lib/x86_64-linux-gnu/lv2/lsp-plugins.lv2; do
    [[ -d "$d" ]] && return 0
  done
  return 1
}

build_rust() {
  if (( BUILT_RUST )); then return; fi
  if ! command -v cargo >/dev/null 2>&1; then
    echo "ERROR: cargo (Rust toolchain) is required to build redmi-ctrl, redmi-ambient, and redmi-keysd." >&2
    exit 1
  fi
  echo "==> Building zero-dependency Rust binaries (redmi-ctrl, redmi-ambient, redmi-keysd)..."
  (cd "$ROOT/rust" && cargo build --release)
  BUILT_RUST=1
}

install_cli() {
  build_rust
  install -d "$HOME/.local/bin"
  install -m 0755 "$ROOT/rust/target/release/redmi-ctrl" "$HOME/.local/bin/redmi-ctrl"
}

if (( DO_KERNEL )); then
  if ! command -v dkms >/dev/null 2>&1; then
    echo "ERROR: dkms is required for --kernel (install dkms and your kernel headers first)." >&2
    exit 1
  fi
  ADMIN_GRP="$(detect_admin_group)"
  echo "==> Installing redmi_tm2409 DKMS kernel module & power rules (group=$ADMIN_GRP, requires sudo)..."
  sudo install -m 0644 "$ROOT/kernel/blacklist-bitland-mifs-wmi.conf" /etc/modprobe.d/blacklist-bitland-mifs-wmi.conf
  sudo modprobe -r bitland_mifs_wmi 2>/dev/null || true
  sudo modprobe -r redmi_tm2409 2>/dev/null || true

  if sudo dkms status redmi-tm2409/1.0 2>/dev/null | grep -q redmi-tm2409; then
    sudo dkms remove redmi-tm2409/1.0 --all || true
  fi
  sudo rm -rf /usr/src/redmi-tm2409-1.0
  sudo install -d -m 0755 /usr/src/redmi-tm2409-1.0
  sudo install -m 0644 "$ROOT/kernel/redmi_tm2409.c" "$ROOT/kernel/Makefile" "$ROOT/kernel/dkms.conf" /usr/src/redmi-tm2409-1.0/
  sudo dkms add redmi-tm2409/1.0
  sudo dkms build redmi-tm2409/1.0
  sudo dkms install redmi-tm2409/1.0
  printf 'redmi_tm2409\nredmi_wmi\n' | sudo tee /etc/modules-load.d/redmi-tm2409.conf >/dev/null
  sudo modprobe redmi_tm2409

  sudo modprobe -r redmi_wmi 2>/dev/null || true
  sudo modprobe redmi_wmi 2>/dev/null || true

  sed "s/wheel/$ADMIN_GRP/g" "$ROOT/kernel/99-redmi-tm2409.rules" | sudo tee /etc/udev/rules.d/99-redmi-tm2409.rules >/dev/null
  sed "s/wheel/$ADMIN_GRP/g" "$ROOT/kernel/redmi-tm2409.conf" | sudo tee /etc/tmpfiles.d/redmi-tm2409.conf >/dev/null
  sudo install -m 0644 "$ROOT/kernel/redmi-power-opt.conf" /etc/tmpfiles.d/redmi-power-opt.conf
  sudo udevadm control --reload-rules
  sudo udevadm trigger --subsystem-match=platform --sysname-match=redmi_tm2409 || true
  sudo systemd-tmpfiles --create /etc/tmpfiles.d/redmi-tm2409.conf /etc/tmpfiles.d/redmi-power-opt.conf || true
  sudo systemctl restart power-profiles-daemon.service 2>/dev/null || true
  echo "    redmi_tm2409 installed."
fi

if (( DO_KEYS )); then
  echo "==> Installing Rust redmi-keysd hotkey & Mic-Mute LED daemon (requires sudo)..."
  build_rust
  sudo install -d -m 0755 /usr/local/libexec
  sudo install -m 0755 "$ROOT/rust/target/release/redmi-keysd" /usr/local/libexec/redmi-keysd
  sudo install -m 0644 "$ROOT/kernel/redmi-settings-key.service" /etc/systemd/system/redmi-settings-key.service
  sudo systemctl daemon-reload
  sudo systemctl enable redmi-settings-key.service
  sudo systemctl restart redmi-settings-key.service
  echo "    redmi-keysd active."
fi

if (( DO_AUDIO )); then
  echo "==> Installing PipeWire Dolby-calibrated speaker tuning & AI mic service..."
  if ! has_lsp_lv2; then
    echo "    NOTE: lsp-plugins-lv2 is required (Arch: sudo pacman -S lsp-plugins-lv2; Fedora: sudo dnf install lsp-plugins-lv2; Ubuntu: sudo apt install lsp-plugins-lv2)"
  fi
  install_cli
  install -d "$HOME/.local/share/redmi-control" "$HOME/.config/redmi-control" "$HOME/.config/systemd/user"
  "$HOME/.local/bin/redmi-ctrl" gen-ir
  install -m 0644 "$ROOT/audio/redmi-dolby.service" "$HOME/.config/systemd/user/redmi-dolby.service"
  RNNOISE_SO="$(find_rnnoise_so)"
  # Keep the microphone chosen for noise removal.
  AI="$HOME/.config/redmi-control/ai-mic-pipewire.conf"
  MIC=$(sed -n 's/^ *target\.object *= *"\([A-Za-z0-9._:+-]*\)".*/\1/p' "$AI" 2>/dev/null | head -1 || true)
  sed -e "s|/usr/lib/ladspa/librnnoise_ladspa.so|$RNNOISE_SO|g" -e "${MIC:+s|\(target\.object *= *\)\"[^\"]*\"|\1\"$MIC\"|}" "$ROOT/audio/ai-mic-pipewire.conf" > "$AI.new"
  mv "$AI.new" "$AI"
  install -m 0644 "$ROOT/audio/redmi-ai-mic.service" "$HOME/.config/systemd/user/redmi-ai-mic.service"
  WPD="${XDG_DATA_HOME:-$HOME/.local/share}/wireplumber/scripts"; WPC="${XDG_CONFIG_HOME:-$HOME/.config}/wireplumber/wireplumber.conf.d"
  install -d "$WPD" "$WPC"
  install -m 0644 "$ROOT/audio/wireplumber/redmi-dolby.lua" "$WPD/"
  install -m 0644 "$ROOT/audio/wireplumber/60-redmi-dolby.conf" "$WPC/"
  install -Dm 0755 "$ROOT/audio/bin/omarchy-audio-tuning" "${XDG_DATA_HOME:-$HOME/.local/share}/redmi-control/bin/omarchy-audio-tuning"
  systemctl --user daemon-reload
  systemctl --user restart wireplumber.service
  systemctl --user enable redmi-dolby.service
  "$HOME/.local/bin/redmi-ctrl" audio-apply || echo "    NOTE: the speaker tuning did not start; see: systemctl --user status redmi-dolby"
  systemctl --user try-restart redmi-ai-mic.service 2>/dev/null || true
  echo "    PipeWire speaker tuning enabled + AI mic service ready."
fi

if (( DO_AMBIENT )); then
  echo "==> Installing Rust ambient light / True Tone / Smart AC daemon..."
  install_cli
  install -d "$HOME/.local/bin" "$HOME/.config/systemd/user"
  install -m 0755 "$ROOT/rust/target/release/redmi-ambient" "$HOME/.local/bin/redmi-ambient"
  install -m 0644 "$ROOT/ambient/redmi-ambient.service" "$HOME/.config/systemd/user/redmi-ambient.service"
  systemctl --user daemon-reload
  systemctl --user enable redmi-ambient.service
  systemctl --user restart redmi-ambient.service
  echo "    redmi-ambient.service active."
fi

if (( DO_OMARCHY )); then
  echo "==> Installing Omarchy top-bar Control Center plugin (tad.redmi)..."
  install_cli
  PLUG="$HOME/.config/omarchy/plugins/tad.redmi"
  install -d "$PLUG/i18n"
  install -m 0644 "$ROOT/omarchy/tad.redmi/manifest.json" "$ROOT/omarchy/tad.redmi/"*.qml "$PLUG/"
  install -m 0644 "$ROOT/omarchy/tad.redmi/i18n/"*.json "$PLUG/i18n/"
  HYPR="$HOME/.config/hypr/hyprland.lua"
  if [[ -f "$HYPR" ]]; then
    "$HOME/.local/bin/redmi-ctrl" display-apply || true
    if [[ -f "${HYPR%/*}/redmi-display.lua" ]] && ! grep -q 'require("hypr.redmi-display")' "$HYPR"; then
      printf '\nrequire("hypr.redmi-display")\n' >> "$HYPR"
    fi
  fi
  if command -v omarchy >/dev/null 2>&1; then
    omarchy bar put tad.redmi --section right 2>/dev/null || true
    omarchy restart shell 2>/dev/null || true
  fi
  BIND="$HOME/.config/hypr/bindings.lua"
  if [[ -f "$BIND" ]] && ! grep -q 'redmi-control/bin:.*omarchy-audio-output-switch' "$BIND"; then
    cat >> "$BIND" <<'LUA'

-- Shift+Mute: go to the next sound output. The laptop's own speakers and their
-- Dolby sound count as one (see redmibook-pro-16-2025-linux, audio/bin).
hl.unbind("SHIFT + XF86AudioMute")
o.bind("SHIFT + XF86AudioMute", "Switch audio output", "PATH=$HOME/.local/share/redmi-control/bin:$PATH omarchy-audio-output-switch", { locked = true })
LUA
  fi
  echo "    Omarchy plugin installed to $PLUG."
fi

echo "Done!"
