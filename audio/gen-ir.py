#!/usr/bin/env python3
"""Generate 48 kHz minimum-phase FIR impulse responses for REDMI Book Pro 16 2025
(TM2409 / Realtek ALC256, subsystem 1d72:2409) speaker calibration.

Uses pure Python stdlib (no NumPy/SciPy required). Outputs 32-bit float IEEE WAV
files ready for PipeWire's built-in convolver module.
"""
import cmath
import math
import os
import struct

SR = 48000
N = 2048
TAPS = 1024
OUT_DIR = os.path.expanduser("~/.local/share/redmi-control")

# 20-band speaker frequency-response correction @ 48 kHz for TM2409 ALC256 speakers
FREQS = [
    47, 141, 234, 328, 469, 656, 844, 1031, 1313, 1688,
    2250, 3000, 3750, 4688, 5813, 7125, 9000, 11250, 13875, 19688,
]
MAIN_DB = [
    5.0, 8.0, 8.0, 6.0, 1.0, -1.0, 0.0, 0.0, 3.0, 3.0,
    2.0, 0.0, 0.0, 3.0, 3.0, 4.0, 6.0, 9.0, 8.0, 6.0,
]
VOICE_DB = [
    0.0, 0.0, 0.0, 0.0, 6.0, 1.0, 0.0, 0.0, 3.0, 3.0,
    2.0, 0.0, 0.0, 3.0, 3.0, 4.0, 0.0, 0.0, 0.0, 0.0,
]
MOVIE_DB = [
    g + d for g, d in zip(MAIN_DB, [
        0.5, 1.0, 0.5, 0.0, 0.0, 0.0, 0.0, 0.5, 1.0, 1.0,
        1.0, 0.5, 0.0, 0.5, 0.5, 0.5, 0.0, 0.0, 0.0, 0.0,
    ])
]
MUSIC_DB = list(MAIN_DB)


def fft(a):
    n = len(a)
    if n <= 1:
        return a
    even = fft(a[0::2])
    odd = fft(a[1::2])
    out = [0j] * n
    half = n // 2
    for k in range(half):
        w = cmath.exp(-2j * math.pi * k / n) * odd[k]
        out[k] = even[k] + w
        out[k + half] = even[k] - w
    return out


def ifft(a):
    n = len(a)
    conj = [x.conjugate() for x in a]
    res = fft(conj)
    return [x.conjugate() / n for x in res]


def interp_db(freq, freqs, gains, hpf_hz):
    if freq <= 0.0:
        return -60.0
    ratio = hpf_hz / freq
    hpf_db = -10.0 * math.log10(1.0 + ratio ** 4)
    lf = math.log(freq)
    if freq <= freqs[0]:
        eq_db = gains[0]
    elif freq >= freqs[-1]:
        eq_db = gains[-1] * max(0.0, (SR / 2.0 - freq) / (SR / 2.0 - freqs[-1]))
    else:
        eq_db = 0.0
        for i in range(len(freqs) - 1):
            if freqs[i] <= freq <= freqs[i + 1]:
                t = (lf - math.log(freqs[i])) / (math.log(freqs[i + 1]) - math.log(freqs[i]))
                t = 0.5 * (1.0 - math.cos(math.pi * t))
                eq_db = gains[i] * (1.0 - t) + gains[i + 1] * t
                break
    return eq_db + hpf_db


def make_minphase_ir(gains, hpf_hz=55.0, headroom_db=-6.0):
    log_mag = [0.0] * N
    for k in range(N // 2 + 1):
        f = k * SR / N
        db = max(-60.0, min(12.0, interp_db(f, FREQS, gains, hpf_hz) + headroom_db))
        val = db * math.log(10.0) / 20.0
        log_mag[k] = val
        if 0 < k < N // 2:
            log_mag[N - k] = val

    cep = [x.real for x in ifft([complex(v, 0.0) for v in log_mag])]
    cep_mp = [0.0] * N
    cep_mp[0] = cep[0]
    for k in range(1, N // 2):
        cep_mp[k] = 2.0 * cep[k]
    cep_mp[N // 2] = cep[N // 2]

    spec = [cmath.exp(x) for x in fft([complex(v, 0.0) for v in cep_mp])]
    h = [x.real for x in ifft(spec)][:TAPS]

    fade = 64
    for i in range(fade):
        w = 0.5 * (1.0 + math.cos(math.pi * i / fade))
        h[TAPS - fade + i] *= w
    return h


def write_wav(path, samples):
    n = len(samples)
    data = struct.pack(f"<{n}f", *samples)
    fmt_chunk = struct.pack("<HHIIHH", 3, 1, SR, SR * 4, 4, 32)
    with open(path, "wb") as f:
        f.write(b"RIFF")
        f.write(struct.pack("<I", 4 + 8 + len(fmt_chunk) + 8 + len(data)))
        f.write(b"WAVE")
        f.write(b"fmt ")
        f.write(struct.pack("<I", len(fmt_chunk)))
        f.write(fmt_chunk)
        f.write(b"data")
        f.write(struct.pack("<I", len(data)))
        f.write(data)


def main():
    os.makedirs(OUT_DIR, exist_ok=True)
    write_wav(os.path.join(OUT_DIR, "ir-dynamic.wav"), make_minphase_ir(MAIN_DB, hpf_hz=55.0, headroom_db=-6.0))
    write_wav(os.path.join(OUT_DIR, "ir-music.wav"), make_minphase_ir(MUSIC_DB, hpf_hz=55.0, headroom_db=-6.0))
    write_wav(os.path.join(OUT_DIR, "ir-movie.wav"), make_minphase_ir(MOVIE_DB, hpf_hz=55.0, headroom_db=-6.0))
    write_wav(os.path.join(OUT_DIR, "ir-voice.wav"), make_minphase_ir(VOICE_DB, hpf_hz=85.0, headroom_db=-6.0))
    flat = [0.0] * TAPS
    flat[0] = 1.0
    write_wav(os.path.join(OUT_DIR, "ir-flat.wav"), flat)
    print("Generated 5 speaker FIR impulse responses in", OUT_DIR)


if __name__ == "__main__":
    main()
