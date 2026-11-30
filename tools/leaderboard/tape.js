// Checking a leaderboard lap's tape (the `.gho` the game sends with each
// new best lap, mm2_formats::vcr) before the lap goes on its board.
//
// A lap only counts once its tape shows a ride that fits it: the right
// track, event, course and bike, one bike riding the whole time the lap
// says, starting and ending at the line, and never faster than a bike
// goes. That stops laps typed into a file or sent by hand. It can't stop
// a tape made up to fit, but it makes cheating a lot of work, and every
// lap on a board has a ride behind it.

const HEADER_LEN = 0xeb0;
const SETTINGS_AT = 0x34;
const EVENT_AT = SETTINGS_AT + 0x04;
const COURSE_AT = SETTINGS_AT + 0x34;
const TRACK_AT = SETTINGS_AT + 0x36;
const TRACK_LEN = 32;
const LENGTH_AT = 0x30;
const RIDER_CC_AT = 0x224 + 0x118;

const FRAME = -1;
const FULL = 1;
const DELTA = 13;
const MOVE_STEP = 0.234375;

// The limits, measured on the server's ghosts (2026-11-30, 13 laps on
// every event): bikes peaked at 211 ft/s and averaged 157 ft/s at most,
// frames came 0.11 s apart at most, laps ended 5 to 30 ft from where they
// began, and a lap jumped (a crash put-back, a full record after a big
// change) at most twice.
const FASTEST = 400; // ft/s between two frames; past it is a jump
const FASTEST_AVERAGE = 230; // ft/s over the lap, jumps left out
const MOST_JUMPS = 8;
const LONGEST_JUMP = 600; // ft
const LONGEST_GAP = 2.0; // s between frames (a slow computer can stall)
const FURTHEST_END = 80; // ft from the start
const TIME_SLACK = 0.5; // s between the lap's time and the tape's frames

function cstr(b, o, n) {
  let s = "";
  for (let i = 0; i < n && o + i < b.length && b[o + i]; i++) s += String.fromCharCode(b[o + i]);
  return s;
}

// The tape's bytes from base64, or null.
export function fromBase64(text) {
  try {
    const bin = atob(text);
    const b = new Uint8Array(bin.length);
    for (let i = 0; i < bin.length; i++) b[i] = bin.charCodeAt(i);
    return b;
  } catch {
    return null;
  }
}

// Why the tape `b` (a Uint8Array) doesn't fit the lap, or null when it
// does. `lap` is { track, event, course, cls, ms } as the lap line says.
export function checkTape(b, lap) {
  if (!b || b.length < HEADER_LEN + 16) return "no tape";
  if (cstr(b, 0, 6) !== "MCMVCR") return "not a tape";
  const dv = new DataView(b.buffer, b.byteOffset, b.length);
  if (cstr(b, TRACK_AT, TRACK_LEN).toLowerCase() !== String(lap.track).toLowerCase()) return "another track";
  if (dv.getUint32(EVENT_AT, true) !== Number(lap.event)) return "another event";
  if (b[COURSE_AT] !== Number(lap.course)) return "another course";
  if (dv.getUint32(RIDER_CC_AT, true) !== Number(lap.cls)) return "another bike";
  const seconds = lap.ms / 1000;
  if (Math.abs(dv.getFloat32(LENGTH_AT, true) - seconds) > 0.02) return "another time";

  // Play the records through: one point a frame, where the bike is.
  const points = [];
  let pos = null;
  let time = 0;
  let started = false;
  let o = HEADER_LEN;
  while (o + 16 <= b.length) {
    const size = dv.getUint32(o, true);
    const kind = dv.getInt32(o + 4, true);
    const id = dv.getUint32(o + 8, true);
    const len = dv.getUint32(o + 12, true);
    const d = o + 16;
    if (size !== len + 12 || d + len > b.length) return "broken tape";
    if (kind === FRAME && len >= 12) {
      if (dv.getUint32(d + 8, true) !== 1) return "more than one bike";
      if (started && pos) points.push([time, pos[0], pos[1], pos[2]]);
      started = true;
      time = dv.getFloat32(d, true);
    } else if (kind === FULL && len >= 0x58) {
      if (id !== 0) return "more than one bike";
      pos = [0, 1, 2].map((i) => dv.getFloat32(d + 8 + i * 4, true));
    } else if (kind === DELTA && len >= 0x16 && pos) {
      if (id !== 0) return "more than one bike";
      pos = pos.map((p, i) => p + dv.getInt8(d + 1 + i) * MOVE_STEP);
    }
    o = d + len;
  }
  if (started && pos) points.push([time, pos[0], pos[1], pos[2]]);
  if (points.length < 10) return "too short";
  if (points.some((p) => p.some((v) => !Number.isFinite(v)))) return "broken tape";

  const first = points[0];
  const last = points[points.length - 1];
  if (first[0] > TIME_SLACK || Math.abs(last[0] - seconds) > TIME_SLACK) return "tape and time differ";
  let path = 0;
  let jumps = 0;
  for (let i = 1; i < points.length; i++) {
    const [t0, x0, y0, z0] = points[i - 1];
    const [t1, x1, y1, z1] = points[i];
    const dt = t1 - t0;
    if (dt < 0) return "time runs back";
    if (dt > LONGEST_GAP) return "gap in the tape";
    const dx = Math.hypot(x1 - x0, y1 - y0, z1 - z0);
    if (dx > (dt > 0 ? dt * FASTEST : 1)) {
      jumps++;
      if (dx > LONGEST_JUMP || jumps > MOST_JUMPS) return "jumps about";
    } else path += dx;
  }
  if (path / seconds > FASTEST_AVERAGE) return "too fast";
  if (Math.hypot(last[1] - first[1], last[2] - first[2], last[3] - first[3]) > FURTHEST_END) return "doesn't end at the line";
  return null;
}
