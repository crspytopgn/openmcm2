#!/usr/bin/env python3
"""Render OpenMCM2 Free Pack engine loops with firing-order (MIT, Meenic).

For each class: on-gas loops held at set revs on a dyno, off-gas loops
(throttle shut, revs held), and a free-running idle. Each loop is cut to a
whole number of engine cycles and its end crossfaded into its start, so it
repeats without a seam. Writes 44.1 kHz 16-bit mono wavs, engine.scl
(MX Bikes layout the game reads) and engine.ini lines.

    make_sets.py <firing-order binary> <out dir> [class ...]
"""
import json, math, os, subprocess, sys, tempfile

WOBBLE = "0.025"     # revs wander this much while riding (FO_WOBBLE)
HAND = "0.7"         # on the gas, the throttle snaps shut this often a second (FO_HAND)
import numpy as np
from scipy.signal import resample_poly

RATE = 48000
OUT_RATE = 44100
WET = 0.08          # a little of the simulator's small room; 1 = its own
LOOP_S = 7.0        # loop length before rounding to whole engine cycles
OFF_DB = -8.0       # off the gas sits this far under on the gas (the sim has them close)
FADE_S = 0.25       # seam crossfade
WARM_S = 2.0        # settle time before a take

# class: engine number in --list, two-stroke?, on-gas revs, off-gas revs
CLASSES = {
    "125": dict(n=16, two=True, on=[2900, 4300, 6000, 7800, 9500, 11100, 12500], off=[3900, 6000, 8200, 10500, 12300]),
    "250": dict(n=17, two=True, on=[2300, 3300, 4500, 5700, 6900, 8000, 9000], off=[3000, 4500, 6000, 7600, 8800]),
    "400": dict(n=18, two=False, on=[2700, 4000, 5500, 7000, 8500, 9900, 11100], off=[3500, 5300, 7200, 9100, 10800]),
    "500": dict(n=19, two=True, on=[2000, 2800, 3700, 4700, 5700, 6700, 7450], off=[2600, 3700, 4900, 6100, 7300]),
    "600": dict(n=20, two=False, on=[2100, 3100, 4200, 5300, 6400, 7400, 8150], off=[2800, 4100, 5500, 6800, 8000]),
}
IDLE = {"125": 1927, "250": 1526, "400": 1768, "500": 1346, "600": 1419}


def take(fo, n, lines, seconds_kept):
    with tempfile.TemporaryDirectory() as d:
        sched = os.path.join(d, "s.txt")
        raw = os.path.join(d, "o.f32")
        with open(sched, "w") as f:
            f.write("\n".join(lines) + "\n")
        out = subprocess.run([fo, "--sched", str(n), raw, sched, str(WET), "0.24"], check=True, capture_output=True, text=True,
                             env=dict(os.environ, FO_WOBBLE=WOBBLE, FO_HAND=HAND)).stdout
        x = np.fromfile(raw, dtype=np.float32).astype(np.float64)
    take.mean_rpm = float(out.split()[-1])
    return x[-int(seconds_kept * RATE):]


def loopify(x, cycle_s):
    """Cut a whole number of cycles and crossfade the tail past the cut into the head."""
    cycles = max(1, round(LOOP_S / cycle_s))
    n = int(round(cycles * cycle_s * RATE))
    fade = int(FADE_S * RATE)
    assert len(x) >= n + fade
    head = x[:n].copy()
    t = np.linspace(0, 1, fade)
    head[:fade] = head[:fade] * np.sin(t * math.pi / 2) + x[n:n + fade] * np.cos(t * math.pi / 2)
    return head


def to_wav(path, x):
    import wave
    y = resample_poly(x, 147, 160)
    pcm = np.clip(np.round(y * 32767), -32768, 32767).astype("<i2")
    with wave.open(path, "wb") as w:
        w.setnchannels(1); w.setsampwidth(2); w.setframerate(OUT_RATE)
        w.writeframes(pcm.tobytes())


def rms_db(x):
    return 20 * math.log10(math.sqrt(np.mean(x * x)) + 1e-12)


def points(revs, i, top, limiter=False):
    """Trapezoid volume points: each loop alone near its revs, crossfaded over
    the middle 40% of the way to each neighbour. The limiter loop comes in
    only right at the top (95.5% to 98.5% of its revs), so it is heard when
    the bike is pinned, and just touched before a shift."""
    if limiter and len(revs) > 1:
        lo, hi = revs[-1] * 0.955, revs[-1] * 0.985
        if i == len(revs) - 1:
            return [(lo, 0.0), (hi, 1.0), (top, 1.0)]
        if i == len(revs) - 2:
            a, b = revs[i - 1], revs[i]
            head = [(0.0, 1.0)] if i == 0 else [(a + 0.3 * (b - a), 0.0), (a + 0.7 * (b - a), 1.0)]
            return head + [(lo, 1.0), (hi, 0.0)]
    pts = []
    if i == 0:
        pts.append((0.0, 1.0))
    else:
        a, b = revs[i - 1], revs[i]
        pts += [(a + 0.3 * (b - a), 0.0), (a + 0.7 * (b - a), 1.0)]
    if i == len(revs) - 1:
        pts.append((top, 1.0))
    else:
        a, b = revs[i], revs[i + 1]
        pts += [(a + 0.3 * (b - a), 1.0), (a + 0.7 * (b - a), 0.0)]
    return pts


def scl_text(layers, top):
    out = [f"MaxValue = {top:.6f}", "AutoPitch = 1"]
    for li, layer in enumerate(layers):
        out.append(f"Layer{li}")
        out.append(f"\tNumSamples = {len(layer)}")
        revs = [r for _, r in layer]
        for si, (wav, r) in enumerate(layer):
            pts = points(revs, si, top, limiter=layer[-1][0].endswith("_limiter.wav"))
            out += [f"\tSample{si}", f"\t\tWav = {wav}", f"\t\tNumPoints = {len(pts)}"]
            for pi, (v, vol) in enumerate(pts):
                out += [f"\t\tPoint{pi}", f"\t\t\tValue = {v / top:.6f}  ;; {v:.0f}", f"\t\t\tVolume = {vol:.6f}"]
            out.append(f"\t\tRefPitch = {r / top:.6f}  ;; {r:.0f}")
    return "\r\n".join(out) + "\r\n"


def build(fo, out, cls):
    c = CLASSES[cls]
    os.makedirs(out, exist_ok=True)
    per_rev = 1 if c["two"] else 2
    takes = []  # (name, layer, revs, audio)
    keep = LOOP_S * 1.4 + FADE_S + 0.5
    for r in c["on"][:-1]:
        x = take(fo, c["n"], [f"{WARM_S} 1 {r} {r}", f"{keep} 1 {r} {r}"], keep)
        takes.append((f"fo{cls}_on{r}.wav", 0, r, loopify(x, per_rev * 60 / r)))
    # The top loop: pinned, bouncing off the rev limiter's hard spark cut, the
    # revs left free. Its revs are the average it bounces at.
    x = take(fo, c["n"], [f"{WARM_S + 1} 1 0 0", f"{keep} 1 0 0"], keep)
    lim = round(take.mean_rpm)
    takes.append((f"fo{cls}_limiter.wav", 0, lim, loopify(x, 1.0)))
    for r in c["off"]:
        # From full gas down to shut, then held: the overrun as it is when riding.
        x = take(fo, c["n"], [f"{WARM_S} 1 {r} {r}", f"1.0 0 {r} {r}", f"{keep} 0 {r} {r}"], keep)
        takes.append((f"fo{cls}_off{r}.wav", 1, r, loopify(x, per_rev * 60 / r)))
    # The idle runs free: its own wobble. Loop it over whole seconds.
    x = take(fo, c["n"], [f"{WARM_S + 2} 0 0 0", f"{keep} 0 0 0"], keep)
    idle = IDLE[cls]
    takes.insert(len(c["on"]), (f"fo{cls}_idle.wav", 1, idle, loopify(x, per_rev * 60 / idle)))

    # Levels: one gain for the class, top on-gas loop at -14 dBFS RMS; the
    # rest pulled half way towards it (a slow leveller, as riding onboard
    # hears it), then a plain peak cap. No clipping, no compressor pumping.
    ref = rms_db(takes[len(c["on"]) - 1][3])
    info = {}
    for i, (name, layer, r, x) in enumerate(takes):
        lvl = rms_db(x)
        target = -14 + 0.5 * (lvl - ref)
        if layer == 1 and r != idle:
            target += OFF_DB
        g = 10 ** ((target - lvl) / 20)
        y = x * g
        pk = np.max(np.abs(y))
        if pk > 0.95:
            y *= 0.95 / pk
        takes[i] = (name, layer, r, y)
        info[name] = dict(rpm=r, layer="on" if layer == 0 else "off", rms_db=round(rms_db(y), 1), sim_rms_db=round(lvl, 1))
        to_wav(os.path.join(out, name), y)

    top = lim
    top_rev = top * 1.06
    on = [(n, r) for n, l, r, _ in takes if l == 0]
    off = sorted([(n, r) for n, l, r, _ in takes if l == 1], key=lambda t: t[1])
    with open(os.path.join(out, "engine.scl"), "w", newline="") as f:
        f.write(scl_text([on, off], top_rev))
    with open(os.path.join(out, "loops.json"), "w") as f:
        json.dump(dict(idle_rpm=idle, max_rpm=top, takes=info), f, indent=1)
    return idle, top


if __name__ == "__main__":
    fo, out = sys.argv[1], sys.argv[2]
    # The game plays the 250 and 400 folders for the 500 and 600 bikes too, as MM2 does.
    for cls in sys.argv[3:] or ["125", "250", "400"]:
        idle, top = build(fo, os.path.join(out, cls), cls)
        print(cls, "idle", idle, "max", top)
