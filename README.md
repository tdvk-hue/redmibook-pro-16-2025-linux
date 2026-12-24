# REDMI Book Pro 16 2025 (TM2409) — Linux Hardware, Audio, Display & Control Center

Complete Linux hardware support, acoustic speaker tuning, 10-bit Display P3/VRR configuration, live ambient light / True Tone daemon, and an Omarchy top-bar Control Center for the **Xiaomi REDMI Book Pro 16 2025** (model **`TM2409`**, subsystem **`1d72:2409`**, Intel Core Ultra 7 255H Arrow Lake-H, Arc 140T, Realtek ALC256, Tianma `TL160MDMP03` 3072×1920 165 Hz).

Works on **any Linux distribution** (Arch, Omarchy, Fedora, Ubuntu) — the kernel driver, PipeWire speaker DSP, ambient sensor daemon, and `redmi-ctrl` CLI are desktop-agnostic, with a native [Omarchy](https://omarchy.org/) / Quickshell top-bar Control Center included.

<p align="center">
  <img src="docs/control-center.png" alt="REDMI Book Pro 16 2025 4-Tab Control Center" width="840">
</p>

---

## Problems This Solves

If you installed Linux on a **REDMI Book Pro 16 2025 (`TM2409`)**, you've likely hit some or all of these:

| Symptom / Error on Linux | Root Cause | Fix Included Here |
|---|---|---|
| **Suspend / sleep fails** (`bitland_mifs_wmi_suspend ... returns -22`, laptop drains battery with lid closed) | Upstream `bitland-mifs-wmi` binds to `B60BFB48-3E5B-49E4-A0E9-8CFFE1B3434B` using TongFang gaming-laptop command IDs, not Xiaomi TM2409's command table. `platform_profile` GET (`CMD 0x08`) returns `0x09` (`> 3`), returning `-EINVAL` (`-22`) and aborting `s2idle`. | Blacklists `bitland_mifs_wmi` and replaces it with **`redmi_tm2409`** (DKMS), implementing TM2409's exact MiInterface (`WMAA`) protocol. |
| **`platform_profile: Failed to get profile for handler bitland-mifs-wmi`** (stuck in Performance mode on battery) | Same `CMD 0x08` mismatch (`bitland-mifs-wmi` expects 0-indexed `0..3`; TM2409 uses `0x01..0x0A`). | Native `platform_profile` + `perf_mode` sysfs (**Balanced / Turbo / Extreme**) that plays cleanly with `power-profiles-daemon`. |
| **`leds bitland-mifs-wmi::kbd_backlight: Setting an LED's brightness failed (-95)`** & dead `hwmon` fans | `bitland-mifs-wmi` probes RGB keyboard (`CMD 0x12`), fan (`0x0D`), and dGPU MUX (`0x09`) commands that do not exist on TM2409 (`0xE0` unsupported). | Clean probe-first driver; no phantom broken sysfs/hwmon devices. |
| **Microphone mute LED on keyboard never lights up & Mic-Mute key ignored** | Mic-Mute key emits WMI payload `8449`/`73985` (dropped by `redmi-wmi`), and ALSA's `audio-micmute` trigger glitches on Intel SOF DMIC capture. | `redmi_tm2409` exposes **`redmi::micmute`** (`CMD 0x0A sub 0x05`) with no broken ALSA trigger; Rust **`redmi-keysd`** (`--keys`) provides zero-loop bidirectional sync between the physical key, PipeWire, OSD, and hardware LED. |
| **Built-in speakers sound thin, flat, and quiet compared to Windows** | On Windows, 100% of the speaker sound comes from Xiaomi/Dolby's 20-band speaker calibration EQ, `<850 Hz` dynamic bass protection, and loudness limiter for `ALC256` (`1d72:2409`). Linux plays raw flat audio. | Native **PipeWire `filter-chain`** (`redmi-dolby.service`) with 48 kHz minimum-phase FIR EQ + LSP multiband bass protection + lookahead limiter. **Speakers only** — headphones, Bluetooth, and HDMI stay untouched. |
| **Screen defaults to 8-bit sRGB with no refresh/gamut control** | Tianma `TL160MDMP03` is a native **10-bit Display P3, 165 Hz, VRR** panel, but Linux defaults to 8-bit color. | Live switching between **10-bit Vivid P3** (`vivid`, default) and **10-bit Accurate sRGB** (`edid`), **120 / 165 Hz**, and **VRR** (Hyprland). |
| **Ambient light & color-temperature sensor unused** | The Intel ISH HID sensor (`iio:device1`) already exposes live lux (`in_illuminance_raw`) and ambient Kelvin (`in_colortemp_raw`) on Linux, but nothing reads it. | Rust **`redmi-ambient.service`**: automatic brightness (with manual-override offset memory), Apple-style **True Tone** via `hyprsunset`, **Eye Care** (4000 K), and **Smart AC/Battery** auto-switching (**165 Hz + balanced** on AC ↔ **120 Hz + power-saver** on battery). |

---

## Components

```
├── rust/       Zero-dependency Rust workspace:
│               - redmi-ctrl    (sub-ms direct Hyprland IPC, live PipeWire Dolby DSP, 48 kHz FFT FIR generator)
│               - redmi-ambient (~2.8 MB RSS daemon: Intel ISH Auto-Brightness, True Tone, Eye Care, Smart AC/Bat)
│               - redmi-keysd   (~2.5 MB RSS root daemon: WMI Settings/Screenshot/Mic-Mute keys & LED sync)
├── kernel/     redmi_tm2409 DKMS driver, bitland_mifs_wmi blacklist, udev, PCIe ASPM & key service units
├── audio/      PipeWire Dolby speaker service + RNNoise AI mic noise cancellation config & service
├── ambient/    redmi-ambient.service systemd user unit
├── omarchy/    tad.redmi — Omarchy / Quickshell 4-tab top-bar Control Center plugin (EN + NB/NO)
├── install.sh  Modular installer (--kernel, --keys, --audio, --ambient, --omarchy, or --all)
└── uninstall.sh
```

---

## Requirements

- **Rust CLI & daemons:** `cargo` / `rustc` (zero external crate dependencies — compiles offline in ~2 seconds!)
- **Kernel driver (`--kernel`):** **Linux >= 6.14**, `dkms` + kernel headers (`linux-headers` / `linux-omarchy-headers` / `kernel-devel`)
- **Dolby-calibrated speaker DSP & AI Mic (`--audio`):** PipeWire + `lsp-plugins-lv2` (+ optional `noise-suppression-for-voice` for RNNoise AI Mic)
- **Ambient daemon (`--ambient`):** `brightnessctl`, and `hyprsunset` (for True Tone / Eye Care / manual warmth on Hyprland)
- **Top-bar Control Center (`--omarchy`):** [Omarchy](https://omarchy.org/) shell (Quickshell)

---

## Installation

Clone and run the modular installer:

```bash
git clone https://github.com/tdvk-hue/redmibook-pro-16-2025-linux.git
cd redmibook-pro-16-2025-linux

# Install everything (Arch / Omarchy):
sudo pacman -S --needed rust lsp-plugins-lv2 noise-suppression-for-voice dkms
./install.sh --all

# Or pick only what you need (e.g. Fedora / GNOME / Sway):
./install.sh --kernel --audio
```

To uninstall:

```bash
./uninstall.sh                 # user services, CLI, audio DSP, Omarchy plugin
./uninstall.sh --with-kernel   # also remove the DKMS kernel driver
```

---

## CLI Usage (`redmi-ctrl`)

Everything the Control Center does is also available from the command line (no `sudo` required once installed, for users in the `wheel` group):

```bash
redmi-ctrl status                         # JSON telemetry (temp, mode, audio, display, lux/K, limit)

# Xiaomi hardware performance modes (CMD 0x08)
redmi-ctrl perf balanced                  # Balanced (0x02)
redmi-ctrl perf turbo                     # Turbo (0x03)
redmi-ctrl perf extreme                   # Extreme / Full Speed (0x04)

# PipeWire speaker tuning (built-in speakers only; headphones/BT untouched; ~38 ms live switching)
redmi-ctrl audio dynamic                  # Default balanced + dynamic bass protection
redmi-ctrl audio music                    # Pure 20-band calibration + 2-band music MBC
redmi-ctrl audio movie                    # Warm low-end + vocal lift + Volmax punch
redmi-ctrl audio voice                    # Flat bass, boosted speech clarity
redmi-ctrl audio off                      # Raw speaker output (great for A/B testing)
redmi-ctrl audio-tune 2.0 1.0 max         # Live Bass (-4..+4 dB), Clarity (-4..+4 dB), Volmax (low|normal|max)
redmi-ctrl audio-reset                    # Reset live Bass/Clarity/Volmax trim to neutral
redmi-ctrl volume 60                      # Set speaker volume (targets physical sink cleanly)
redmi-ctrl mute-toggle                    # Toggle speaker mute (synced with keyboard Mute key)
redmi-ctrl mic-toggle                     # Toggle mic mute (synced with keyboard Mic-Mute LED)
redmi-ctrl ai-mic 1                       # Real-time RNNoise AI mic noise cancellation (requires noise-suppression-for-voice)
redmi-ctrl auto-ac 1                      # Smart AC/Battery auto-switch (165 Hz + Balanced on AC <-> 120 Hz + Power-Saver on battery)

# Display (Hyprland / Tianma TL160MDMP03 10-bit panel)
redmi-ctrl brightness 75                  # Set panel brightness (4–100%)
redmi-ctrl temp 4500                      # Manual screen color temperature (3000–6400 K, 6500 = neutral)
redmi-ctrl display-hz 165                 # 120 or 165
redmi-ctrl display-color vivid            # vivid (10-bit native P3) | edid (10-bit clamped sRGB)
redmi-ctrl display-vrr 0                  # 0 (Off, default) | 2 (Fullscreen) | 1 (Always)

# Ambient sensor (Intel ISH iio:device1)
redmi-ctrl ambient auto_brightness 1      # Automatic brightness (learns manual offset)
redmi-ctrl ambient true_tone 1            # Adapts screen Kelvin to room lighting
redmi-ctrl ambient eye_care 1             # Warm 4000 K reading filter

# Hardware battery charge limit (uses BAT0 charge_control_end_threshold; on TM2409 requires an external charge-limit module such as redmi_charge_limit)
redmi-ctrl charge-limit 70                # 60 | 70 | 80 | 90 | 100 (Off)
redmi-ctrl top-up-once                    # Charge to 100% once, then restore limit
redmi-ctrl touchpad 0                     # Disable / enable touchpad
redmi-ctrl stay-awake 1                   # Keep screen & system awake
```

---

## Hardware Compatibility Notes (`REDMI Book Pro 16 2025` / `TM2409`)

Tested on kernel **7.3.10** (Arch / Omarchy, BIOS `RMAAR6B0P0707`):

- **CPU / iGPU:** Intel Core Ultra 7 255H (Arrow Lake-H) + Arc 140T (`8086:7d51`) — works out of the box (`i915`, GuC/HuC/DMC, `thermald`, `intel_lpmd`)
- **Display:** Tianma `TL160MDMP03` 3072×1920 @ 165 Hz / 120 Hz, 10-bit Display P3, VRR, ~500 nits DPCD backlight — full support via `redmi-ctrl`
- **Audio:** Intel Arrow Lake SOF (`8086:7728`) + Realtek `ALC256` (`10ec:0256`, `1d72:2409`) + 4-ch DMIC — works out of the box + full speaker DSP tuning included here
- **Wi-Fi / BT:** Intel Arrow Lake CNVi Wi-Fi (`8086:7740`) + AX201 Bluetooth (`8087:0026`) — works out of the box
- **Fingerprint:** Goodix MOC `27c6:689a` — works via `fprintd` + `libfprint` (`goodixmoc`)
- **Ambient Light + Color Temp:** Intel ISH HID (`iio:device0` / `iio:device1`) — works out of the box + daemon included here
- **Webcam:** SunplusIT `2b7e:c817` — works out of the box (`uvcvideo`, 1080p@30)
- **WMI / Power Modes / Suspend / Mic-Mute LED:** Fixed by `kernel/redmi_tm2409.c` in this repo

### TM2409 WMI Protocol Reference (`\_SB.PC00.WMID.WMAA`)

For kernel developers working on upstreaming Xiaomi/Bitland MIFS quirks:

- Envelope: 32-byte buffer `{0x00, OP, 0x00, CMD, ARG1, 0x00, ARG2, ...}` (`OP = 0xFA` GET, `0xFB` SET; reply `out[1] == 0x80` OK, `0xE0` unsupported)
- `CMD 0x08` — Performance mode (`out[4]`): `0x01` Quiet, `0x02` Balanced, `0x03` Turbo, `0x04` Extreme, `0x05` Smart, `0x09` Smart-Quiet, `0x0A` Smart-Balanced
- `CMD 0x0A, sub 0x05` — Mic-mute LED (`out[6]`): `0x00` muted (LED on), `0x01` unmuted (LED off)
- `CMD 0x10, sub 0x02` — Battery charge limit (`0x00` off, `0x04` 90%, `0x01` 80%, `0x05` 70%, `0x06` 60%, `0x07` 50%, `0x08` 40%)
- `CMD 0x10, sub 0x03` — High-wattage AC check (`out[6] == 1`)
- WMI event `46C93E13` payloads: `75009` (`0x12501`, Settings key), `257` (`0x0101`, Screenshot), `8449` (`0x002101`, Mic-Mute ON), `73985` (`0x012101`, Mic-Mute OFF)

---

## License

GPL-2.0 — see [LICENSE](LICENSE).
