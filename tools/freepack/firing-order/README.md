# Free Pack engines from firing-order

The 125, 250 and 400 engine loops are simulated, not recorded. They come from
[firing-order](https://github.com/Meenic/firing-order) by Meenic (MIT licence),
a one-file C++ engine simulator: each cylinder's gas, the ports or valves, the
burn, and the pressure waves in the header, expansion chamber and silencer.

`firing-order.patch` (against upstream commit `1db35e4`) adds:

- three engines per class (A, B, C: MX 125 Two-stroke, MX 250 Two-stroke, MX 450
  Four-stroke and their B and C versions with other pipes, bore and stroke,
  revs and cams), with packed silencers
  (and a 500 two-stroke and 650 four-stroke, not used: the game plays the 250
  and 400 folders for those bikes, as MM2 does);
- `Engine::hold(rpm)`, a dyno that holds the crank at set revs;
- `--sched <engine> <out.f32> <schedule> [room] [gain]`: renders a schedule
  (`seconds throttle rpm_from rpm_to` per line, rpm 0 runs free) to mono
  float32 at 48 kHz with a fixed level, no automatic gain. `FO_WOBBLE` makes the
  held revs wander (a share of the revs), `FO_HAND` makes the throttle snap shut
  for 50-150 ms that often a second (pops and bangs on the gas).

`make_sets.py` renders each class: seven on-gas loops and five off-gas loops
held at set revs, plus a free-running idle. Each loop is a whole number of
engine cycles with its end crossfaded into its start. Levels: one gain per
class, each loop pulled half way to the top loop's level, off-gas 8 dB under
on-gas, a plain peak cap. Then each class gets one EQ to the third-octave shape of real dirt bikes
(`dirt_ref.json`, numbers measured from crspytopgn's own CC BY recordings),
the same for its three engines. Engine A goes in the class folder, B and C
in `b/` and `c/` (`Variants=b,c` in the class's `engine.ini`; each rider gets
one, the player always A). It writes 44.1 kHz 16-bit wavs, `engine.scl` (the
MX Bikes layout the game plays) and `loops.json`.

    curl -LO https://raw.githubusercontent.com/Meenic/firing-order/1db35e4042ba5aed59677f62bd1a94319163c26f/firing-order.cpp
    patch -p1 < firing-order.patch
    g++ -O2 -std=c++17 firing-order.cpp -o firing-order -pthread -ldl
    pip install numpy scipy
    python3 make_sets.py ./firing-order out        # out/125, out/250, out/400

The output is the same on every run. Copy each `out/<class>` (with `b/` and `c/`) into
`sound/engine/<class>` and set `IdleRpm` and `MaxRpm` in each `engine.ini` from
its `loops.json`.
