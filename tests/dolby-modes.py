#!/usr/bin/env python3
"""Measure every speaker sound mode offline, in a private PipeWire with no real
sound card: python3 tests/dolby-modes.py [redmi-ctrl] [name=other.conf ...]
Extra .conf files (an older chain) are measured beside the modes, not judged.
Its parts run at once, each in a PipeWire of its own. Takes about a minute and never
touches the running sound system."""
import array, contextlib, io, json, math, multiprocessing, os, random, re, shutil, signal, socket, struct, subprocess, sys, tempfile, threading, time

SR = 48000
ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
CTRL = next((a for a in sys.argv[1:] if "=" not in a), ROOT + "/rust/target/release/redmi-ctrl")
EXTRA = dict(a.split("=", 1) for a in sys.argv[1:] if "=" in a)
MODES = ["dynamic", "movie", "music", "game", "voice", "course", "personal", "off"]
NODE = "redmi_dolby_speaker"
OUT = "redmi_speaker_tuning_out"
EQ_BANDS = [32, 64, 125, 250, 500, 1000, 2000, 4000, 8000, 16000]
SPK = "alsa_output.pci-0000_00_1f.3-platform-skl_hda_dsp_generic.HiFi__Speaker__sink"

# From Xiaomi's DAX3 file (1D72:2409, internal_speaker), 1/16 dB.
BANDS = [47, 141, 234, 328, 469, 656, 844, 1031, 1313, 1688, 2250, 3000, 3750, 4688, 5813, 7125, 9000, 11250, 13875, 19688]
MAIN = [80, 128, 128, 96, 16, -16, 0, 0, 48, 48, 32, 0, 0, 48, 48, 64, 96, 144, 128, 96]
VOICE = [0, 0, 0, 0, 96, 16, 0, 0, 48, 48, 32, 0, 0, 48, 48, 64, 0, 0, 0, 0]
IEQ = [157, 167, 218, 218, 203, 188, 192, 192, 205, 213, 218, 209, 193, 159, 134, 97, 71, 22, -90, -283]
LIMITS = [-144, -160, -192, -240, -208, -144, -192]
# What the modes add on top, for the low-level check: volmax, leveler lift, dialogue bell.
STATIC = {"dynamic": (5, 5, 1), "movie": (6, 6.25, 1), "music": (5, 0, 0), "game": (6, 0, 0),
          "voice": (6, 0, 1.6), "course": (4, 0, 1), "personal": (6, 3.75, 2), "off": (0, 0, 0)}

def lin(d): return 10 ** (d / 20)
def db(x): return 20 * math.log10(max(x, 1e-9))
def rms(x): return math.sqrt(sum(v * v for v in x) / max(1, len(x)))
def peak(x): return max(max(x), -min(x))

def bell(f, g, f0=2800, q=0.6):
    a, w0, w = lin(g / 2), 2 * math.pi * f0 / SR, 2 * math.pi * f / SR
    al = math.sin(w0) / (2 * q)
    z = complex(math.cos(w), -math.sin(w))
    c = -2 * math.cos(w0)
    return db(abs(((1 + al * a) + c * z + (1 - al * a) * z * z) / ((1 + al / a) + c * z + (1 - al / a) * z * z)))

def expected(mode, i):
    if mode == "off": return 0.0
    vol, lift, speech = STATIC[mode]
    d = (VOICE if mode == "voice" else MAIN)[i] / 16 + IEQ[i] / 16 * {"dynamic": .05, "music": .04}.get(mode, 0)
    if mode == "music": d += 1 if i < 9 else 2  # mb-compressor makeup
    return d + vol + lift + bell(BANDS[i], speech)

def tone(x, f):
    """Amplitude of one frequency (Hann window)."""
    n, re_, im = len(x), 0.0, 0.0
    w, h = 2 * math.pi * f / SR, 2 * math.pi / n
    for k, v in enumerate(x):
        v *= 1 - math.cos(h * k)
        re_ += v * math.cos(w * k); im += v * math.sin(w * k)
    return 2 * math.hypot(re_, im) / n

def lowpass(x, f):
    a, s, t, out = 1 - math.exp(-2 * math.pi * f / SR), 0.0, 0.0, array.array("f")
    for v in x:
        s += a * (v - s); t += a * (s - t); out.append(t)
    return out

def music(secs):
    """Loud, dense stereo: kick, bass line, chords, panned noise; clipped like a hot master."""
    rnd, n = random.Random(7), int(secs * SR)
    l, r = array.array("f"), array.array("f")
    notes, chord = [55, 55, 65.4, 49], [220, 277.2, 329.6, 440, 880]
    nl = nr = 0.0
    for k in range(n):
        t = k / SR
        b = t % 0.5
        kick = math.sin(2 * math.pi * (48 * b + 6 * (1 - math.exp(-b * 30)))) * math.exp(-b * 9)
        f = notes[int(t) % 4]
        ph = (t * f) % 1
        bass = (2 * ph - 1) * 0.35
        pad = sum(math.sin(2 * math.pi * c * t + i) for i, c in enumerate(chord)) * 0.09
        wl, wr = rnd.uniform(-1, 1), rnd.uniform(-1, 1)
        nl += 0.35 * (wl - nl); nr += 0.35 * (wr - nr)
        hat = math.exp(-((t + 0.25) % 0.25) * 25)
        common = kick * 0.9 + bass + pad
        l.append(math.tanh(1.5 * (common + 0.16 * nl + 0.3 * wl * hat + pad * 0.5)) * 0.999)
        r.append(math.tanh(1.5 * (common + 0.16 * nr + 0.3 * wr * hat - pad * 0.3)) * 0.999)
    return l, r

def write_wav(path, l, r):
    a = array.array("f", bytes(8 * len(l)))
    a[0::2], a[1::2] = array.array("f", l), array.array("f", r)
    d = a.tobytes()
    with open(path, "wb") as f:
        f.write(b"RIFF" + struct.pack("<I", 36 + len(d)) + b"WAVEfmt " + struct.pack("<IHHIIHH", 16, 3, 2, SR, SR * 8, 8, 32))
        f.write(b"data" + struct.pack("<I", len(d)) + d)

def read_wav(path, ch):
    d = open(path, "rb").read()
    i = d.index(b"data") + 8
    a = array.array("f"); a.frombytes(d[i:i + (len(d) - i) // (4 * ch) * 4 * ch])
    return [a[c::ch] for c in range(ch)]

class Bench:
    def __init__(self):
        self.dir, self.procs = tempfile.mkdtemp(prefix="dolby-"), []
        d = self.dir
        shim = d + "/bin"; os.mkdir(shim); os.mkdir(d + "/rt", 0o700)
        # redmi-ctrl must not reach the real sound server or services from here.
        # Nor the battery, screen, power mode or bar of this computer.
        no = "exit 1"
        self.shim(pactl="echo 100%", systemctl="exit 0", omarchy=no, brightnessctl=no, powerprofilesctl=no, busctl=no,
                  hyprctl=no, hyprsunset=no, pkill=no, **{"omarchy-shell": no, "omarchy-osd": no, "notify-send": no})
        self.env = {"HOME": d, "PATH": f"{shim}:/usr/bin:/bin", "LC_ALL": "C", "XDG_RUNTIME_DIR": d + "/rt",
                    "PIPEWIRE_RUNTIME_DIR": d + "/rt", "DBUS_SESSION_BUS_ADDRESS": "unix:path=/nonexistent"}
        mods = ["protocol-native", "metadata", "spa-node-factory", "client-node", "client-device", "access",
                "adapter", "link-factory", "session-manager"]
        open(d + "/pw.conf", "w").write(
            "context.properties = { log.level = 0 core.daemon = true core.name = pipewire-0 default.clock.rate = 48000 }\n"
            "context.spa-libs = { audio.convert.* = audioconvert/libspa-audioconvert support.* = support/libspa-support }\n"
            "context.modules = [ " + " ".join(f"{{ name = libpipewire-module-{m} }}" for m in mods) + " ]\n"
            "context.objects = [ { factory = spa-node-factory args = { factory.name = support.node.driver "
            "node.name = Dummy-Driver node.group = pipewire.dummy priority.driver = 20000 } } ]\n")
        self.spawn("pipewire", "-c", d + "/pw.conf"); time.sleep(.6)
        self.spawn("wireplumber", "-p", "policy"); time.sleep(1.2)
        open(d + "/wire-src.conf", "w").write(
            "context.spa-libs = { audio.convert.* = audioconvert/libspa-audioconvert support.* = support/libspa-support }\n"
            "context.modules = [ " + " ".join(f"{{ name = libpipewire-module-{m} }}" for m in ("protocol-native", "client-node", "adapter")) +
            " { name = libpipewire-module-filter-chain args = { filter.graph = { nodes = [ { type = builtin label = copy name = c } ] }\n"
            f'capture.props = {{ node.name = "{NODE}" media.class = Audio/Sink audio.position = [ FL FR ] }}\n'
            f'playback.props = {{ node.name = "{OUT}" audio.position = [ FL FR ] }} }} }} ]\n')
        self.chain("wire", d + "/wire-src.conf")

    def shim(self, **commands):
        for name, line in commands.items():
            path = f"{self.dir}/bin/{name}"
            open(path, "w").write(f"#!/bin/sh\n{line}\n"); os.chmod(path, 0o755)

    def spawn(self, *cmd):
        p = subprocess.Popen(["nice", *cmd], env=self.env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        self.procs.append(p)
        return p

    def out(self, *cmd):
        return subprocess.run(cmd, env=self.env, capture_output=True, text=True).stdout

    def ctrl(self, *a):
        r = subprocess.run([CTRL, *a], env=self.env, capture_output=True, text=True)
        if r.returncode: raise SystemExit(f"redmi-ctrl {a}: {r.stderr}")

    def refuses(self, *a):
        return subprocess.run([CTRL, *a], env=self.env, capture_output=True).returncode != 0

    def status(self):
        return json.loads(self.out(CTRL, "status", "--fast"))

    def port(self, name):
        for _ in range(100):
            if name in self.out("pw-link", "-io").split("\n"): return
            time.sleep(.05)
        raise SystemExit("no port " + name)

    def chain(self, name, conf):
        """Start a copy of the chain under its own node name."""
        t = open(conf).read().replace(f'"{OUT}"', f'"{name}_out" node.autoconnect = false')
        t = re.sub(r"filter\.smart[^\n]*\n|target\.object[^\n]*\n|node\.linger[^\n]*\n", "\n", t.replace(f'"{NODE}"', f'"{name}"'))
        path = f"{self.dir}/{name}.conf"; open(path, "w").write(t)
        p = self.spawn("pipewire", "-c", path)
        self.port(name + "_out:output_FL")
        return p

    def id(self, name):
        cur = ""
        for line in self.out("pw-cli", "ls", "Node").split("\n"):
            m = re.match(r"\s*id (\d+),", line)
            if m: cur = m[1]
            elif f'node.name = "{name}"' in line: return cur

    def dropouts(self, name):
        """How often this node came too late, as pw-top counts it."""
        rows = [l.split() for l in self.out("pw-top", "-b", "-n", "2").split("\n")]
        return sum(int(w[8]) for w in rows[len(rows) // 2:] if len(w) > 9 and w[-1] == name and w[8].isdigit())

    def volume(self, name, d):
        self.out("pw-cli", "set-param", self.id(name), "Props", "{ channelVolumes = [ %f, %f ] }" % (lin(d), lin(d)))

    def play(self, names, l, r, during=None):
        """Play into every chain at once. Returns [L, R] per chain, from the first sample
        of the stimulus on, as an empty chain beside them lets it out: what PipeWire
        itself needs to pass sound along is not counted."""
        names = [*names, "wire"]
        n = 2 * len(names)
        aux = [f"AUX{i}" for i in range(n)]
        wav, out = self.dir + "/in.wav", self.dir + "/out.wav"
        write_wav(wav, l, r)
        rec = self.spawn("pw-record", "-P", "{ node.autoconnect=false node.name=rec }", "--rate", str(SR), "--channels", str(n),
                         "--channel-map", ",".join(aux), "--format", "f32", out)
        self.port("rec:input_AUX0")
        for i, name in enumerate(names):
            for c, ch in enumerate(("FL", "FR")): self.out("pw-link", f"{name}_out:output_{ch}", f"rec:input_AUX{2 * i + c}")
        ply = self.spawn("pw-play", "-P", "{ node.autoconnect=false node.name=ply }", wav)
        self.port("ply:output_FL")
        for c, ch in enumerate(("FL", "FR")):
            for name in names: self.out("pw-link", f"ply:output_{ch}", f"{name}:playback_{ch}")
        t = time.time()
        if during: during()
        time.sleep(max(0, len(l) / SR + .5 - (time.time() - t)))
        for p in (ply, rec): p.send_signal(signal.SIGINT); p.wait()
        chans = read_wav(out, n)
        start = next(k for k, v in enumerate(chans[-2]) if abs(v) > .05) - LEAD
        return {name: [c[start:] for c in chans[2 * i:2 * i + 2]] for i, name in enumerate(names)}

    def close(self):
        for p in reversed(self.procs):
            if p.poll() is None: p.terminate()
        for p in self.procs: p.wait()
        shutil.rmtree(self.dir, ignore_errors=True)

def clicks(y, n):
    """What a 300 Hz tone leaves after a high pass, three times over: only clicks."""
    hp = y[LEAD + SR // 4:n - 2400]
    for _ in range(3): hp = array.array("f", (v - q for v, q in zip(hp, lowpass(hp, 6000))))
    return hp[SR // 10:]  # without the filter's own start

def sine(n):
    x = [lin(-20) * math.sin(2 * math.pi * 300 * k / SR) * min(1, max(0, k - LEAD) / 480) for k in range(n)]
    x[LEAD] = .06  # start mark
    return x

LEAD = SR            # links are made while silence plays
checks = []
def check(name, ok, text):
    checks.append(ok); print(("ok    " if ok else "FAIL  ") + name + ": " + text, flush=True)

def cpu(p):
    f = open(f"/proc/{p.pid}/stat").read().rsplit(")", 1)[1].split()
    return (int(f[11]) + int(f[12])) / os.sysconf("SC_CLK_TCK")

def signals():
    """The test programme: [(name, start, end)] and its samples."""
    l, r, at = array.array("f", bytes(4 * LEAD)), array.array("f", bytes(4 * LEAD)), {}
    def add(name, a, b=None):
        at[name] = (len(l), len(l) + len(a)); l.extend(a); r.extend(a if b is None else b)
        pad = array.array("f", bytes(4 * SR // 5)); l.extend(pad); r.extend(pad)
    click = array.array("f", bytes(4 * SR // 10)); click[0] = .06
    add("click", click)
    n = SR * 3 // 2
    low = [sum(math.sin(2 * math.pi * f * k / SR + i * i) for i, f in enumerate(BANDS)) * lin(-62) for k in range(n)]
    add("low", low)
    for f in BANDS[:7] + [3000, 11250]:
        add(f"full{f}", [math.sin(2 * math.pi * f * k / SR) * min(1, k / 96) for k in range(SR // 2)])
    return l, r, at

def pin(chain):
    """Cost is judged at full clock: on an idle machine the same work is a larger share of
    a slower core. The chain gets a core, which a spinner keeps awake."""
    def top_clock(c):
        try: return int(open(f"/sys/devices/system/cpu/cpu{c}/cpufreq/cpuinfo_max_freq").read())
        except OSError: return 0
    core = max(os.sched_getaffinity(0), key=top_clock)
    for t in os.listdir(f"/proc/{chain.pid}/task"): os.sched_setaffinity(int(t), {core})
    return core

def spinner(b, core):
    return b.spawn("-n", "19", "taskset", "-c", str(core), "sh", "-c", "while :; do :; done")

def modes(b):
    procs = {}
    for m in MODES:
        b.ctrl("audio", m)
        procs[m] = b.chain(m, b.dir + "/.config/redmi-control/dolby-pipewire.conf")
    for name, conf in EXTRA.items(): procs[name] = b.chain(name, conf)
    names = list(procs)

    # Sound that is only the difference between left and right.
    s = [lin(-56) * (math.sin(2 * math.pi * 100 * k / SR) + math.sin(2 * math.pi * 3000 * k / SR)) for k in range(2 * SR)]
    s[LEAD] = .06
    side = b.play(names, s, [-v for v in s])
    l, r, at = signals()
    rec = b.play(names, l, r)
    part = lambda m, s, c=0, skip=.3: rec[m][c][at[s][0] + int((at[s][1] - at[s][0]) * skip):at[s][1]]
    for m in names:
        judge = check if m in MODES else (lambda n, ok, t: print("      " + n + ": " + t))
        a, z = at["click"][0], at["full11250"][1]
        apart = lambda i, j: max(abs(p - q) for p, q in zip(rec[m][0][i:j], rec[m][1][i:j]))
        gap = apart(a, z)
        judge(m + " left = right", gap < lin(-120), "identical samples" if gap == 0 else f"{db(gap):.0f} dBFS apart")
        if m == "off":
            d = next(k for k in range(2000) if abs(rec[m][0][a + k]) > .01)
            exact = all(rec[m][c][a + d:z] == src[a:z - d] for c, src in ((0, l), (1, r)))
            judge("off untouched", exact, f"bit for bit the input, {d / SR * 1000:.2f} ms later")
        got = [db(tone(part(m, "low"), f)) + 62 for f in BANDS]
        if m in MODES:
            err = [g - expected(m, i) for i, g in enumerate(got)]
            w = max(range(20), key=lambda i: abs(err[i]))
            judge(m + " curve", abs(err[w]) < 1, f"worst {err[w]:+.2f} dB at {BANDS[w]} Hz")
        else:
            print(f"      {m} curve: " + " ".join(f"{g:+.1f}" for g in got))
        k = max(range(2000), key=lambda k: abs(rec[m][0][a + k]))
        judge(m + " latency", k < 960, f"{k / SR * 1000:.2f} ms")
        bass, wide = (db(tone(side[m][0][LEAD + SR // 4:2 * SR], f)) + 56 - got_f for f, got_f in ((100, 0), (3000, got[11])))
        bass_mid = got[0] + (got[1] - got[0]) * math.log(100 / 47) / math.log(3)
        print(f"      {m} sides against centre: {bass - bass_mid:+.1f} dB at 100 Hz, {wide:+.1f} dB at 3 kHz")
        top = max(peak(rec[m][c][a:z]) for c in (0, 1))
        lev = [db(tone(part(m, f"full{f}", skip=.5), f)) for f in BANDS[:7]]
        if m != "off": judge(m + " full-scale tones", db(top) <= -.4, f"peak {db(top):.2f} dBFS")
        if m in MODES and m != "off":
            lim = [v / 16 for v in LIMITS]
            judge(m + " bass limits", all(g <= t + .2 for g, t in zip(lev, lim)),
                  " ".join(f"{f}:{g:.1f}/{t:.0f}" for f, g, t in zip(BANDS, lev, lim)))
        else:
            print(f"      {m} bass tones: " + " ".join(f"{f}:{g:.1f}" for f, g in zip(BANDS, lev)))

    # The same loud programme at three volumes, set on the node as the volume keys do.
    ml, mr = music(5)
    pad = array.array("f", bytes(4 * LEAD))
    res = {}
    for vol in (0, -13, -26):
        for m in names: b.volume(m, vol)
        x = b.play(names, pad + ml, pad + mr)
        for m in names:
            y = x[m][0][LEAD + SR:LEAD + 5 * SR]
            lo = lowpass(y[:2 * SR], 300)
            blocks = [rms(y[i:i + 2400]) for i in range(0, len(y), 2400)]
            res[m, vol] = dict(rms=db(rms(y)), peak=db(max(peak(x[m][0]), peak(x[m][1]))), blocks=blocks,
                               bal=db(rms(lo)) - db(rms([v - q for v, q in zip(y, lo)])))
    src = db(rms(ml[SR:]))
    print(f"\nloud programme: {src:.1f} dBFS RMS, crest {db(peak(ml)) - src:.1f} dB")
    for m in names:
        q, mid, full = (res[m, v] for v in (-26, -13, 0))
        held = [db(a) - db(c) - 26 for a, c in zip(full["blocks"], q["blocks"])]
        mean = sum(held) / len(held)
        sway = math.sqrt(sum((h - mean) ** 2 for h in held) / len(held))
        print(f"      {m}: gain at -26 dB {q['rms'] + 26 - src:+.1f}, at full volume {full['rms'] - src:+.1f} dB; "
              f"held back {-mean:.1f} dB, moving {sway:.2f} dB; crest {full['peak'] - full['rms']:.1f} dB")
        if m not in MODES:
            print(f"      {m} peak {full['peak']:.2f} dBFS, bass against the rest {q['bal']:.1f} / {mid['bal']:.1f} / {full['bal']:.1f} dB")
            continue
        if m != "off": check(m + " loud peak", full["peak"] <= -.4, f"{full['peak']:.2f} dBFS")
        check(m + " low volume", abs(q["bal"] - mid["bal"]) < 1, f"bass against the rest {q['bal']:.1f} dB at -26, {mid['bal']:.1f} at -13, {full['bal']:.1f} at full")
    for vol in (-26, -13, 0):
        # Off is the bare speakers, far below any mode, as on Windows.
        lv = {m: res[m, vol]["rms"] for m in MODES if m != "off"}
        hi, lo = max(lv, key=lv.get), min(lv, key=lv.get)
        check(f"level between modes at {vol} dB", lv[hi] - lv[lo] <= 6, f"largest step {lv[hi] - lv[lo]:.1f} dB ({lo} to {hi})")

def live(b):
    # Live switching through the real command, on the real node name.
    b.ctrl("audio", "dynamic")
    chain = b.chain(NODE, b.dir + "/.config/redmi-control/dolby-pipewire.conf")
    b.volume(NODE, -10); time.sleep(.2)
    core = pin(chain)
    order = ["movie", "music", "game", "voice", "course", "personal", "dynamic", "off", "dynamic"]
    used, when = [], []
    def switch():
        t0 = time.time() + LEAD / SR
        spin = spinner(b, core); time.sleep(.3)
        c, t = cpu(chain), time.time(); time.sleep(1.6)
        used.append((cpu(chain) - c) / (time.time() - t) * 100)
        spin.terminate()
        for m in order:
            when.append((time.time() - t0, m)); b.ctrl("audio", m); time.sleep(.5)
    n = int(11 * SR)
    x = sine(n)
    # A busy computer can make this low-priority copy miss its turn. That is no fault of the
    # fade, so a run with dropouts is done again.
    for attempt in range(4):
        before = b.dropouts(NODE); used.clear(); when.clear()
        y = b.play([NODE], x, x, switch)[NODE][0]
        late = b.dropouts(NODE) - before
        hp = clicks(y, n)
        steady, worst = peak(hp[:SR // 2]), peak(hp)
        if worst < lin(-60) or not late: break
        print(f"      dropouts: {late}, loudest {db(worst):.0f} dBFS; measuring again")
    check("switching clicks", worst < lin(-60), f"loudest {db(worst):.0f} dBFS (steady {db(steady):.0f}) on a {db(rms(y[2 * SR:3 * SR])) + 3:.0f} dBFS tone")
    if worst >= lin(-60):  # where
        at_ = max(range(len(hp)), key=lambda i: abs(hp[i])) + LEAD + SR // 4 + SR // 10 - LEAD
        print(f"      click {at_ / SR:.2f} s in, switches (s, mode):", " ".join(f"{t:.2f} {m}" for t, m in when))
    check("cpu", used[0] < 5, f"{used[0]:.1f} % of a core at full clock")
    # The volume keys, on the same tone.
    def keys():
        time.sleep(2)
        for v in (-14, -10, -30, -10): b.volume(NODE, v); time.sleep(.5)
    y = b.play([NODE], x[:5 * SR], x[:5 * SR], keys)[NODE][0]
    hp = clicks(y, 5 * SR)
    check("volume steps", peak(hp) < lin(-60), f"loudest click {db(peak(hp)):.0f} dBFS")
    many = [sum(math.sin(2 * math.pi * f * k / SR + i * i) for i, f in enumerate(BANDS)) * lin(-38) for k in range(SR // 2)]
    z = [0.0] * (LEAD - 1) + [.06] + many * 20
    for attempt in range(4):
        before = b.dropouts(NODE); when.clear()
        y, wire = (c[0] for c in b.play([NODE], z, z, switch).values())
        late = b.dropouts(NODE) - before
        lv = [db(rms(y[k:k + 2400])) for k in range(LEAD + SR // 4, n - 2400, 2400)]
        steps = [abs(p - q) for p, q in zip(lv, lv[1:])]
        if min(lv) > -60 and not late: break
        print(f"      dropouts: {late}, quietest 50 ms {min(lv):.0f} dBFS; measuring again")
    off = int(([t for t, m in when if m == "off"][-1] - .3) * 20)  # from here on: off and back
    check("off is off", abs(min(lv) - db(rms(z[2 * SR:3 * SR])) + 10) < .5, f"{min(lv) - db(rms(z[2 * SR:3 * SR])):.1f} dB at volume -10")
    if max(steps[:off]) > 3:
        print("      levels:", " ".join(f"{k / 20 + .25:.2f}:{v:.1f}" for k, v in enumerate(lv) if steps[max(0, k - 2):k + 2] and max(steps[max(0, k - 2):k + 2]) > 2.5), "| switches:", " ".join(f"{t:.2f} {m}" for t, m in when))
    check("switching level", max(steps[:off]) <= 3, f"fastest change {max(steps[:off]):.1f} dB in 50 ms between modes, {max(steps[off:]):.1f} dB to and from off")
    # A pause suspends the node: the volume must still be there after it.
    b.out("pw-cli", "send-command", b.id(NODE), "Suspend", "{ }"); time.sleep(.3)
    b.ctrl("audio", "off")
    y = b.play([NODE], x[:3 * SR], x[:3 * SR])[NODE][0]
    g = db(rms(y[2 * SR:2 * SR + 9600]) * math.sqrt(2)) + 20
    check("volume survives a pause", abs(g + 10) < .1, f"{g:.2f} dB, set to -10")

HARD = [6, 4, -3, 0, 5, -6, 2, 8, -4, 3]  # an equaliser with a bit of everything
UP = [12] * 10
def words(v): return [str(x) for x in v]

def settings(b):
    """The equaliser, the switches and the tones, each as a chain of its own."""
    procs, stat = {}, {}
    def add(name, *commands):
        for c in commands: b.ctrl(*c)
        stat[name] = b.status()
        procs[name] = b.chain(name, b.dir + "/.config/redmi-control/dolby-pipewire.conf")
    add("flat", ("audio-slot", "1"))
    add("eq", ("audio-slot", "2"), ("audio-eq", *words(HARD)))
    add("up", ("audio-eq", *words(UP)))
    add("down", ("audio-eq", *words([-12] * 10)))
    add("plain", ("audio-slot", "3"), *(("audio-switch", k, "0") for k in ("surround", "dialogue", "leveler")))
    tones = [("movie", "detailed"), ("game", "warm"), ("voice", "balanced"), ("course", "detailed"), ("music", "off")]
    for m, t in tones: add(m, ("audio", m), ("audio-tone", t))
    n, fs = SR * 3 // 2, sorted({*BANDS, *EQ_BANDS})
    low = [0.0] * LEAD + [sum(math.sin(2 * math.pi * f * k / SR + i * i) for i, f in enumerate(fs)) * lin(-66) for k in range(n)]
    low[LEAD - SR // 10] = .06
    # Lined up by the mark: the shift does not matter to a level.
    rec = b.play(list(procs), low, low)
    part = {m: rec[m][0][LEAD + SR // 2:LEAD + n] for m in procs}
    lifts = {**STATIC, "flat": STATIC["personal"], "eq": STATIC["personal"], "up": STATIC["personal"],
             "down": STATIC["personal"], "plain": (6, 0, 0)}
    for m in procs:
        # What the panel draws, plus the fixed gains, is what comes out.
        vol, lift, speech = lifts[m]
        if m == "music": vol = 5
        err = [db(tone(part[m], f)) + 66 - (c + vol + lift + bell(f, speech)) for f, c in zip(BANDS, stat[m]["audio_curve"])]
        w = max(range(20), key=lambda i: abs(err[i]))
        check(f"{m} plays the curve shown", abs(err[w]) < 1, f"worst {err[w]:+.2f} dB at {BANDS[w]} Hz" + (f" ({dict(tones)[m]})" if m in dict(tones) else ""))
    base = [db(tone(part["flat"], f)) for f in EQ_BANDS]
    for m, want in (("eq", HARD), ("up", UP), ("down", [-12] * 10)):
        err = [db(tone(part[m], f)) - v - g for f, v, g in zip(EQ_BANDS, base, want)]
        w = max(range(10), key=lambda i: abs(err[i]))
        check(f"{m}: each band does what its slider says", abs(err[w]) < .6, f"worst {err[w]:+.2f} dB at {EQ_BANDS[w]} Hz")

    # Every band at +12 dB, as loud as it gets.
    l, r, at = signals()
    y = b.play(["up", "flat"], l, r)
    tones_ = {m: [db(tone(y[m][0][at[f"full{f}"][0] + SR // 4:at[f"full{f}"][1]], f)) for f in BANDS[:7]] for m in y if m != "wire"}
    lim = [v / 16 for v in LIMITS]
    check("all bands +12: bass limits", all(g <= t + .2 for g, t in zip(tones_["up"], lim)), " ".join(f"{f}:{g:.1f}/{t:.0f}" for f, g, t in zip(BANDS, tones_["up"], lim)))
    ml, mr = music(5)
    pad = array.array("f", bytes(4 * LEAD))
    core = pin(procs["up"]); used = []
    def cost():
        spin = spinner(b, core); time.sleep(2)
        c, t = cpu(procs["up"]), time.time(); time.sleep(3)
        used.append((cpu(procs["up"]) - c) / (time.time() - t) * 100); spin.terminate()
    z = b.play(["up", "flat"], pad + ml, pad + mr, cost)
    top = max(peak(v[c]) for v in (y["up"], z["up"]) for c in (0, 1))
    check("all bands +12: peak", db(top) <= -.4, f"{db(top):.2f} dBFS")
    check("all bands +12: cpu", used[0] < 5, f"{used[0]:.1f} % of a core at full clock")
    loud = {m: db(rms(z[m][0][LEAD + SR:LEAD + 5 * SR])) for m in ("up", "flat")}
    print(f"      all bands +12: loud programme {loud['up'] - loud['flat']:+.1f} dB against flat")
    for p in procs.values(): p.terminate(); p.wait()

def drag(b):
    """A slider that is dragged, on the real node through the real command."""
    b.ctrl("audio-slot", "1")
    b.chain(NODE, b.dir + "/.config/redmi-control/dolby-pipewire.conf")
    b.volume(NODE, -20); time.sleep(.2)
    took = []
    def pull():
        time.sleep(1.8)
        calls, t = [], time.time()
        for i in range(60):  # 30 a second, all bands from bottom to top and back
            v = 12 - abs(i - 30) * .8
            calls.append(b.spawn(CTRL, "audio-eq", *words([round(v * 2) / 2] * 10)))
            time.sleep(max(0, t + (i + 1) / 30 - time.time()))
        t = time.time()
        for c in calls: c.wait()
        took.append(time.time() - t)
        b.ctrl("audio-eq", *words([0] * 4 + [12] + [0] * 5)); time.sleep(.6)
        b.ctrl("audio-eq", *words([0] * 4 + [-12] + [0] * 5)); time.sleep(.6)
        for k in ("surround", "dialogue", "leveler"): b.ctrl("audio-switch", k, "0"); time.sleep(.4)
        b.ctrl("audio-slot", "2"); time.sleep(.6)
        b.ctrl("audio", "movie"); time.sleep(.5)
        for t_ in ("detailed", "warm", "balanced", "off"): b.ctrl("audio-tone", t_); time.sleep(.4)
    n = 13 * SR
    x = sine(n)
    y = b.play([NODE], x, x, pull)[NODE][0]
    hp = clicks(y, n)
    check("dragging clicks", peak(hp) < lin(-60), f"loudest {db(peak(hp)):.0f} dBFS")
    lv = [db(rms(y[k:k + 2400])) for k in range(LEAD + SR // 4, n - 2400, 2400)]
    check("dragging level", max(abs(p - q) for p, q in zip(lv, lv[1:])) <= 12, f"fastest change {max(abs(p - q) for p, q in zip(lv, lv[1:])):.1f} dB in 50 ms, for sliders thrown 24 dB")
    check("dragging keeps up", took[0] < .5, f"{took[0] * 1000:.0f} ms after the last of 60 moves in 2 s")

    # Many at once, from several places: nothing is lost, and what plays is what is saved.
    b.ctrl("audio-slot", "3")
    calls = [b.spawn(CTRL, *c) for i in range(6) for c in (("audio-eq", *words([i] * 10)), ("audio-switch", "surround", "0"),
             ("audio-switch", "leveler", "0"), ("audio-auto", "0"))]
    ok = all(c.wait() == 0 for c in calls)
    b.ctrl("audio-eq", *words(HARD)); time.sleep(.3)
    st = b.status()
    conf = open(b.dir + "/.config/redmi-control/dolby-pipewire.conf").read()
    want = {k: float(v) for k, v in re.findall(r'name = (fade_\w+) control = \{ "Mult" = 0\.0 "Add" = (\S+) \}', conf)}
    now = b.out("pw-cli", "enum-params", b.id(NODE), "Props")
    got = {k: float(v) for k, v in re.findall(r'String "(fade_\w+):Add"\s+Float (\S+)', now)}
    same = len(want) > 40 and all(abs(got.get(k, 99) - v) < 1e-3 for k, v in want.items())
    check("many calls at once", ok and same and st["audio_eq"] == HARD and [st["audio_surround"], st["audio_dialogue"], st["audio_leveler"]] == [False, True, False],
          f"{len(want)} faders play what is saved" if same else f"{len(want)} faders saved, {len(got)} read")

def command(b):
    """The command line: what it refuses, remembers and shows."""
    file = b.dir + "/.local/state/redmi-control/config.json"
    os.makedirs(os.path.dirname(file))
    open(file, "w").write('{"audio_mode":"movie","bass_db":2.5,"treble_db":-1,"loudness":"max","charge":1}')
    st = b.status()
    check("old settings load", (st["audio_mode"], st["audio_eq"], st["audio_auto"]) == ("movie", [0] * 10, False) and "bass_db" not in st, st["audio_mode"])
    b.ctrl("audio", "off"); b.ctrl("audio", "on")
    check("old settings: on goes back too", b.status()["audio_mode"] == "movie", b.status()["audio_mode"])
    b.ctrl("audio-slot", "2"); b.ctrl("audio-eq", *words(HARD)); b.ctrl("audio-switch", "dialogue", "0")
    before = open(file).read()
    bad = [("audio-eq", *words([1] * 9)), ("audio-eq", *words([1] * 11)), ("audio-eq", *words([13] + [0] * 9)), ("audio-eq", "nan", *words([0] * 9)),
           ("audio-eq", "x", *words([0] * 9)), ("audio-slot", "0"), ("audio-slot", "4"), ("audio-slot", "x"), ("audio-switch", "bass", "1"),
           ("audio-switch", "surround", "2"), ("audio-tone", "bright"), ("audio-tone", "warm"), ("audio-auto", "maybe"), ("audio", "loud"), ("audio-tune", "1", "1", "max")]
    taken = [c for c in bad if not b.refuses(*c)]
    check("invalid input", not taken and open(file).read() == before, f"{len(bad)} refused, nothing changed" if not taken else f"accepted {taken}")
    b.ctrl("audio-slot", "1"); one = b.status(); b.ctrl("audio-slot", "2"); two = b.status()
    check("slots are apart", one["audio_eq"] == [0] * 10 and one["audio_dialogue"] and two["audio_eq"] == HARD and not two["audio_dialogue"], "")
    b.ctrl("audio-reset"); st = b.status()
    check("reset a slot", st["audio_eq"] == [0] * 10 and st["audio_dialogue"] and st["audio_slot"] == 2, "")
    tones = {}
    for m in MODES:
        b.ctrl("audio", m); tones[m] = b.status()["audio_tone"]
    check("tones by mode", tones == {"dynamic": None, "movie": "off", "music": "balanced", "game": "off", "voice": "off", "course": "off", "personal": None, "off": None}, "")
    b.ctrl("audio", "movie"); b.ctrl("audio-tone", "warm"); b.ctrl("audio", "game"); game = b.status()["audio_tone"]
    b.ctrl("audio", "off"); off = b.status(); b.ctrl("audio", "off"); b.ctrl("audio", "on"); on = b.status()["audio_mode"]
    b.ctrl("audio", "movie"); movie = b.status()["audio_tone"]; b.ctrl("audio-reset")
    check("tone is remembered per mode", (game, movie, b.status()["audio_tone"]) == ("off", "warm", "off"), "")
    check("on goes back", on == "game" and off["audio_curve"] == [0] * 20, on)

    # Every command the panel sends must exist.
    qml = "".join(open(f"{ROOT}/omarchy/tad.redmi/{q}.qml").read() for q in ("BarWidget", "ControlPanel"))
    sent = set(re.findall(r'(?:runAction\(\[|flip\()"([a-z-]+)"', qml)) | {"audio"}
    unknown = [c for c in sorted(sent) if any("Usage:" not in subprocess.run([CTRL, c, *["?"] * n], env=b.env, capture_output=True, text=True).stderr for n in ((0,) if c in ("audio-reset", "mic-toggle", "mute-toggle") else (1, 2, 10))) is False]
    check("every panel command exists", len(sent) > 15 and not unknown, f"{len(sent)} commands" if not unknown else str(unknown))
    lamps = []
    for key in ("eye_care", "true_tone", "auto_brightness"):
        for on in "10": b.out(CTRL, "ambient", key, on); lamps.append(b.status()[key])
    check("eye care, True Tone and automatic brightness", lamps == [True, False] * 3, str(lamps))

    # An older graph under the same name: every call must ask for the restart it needs.
    b.shim(systemctl=f'echo "$@" >> {b.dir}/calls')
    path = b.dir + "/.config/redmi-control/dolby-pipewire.conf"
    old = open(b.dir + "/wire.conf").read().replace('"wire_out"', f'"{OUT}"').replace('"wire', f'"{NODE}')
    open(b.dir + "/old.conf", "w").write(old); b.spawn("pipewire", "-c", b.dir + "/old.conf"); b.port(OUT + ":output_FL")
    b.ctrl("audio", "movie"); b.ctrl("audio", "movie")
    n = open(b.dir + "/calls").read().count("restart redmi-dolby")
    check("an older graph is restarted", n == 2 and "Not heard yet" in open(path).read(), f"{n} of 2 calls")

def pulse(b):
    no = "exit 1"
    b.shim(pactl='exec /usr/bin/pactl "$@"', pgrep=no, hyprctl=no, hyprsunset=no, brightnessctl=no, powerprofilesctl=no)
    b.spawn("pipewire-pulse"); time.sleep(.8)

def service(b):
    """The real background service, with no hardware to reach."""
    p = b.spawn("bwrap", "--die-with-parent", "--dev-bind", "/", "/", "--tmpfs", "/sys", "--tmpfs", "/run", os.path.dirname(CTRL) + "/redmi-ambient")
    time.sleep(.5)
    return p

def automatic(b):
    """The service follows the apps that play."""
    if not shutil.which("bwrap"):
        print("      automatic profile: skipped, needs bubblewrap"); return
    b.ctrl("audio", "course")
    b.chain(NODE, b.dir + "/.config/redmi-control/dolby-pipewire.conf")
    pulse(b)
    windows, sock = [], socket.socket(socket.AF_UNIX)
    os.makedirs(b.dir + "/rt/hypr/test"); sock.bind(b.dir + "/rt/hypr/test/.socket.sock"); sock.listen()
    def hyprland():
        while True:
            c = sock.accept()[0]
            ask = c.recv(100)
            c.sendall(json.dumps(windows if ask == b"j/clients" else {}).encode()); c.close()
    threading.Thread(target=hyprland, daemon=True).start()
    service(b)
    wav = b.dir + "/app.wav"
    write_wav(wav, [.001] * 60 * SR, [.001] * 60 * SR)
    def app(name):
        return b.spawn("pw-play", "-P", "{ application.process.binary = %s application.name = %s node.name = %s }" % (name, name, name), wav)
    def front(name): windows[:] = [{"pid": 1, "class": name, "focusHistoryID": 0}]
    seen = []
    def after(secs, what, want):
        time.sleep(secs); st = b.status()
        seen.append((what, st["audio_playing_mode"], want, st["audio_mode"]))
    b.ctrl("audio-auto", "1")
    mpv = app("mpv"); after(1.5, "not at once", "course"); after(3.5, "video player", "movie")
    ping = app("discord"); time.sleep(1.5); ping.terminate(); after(3.5, "short sound", "movie")
    b.ctrl("audio", "game"); after(4.5, "picked by hand", "game")
    front("spotify"); song = app("spotify"); after(5, "music player in front", "music")
    b.ctrl("audio", "off"); after(.2, "off", "off"); b.ctrl("audio", "on"); after(.2, "on again", "music")
    front("chrome"); web = app("chrome"); after(5, "browser", "game")
    front("mpv"); after(5, "back to the video", "movie")
    for p in (mpv, song, web): p.terminate()
    b.ctrl("audio-auto", "0"); after(.2, "turned off", "game")
    wrong = [s for s in seen if s[1] != s[2]]
    own = [m for _, _, _, m in seen]
    check("automatic profile", not wrong, ", ".join(f"{w}: {g}" + ("" if g == e else f" (expected {e})") for w, g, e, _ in seen))
    check("automatic never saves its pick", own == ["course"] * 3 + ["game"] * 2 + ["off"] + ["game"] * 4, "")

def by_hand(b):
    """A pick by hand just after an app starts, and a tuning that starts with an older pick."""
    if not shutil.which("bwrap"):
        print("      pick by hand: skipped, needs bubblewrap"); return
    conf = b.dir + "/.config/redmi-control/dolby-pipewire.conf"
    b.ctrl("audio", "course"); b.chain(NODE, conf); pulse(b); b.ctrl("audio", "course"); own = open(conf).read()
    service(b); wav = b.dir + "/app.wav"; write_wav(wav, [.001] * 30 * SR, [.001] * 30 * SR)
    def app(name): return b.spawn("pw-play", "-P", "{ application.process.binary = %s application.name = %s node.name = %s }" % (name, name, name), wav)
    now = lambda: b.status()["audio_playing_mode"]
    b.ctrl("audio-auto", "1"); mpv = app("mpv"); time.sleep(5); first = now(); conf_movie = open(conf).read()
    os.remove(b.dir + "/rt/redmi-audio.auto"); b.ctrl("tuning-started")
    check("a restarted tuning plays what status says", first == "movie" and conf_movie != own and now() == "course" and open(conf).read() == own, f"{first}, then {now()}")
    mpv.terminate(); time.sleep(1); song = app("spotify"); time.sleep(1.5); b.ctrl("audio", "game"); time.sleep(5); hand = now()
    song.terminate(); time.sleep(1); app("mpv"); time.sleep(5)
    check("a pick just after an app starts stays", (hand, now()) == ("game", "movie"), f"{hand}; the next app gives {now()}")

def mics(b):
    """Noise removal follows the microphone chosen."""
    rnnoise = next((p for p in ("/usr/lib/ladspa/librnnoise_ladspa.so", "/usr/lib64/ladspa/librnnoise_ladspa.so", "/usr/lib/x86_64-linux-gnu/ladspa/librnnoise_ladspa.so") if os.path.exists(p)), None)
    if not rnnoise: print("      microphones: skipped, needs RNNoise"); return
    pulse(b)
    own, usb = "alsa_input.pci-0000_00_1f.3-platform-skl_hda_dsp_generic.HiFi__Mic1__source", "alsa_input.usb-Test_Mic-00.mono"
    for n in (own, usb): b.out("pactl", "load-module", "module-null-sink", "sink_name=" + n, "media.class=Audio/Source/Virtual", "rate=48000")
    os.makedirs(b.dir + "/.config/redmi-control", exist_ok=True); conf = b.dir + "/.config/redmi-control/ai-mic-pipewire.conf"
    open(conf, "w").write(open(ROOT + "/audio/ai-mic-pipewire.conf").read().replace("/usr/lib/ladspa/librnnoise_ladspa.so", rnnoise))
    b.shim(systemctl=f"""P={b.dir}/ai.pid
case "$*" in
*is-active*) kill -0 $(cat $P 2>/dev/null) 2>/dev/null;;
*restart*) kill $(cat $P 2>/dev/null) 2>/dev/null; sleep .1; pipewire -c {conf} >/dev/null 2>&1 & echo $! > $P;;
*disable*) kill $(cat $P) 2>/dev/null;;
esac""")
    b.out("pactl", "set-default-source", usb); b.out("pactl", "set-source-mute", usb, "1"); time.sleep(.3)
    full = lambda: json.loads(b.out(CTRL, "status"))
    default = lambda: b.out("pactl", "get-default-source").strip()
    def heard():
        links = b.out("pw-link", "-l").split("\n")
        i = next((k for k, l in enumerate(links) if l.startswith("redmi_ai_mic_in:")), None)
        return "" if i is None or "|<-" not in links[i + 1] else links[i + 1].split("|<- ")[1].rsplit(":", 1)[0]
    rec = lambda: b.spawn("parecord", "--raw", "/dev/null")
    mods = lambda: b.out("pactl", "list", "short", "modules").split("\n")
    b.ctrl("ai-mic", "1"); r = rec(); time.sleep(1); st = full(); one = (default(), heard(), st["mic_source"], st["mic_muted"])
    check("noise removal cleans the microphone in use", one == ("redmi_ai_mic", usb, usb, True), str(one))
    b.ctrl("mic-source", own); time.sleep(1); st = full(); two = (default(), heard(), st["mic_source"], st["mic_muted"])
    check("another microphone can be chosen meanwhile", two == ("redmi_ai_mic", own, own, True), str(two))
    b.ctrl("ai-mic", "0"); time.sleep(.5); three = (default(), full()["mic_source"], full()["mic_muted"])
    check("turning it off keeps the microphone and mute", three == (own, own, True), str(three))
    b.ctrl("mic-source", usb); b.ctrl("ai-mic", "1"); time.sleep(1); gone = next(l.split("\t")[0] for l in mods() if usb in l)
    b.out("pactl", "unload-module", gone); time.sleep(1.5); st = full()
    check("an unplugged microphone is not named", st["mic_source"] == heard() != usb, f"{st['mic_source']}, heard {heard()}")
    r.terminate(); time.sleep(.5); idle = full()["mic_source"]
    check("nor when nothing records", idle == own, idle)
    b.out("pactl", "load-module", "module-null-sink", "sink_name=" + usb, "media.class=Audio/Source/Virtual", "rate=48000"); time.sleep(1); r = rec()
    b.out("pactl", "set-default-source", own); time.sleep(.5); was = full()["ai_mic"]; b.ctrl("ai-mic", "0")
    check("noise removal passed by is not shown as on", not was, str(was))
    b.ctrl("mic-source", usb); time.sleep(.3)
    bad = [n for n in ("redmi_ai_mic", "nothere", own + ".monitor", 'a"b') if not b.refuses("mic-source", n)]
    check("choosing a microphone without it", default() == usb and not bad, default()); r.terminate()
    subprocess.run(["kill", open(b.dir + "/ai.pid").read().strip()], capture_output=True)

def limit(b):
    """The charge limit chosen survives a full charge and UPower's own number."""
    if not shutil.which("bwrap"): print("      charge limit: skipped, needs bubblewrap"); return
    bat, note = b.dir + "/bat", b.dir + "/.local/state/omarchy/battery/top-up-once"
    os.mkdir(bat); os.makedirs(os.path.dirname(note)); f = bat + "/charge_control_end_threshold"
    put = lambda v: open(f, "w").write(str(v))
    get = lambda: int(open(f).read())
    box = ["bwrap", "--die-with-parent", "--dev-bind", "/", "/", "--tmpfs", "/sys", "--bind", bat, "/sys/class/power_supply/BAT0"]
    ctrl = lambda *a: subprocess.run([*box, CTRL, *a], env=b.env, capture_output=True, text=True)
    status = lambda: json.loads(ctrl("status", "--fast").stdout)
    b.shim(pactl="exit 1", pgrep="exit 1", hyprctl="exit 1", hyprsunset="exit 1", brightnessctl="exit 1", powerprofilesctl="exit 1",
           omarchy=f'case "$3" in once) echo 100 > {f.replace(bat, "/sys/class/power_supply/BAT0")}; touch {note};; on|off) [ $3 = on ] && v=70 || v=100; echo $3 >> {b.dir}/upower; echo $v > /sys/class/power_supply/BAT0/charge_control_end_threshold; rm -f {note};; esac')
    put(80); ctrl("top-up-once", "1"); st = status()
    check("full once shows the limit it goes back to", (get(), st["charge_limit"], st["top_up_once"]) == (100, 80, True), f"{get()}, {st['charge_limit']}")
    ctrl("top-up-once", "0"); check("full once, turned off", (get(), status()["top_up_once"]) == (80, False), str(get()))
    amb = lambda: b.spawn(*box, "--tmpfs", "/run", os.path.dirname(CTRL) + "/redmi-ambient")
    p = amb(); time.sleep(1); ctrl("top-up-once", "1"); time.sleep(2.5); during = get(); put(70); os.remove(note); time.sleep(3)
    check("full once, ended by a full battery", (during, get()) == (100, 80), f"{during}, then {get()}")
    ctrl("charge-limit", "90"); put(70); time.sleep(3); other = get(); put(100); time.sleep(3); off = get()
    check("UPower's number does not replace it", (other, off) == (90, 100), f"{other}; turned off elsewhere stays {off}")
    os.chmod(f, 0o444); r = ctrl("charge-limit", "60"); os.chmod(f, 0o644); saved = json.load(open(b.dir + "/.local/state/redmi-control/config.json"))["charge_limit"]
    check("a refused limit is not saved", r.returncode != 0 and saved == 90, f"exit {r.returncode}, saved {saved}")
    put(90); ctrl("charge-limit", "100"); told = open(b.dir + "/upower").read().split()[-1]
    check("UPower is told there is no limit", told == "off" and get() == 100, told); p.terminate(); p.wait(); time.sleep(.3); put(70); p = amb(); time.sleep(1.5)
    check("no limit survives a restart", get() == 100, str(get())); p.terminate()

def calls(b):
    """Noise removal in calls: on the speakers through the tuning and on headphones, with
    Omarchy's own volume and output scripts."""
    rnnoise = [p + "/ladspa/librnnoise_ladspa.so" for p in ("/usr/lib", "/usr/lib64", "/usr/lib/x86_64-linux-gnu")]
    voice = "/usr/share/sounds/alsa/Front_Center.wav"
    if not shutil.which("bwrap") or not any(map(os.path.exists, rnnoise)) or not os.path.exists(voice):
        print("      noise removal in calls: skipped, needs bubblewrap, RNNoise and alsa-utils' voice"); return
    b.ctrl("audio", "off"); b.ctrl("audio-slot", "1")
    pulse(b)
    head = SPK.replace("Speaker", "Headphones")
    for name in (SPK, head): b.out("pactl", "load-module", "module-null-sink", "sink_name=" + name, "rate=48000")
    b.out("pactl", "load-module", "module-null-sink", "sink_name=mic", "media.class=Audio/Source/Virtual", "rate=48000")
    b.spawn("pipewire", "-c", b.dir + "/.config/redmi-control/dolby-pipewire.conf"); b.port(NODE + ":playback_FL"); time.sleep(.5)
    ambient = service(b)
    b.out("pactl", "set-default-source", "mic")
    level = lambda sink: int(re.search(r"(\d+)%", b.out("pactl", "get-sink-volume", sink))[1])
    for sink, v in ((NODE, 40), (SPK, 100), (head, 30)): b.out("pactl", "set-sink-volume", sink, f"{v}%")
    b.out("pactl", "set-default-sink", NODE); time.sleep(.3)

    # A voice in noise: 1.5 s of noise, a voice, and so on.
    raw = open(voice, "rb").read(); i = raw.index(b"data") + 8
    word = array.array("h"); word.frombytes(raw[i:i + (len(raw) - i) // 2 * 2])
    word = [v / 32768 * .6 for v in word][:SR * 3 // 2] + [0.0] * max(0, SR * 3 // 2 - len(word))
    rnd, q, x = random.Random(3), 0.0, array.array("f")
    for k in range(40 * SR):
        q += .2 * (rnd.uniform(-1, 1) - q)
        x.append(.12 * q + (word[k % (3 * SR) - SR * 3 // 2] if k % (3 * SR) >= SR * 3 // 2 else 0))
    write_wav(b.dir + "/call.wav", x, x)
    def play(app): return b.spawn("/usr/bin/paplay", "--client-name=" + app, "--property=application.process.binary=" + app, b.dir + "/call.wav")
    def record(app): return b.spawn("/usr/bin/parecord", "--client-name=" + app, "--property=application.process.binary=" + app, "--raw", "/dev/null")
    def hear(sink, secs=3.2):
        """Level of the pauses and of the words, of what goes to this output."""
        f = b.dir + "/heard.wav"
        p = b.spawn("pw-record", "-P", "{ stream.capture.sink = true }", "--target", sink, "--rate", str(SR), "--channels", "2", "--format", "f32", f)
        time.sleep(secs + .3); p.send_signal(signal.SIGINT); p.wait()
        y = read_wav(f, 2)[0]
        lv = sorted(db(rms(y[k:k + SR // 10])) for k in range(SR // 5, len(y) - SR // 10, SR // 10))
        return lv[len(lv) // 5], lv[-3]
    cleaned = lambda: sum("rnnoise:" in b.out("pw-cli", "enum-params", s["properties"]["object.id"], "Props") for s in streams())
    streams = lambda: json.loads(b.out("pactl", "-f", "json", "list", "sink-inputs"))
    outputs = lambda: b.out("pactl", "list", "short", "sinks").split("\n")
    names = lambda: [l.split("\t")[1] for l in outputs() if l]

    before = names()
    call = play("chrome"); time.sleep(.8); quiet0, loud0 = hear(SPK)
    b.ctrl("call-clean", "1"); time.sleep(.5); alone = cleaned()
    mic = record("chrome"); time.sleep(1); during = cleaned()
    quiet1, loud1 = hear(SPK)
    check("noise removal waits for a call", (alone, during) == (0, 1), f"{alone} streams without the microphone, {during} with it")
    check("noise removal, speakers", quiet0 - quiet1 > 15 and -6 < loud1 - loud0 < 1, f"noise {quiet1 - quiet0:+.0f} dB, voice {loud1 - loud0:+.1f} dB")
    other = play("spotify"); time.sleep(.8)
    check("music players are left alone", cleaned() == 1, f"{cleaned()} of {len([s for s in streams() if 'binary' in str(s)])} apps cleaned"); other.terminate(); time.sleep(.3)

    # Omarchy's keys: they see the same outputs, and move only the one in use.
    b.shim(**{"omarchy-osd": "exit 0", "omarchy-i18n": "exit 0"})
    b.env["PATH"] = b.dir + "/bin:" + ROOT + "/audio/bin:/usr/share/omarchy/bin:/usr/bin:/bin"
    if shutil.which("omarchy-audio-output-volume", path="/usr/share/omarchy/bin"):
        seen = [tuple(level(s) for s in (NODE, SPK, head))]
        for key in ("raise", "lower", "lower"):
            b.out("omarchy-audio-output-volume", key); seen.append(tuple(level(s) for s in (NODE, SPK, head)))
        check("volume keys in a call", seen == [(40, 100, 30), (45, 100, 30), (40, 100, 30), (35, 100, 30)], f"tuning, speakers, headphones: {seen}")
        went = []
        for _ in range(len(before) - 1):  # every output but the speakers behind the tuning
            b.out("omarchy-audio-output-switch"); time.sleep(1)
            went.append((b.out("pactl", "get-default-sink").strip(), cleaned(), tuple(level(s) for s in (NODE, SPK, head))))
            if went[-1][0] == head: q2, l2 = hear(head)
        check("switching output in a call", [w[0] for w in went] == ["wire", head, NODE] and all(w[1:] == (1, (35, 100, 30)) for w in went) and names() == before, f"{[(n.split('.')[-1], c, v) for n, c, v in went]}")
        check("noise removal, headphones", l2 - q2 > 30, f"noise {l2 - q2:.0f} dB under the voice")
    mic.terminate(); time.sleep(1); after = cleaned()
    mic = record("chrome"); time.sleep(1); again = cleaned()
    b.ctrl("call-clean", "0"); time.sleep(1); off = cleaned()
    b.ctrl("call-clean", "1"); time.sleep(1); on = cleaned()
    ambient.kill(); ambient.wait(); time.sleep(.3); ambient = service(b); mic.terminate(); time.sleep(1.5); crashed = cleaned()
    check("noise removal after a crash", crashed == 0, "the restarted service ends what the old one began")
    mic = record("chrome"); time.sleep(1)
    pid = int(open(b.dir + "/rt/redmi-ambient.pid").read()); os.kill(pid, signal.SIGTERM); ambient.wait(); stopped = cleaned()
    check("noise removal ends with the call", (after, again, off, on, stopped) == (0, 1, 0, 1, 0), f"after the call {after}, next call {again}, turned off {off}, on {on}, service stopped {stopped}")
    for p in (call, mic): p.terminate()

def run(part):
    out, b = io.StringIO(), Bench()
    with contextlib.redirect_stdout(out):
        try: part(b)
        except (Exception, SystemExit) as e: check(part.__name__, False, f"stopped: {e!r}")
        finally: b.close()
    return out.getvalue(), checks

def install(b):
    """The microphone lines of install.sh, on a computer that never had them, and later."""
    text = open(ROOT + "/install.sh").read()
    lines = "set -euo pipefail\n" + text[text.index("  # Keep the microphone chosen"):text.index('  mv "$AI.new" "$AI"\n')] + '  mv "$AI.new" "$AI"\n'
    conf = b.dir + "/.config/redmi-control/ai-mic-pipewire.conf"; os.makedirs(os.path.dirname(conf), exist_ok=True)
    env = {**b.env, "ROOT": ROOT, "RNNOISE_SO": "/x/rnnoise.so"}
    run = lambda: subprocess.run(["bash", "-c", lines], env=env, capture_output=True).returncode
    first, new = run(), open(conf).read() if os.path.exists(conf) else ""
    open(conf, "w").write(re.sub(r'target\.object.*', 'target.object = "alsa_input.usb-Mic"', new))
    again, kept = run(), open(conf).read()
    check("install, first time and again", first == again == 0 and "HiFi__Mic1__source" in new and "/x/rnnoise.so" in new and '"alsa_input.usb-Mic"' in kept, f"exit {first} and {again}")

def main():
    # Everything runs where the hardware is read only and the real sound server, session and
    # system bus are out of sight.
    if not os.environ.get("REDMI_BOXED"):
        if not shutil.which("bwrap"): sys.exit("bwrap (bubblewrap) is needed: without it these tests could change this computer")
        os.execvp("bwrap", ["bwrap", "--die-with-parent", "--dev-bind", "/", "/", "--ro-bind", "/sys", "/sys", "--tmpfs", "/run",
                            "--setenv", "REDMI_BOXED", "1", sys.executable, os.path.abspath(__file__), *sys.argv[1:]])
    parts = [command, modes, settings, live, drag, automatic, by_hand, mics, limit, install, calls]
    with multiprocessing.Pool(len(parts), maxtasksperchild=1) as pool:
        for text, results in pool.imap(run, parts, chunksize=1):
            print(text, flush=True); checks.extend(results)
    print(f"{sum(checks)} of {len(checks)} checks passed")
    sys.exit(not all(checks))

if __name__ == "__main__":
    main()
