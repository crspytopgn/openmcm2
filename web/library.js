// Shared skins and mods, beside the shared Course Builder tracks on the
// leaderboard server (tools/leaderboard, /library): bike paints and rider
// suits for the game's BIKES and RIDERS folders (kept there as small
// PNGs), and mods, which are only a link to their own page. The play page
// lists and gets them; the Tools page's skin painter shares them.
// There are no accounts: a random voter name kept in this browser makes
// a rating or a download count once, and the key the server gives back
// for a share changes or removes it later.

const params = new URLSearchParams(location.search);
export const SERVER = (params.get("laps-url") || "https://openmcm2-laps.openmcm2-laps.workers.dev").replace(/\/$/, "");

export const RULES = "Only your own work. No files from the game.";
export const RULES_MORE =
  "Share only what you made yourself. Never the game's own files (its paints, models, sounds or tracks), changed or not: an unchanged paint of the game's is turned away. Mods are links to their own page (ModDB, MDX Racing, GitHub, Google Drive and the like), with no pages of ads in front of the download. Three reports hide anything.";

const KEY = "mm2library";

// What this browser did: { voter, name, shared: {key: [id, k]}, got: {id: path}, votes: {id: stars} }.
export function mine() {
  let m = {};
  try {
    m = JSON.parse(localStorage.getItem(KEY) || "{}") || {};
  } catch {}
  m.shared ||= {};
  m.got ||= {};
  m.votes ||= {};
  m.name ||= "";
  if (!/^[0-9a-z]{12,40}$/.test(m.voter || "")) {
    const abc = "abcdefghijklmnopqrstuvwxyz0123456789";
    m.voter = [...crypto.getRandomValues(new Uint8Array(20))].map((b) => abc[b % abc.length]).join("");
    keep(m);
  }
  return m;
}

export function keep(m) {
  try {
    localStorage.setItem(KEY, JSON.stringify(m));
  } catch {}
}

export function change(f) {
  const m = mine();
  f(m);
  keep(m);
  return m;
}

export const KINDS = { bike: "Bike paints", rider: "Rider suits", mod: "Mods" };
export const FOLDER = { bike: "BIKES", rider: "RIDERS" };

export async function list(kind = "", sort = "new", q = "", page = 0) {
  const r = await fetch(`${SERVER}/library?kind=${encodeURIComponent(kind)}&sort=${sort}&q=${encodeURIComponent(q.trim())}&page=${page}`, { cache: "no-store" });
  if (!r.ok) throw new Error(`the server said ${r.status}`);
  return (await r.text())
    .split("\n")
    .map((l) => l.replace(/\r$/, "").split("\t"))
    .filter((f) => f.length >= 13 && f[0] && KINDS[f[1]])
    .map((f) => ({
      id: f[0],
      kind: f[1],
      name: f[2],
      author: f[3],
      about: f[4],
      link: f[1] === "mod" && f[5].startsWith("https://") ? f[5] : "",
      downloads: +f[6] || 0,
      stars: +f[7] || 0,
      votes: +f[8] || 0,
      width: +f[10] || 0,
    }));
}

export const rating = (it) => (it.votes ? `${Math.floor(it.stars / 10)}.${it.stars % 10} stars (${it.votes})` : "no votes yet");

// A skin's picture; with the voter it counts as a download.
export const fileUrl = (id, voter = "") => `${SERVER}/library/file?id=${encodeURIComponent(id)}&voter=${encodeURIComponent(voter)}`;

const WORDS = {
  "slow down": "You've shared a lot today: try again tomorrow.",
  full: "The server is full just now.",
  "not a skin": "That isn't a skin the game can use (a square picture, 128, 256 or 512 wide).",
  "too big": "The picture is too big to share.",
  "that's the game's own paint": "That's one of the game's own paints: only your own work can be shared.",
  "that link can't be shared": "That link can't be shared: use a page on ModDB, MDX Racing, GitHub, Google Drive, Dropbox, MediaFire, MEGA, itch.io or archive.org.",
  "not yours": "That was shared by someone else.",
};

// Shares a skin (`png`, a Blob) or a mod (`link`). `key` names it here, so
// sharing it again sends a new version. Answers the server's id.
export async function share({ kind, name, about = "", link = "", png = null, key }) {
  const m = mine();
  const again = m.shared[key];
  const q = new URLSearchParams({ voter: m.voter, kind, name: name.trim(), author: m.name.trim(), about: about.trim() });
  if (kind === "mod") q.set("link", link.trim());
  if (again) q.set("id", again[0]), q.set("key", again[1]);
  // As text/plain, so the browser sends it without asking first.
  const body = png ? new Blob([await png.arrayBuffer()], { type: "text/plain" }) : "";
  const r = await fetch(`${SERVER}/library?${q}`, { method: "POST", body });
  const answer = (await r.text()).trim();
  const f = answer.split("\t");
  if (f[0] !== "ok" || !f[1] || !f[2]) throw new Error(WORDS[answer] || `The server said: ${answer}`);
  change((m) => (m.shared[key] = [f[1], f[2]]));
  return f[1];
}

export async function rate(id, stars) {
  const m = mine();
  const r = await fetch(`${SERVER}/library/rate`, { method: "POST", body: `${id}\t${m.voter}\t${stars}\n` });
  const f = (await r.text()).trim().split("\t");
  if (f[0] !== "ok") throw new Error(f.join(" "));
  change((m) => (m.votes[id] = stars));
  return { stars: +f[1] || 0, votes: +f[2] || 0 };
}

export function report(id) {
  return fetch(`${SERVER}/library/report`, { method: "POST", body: `${id}\t${mine().voter}\n` }).catch(() => {});
}

// Pixels as a plain Targa, as the game's own skins are: 24 bits a pixel
// (32 with see-through parts), bottom row first.
export function tga(width, height, rgba) {
  let alpha = false;
  for (let i = 3; i < rgba.length; i += 4) if (rgba[i] !== 255) { alpha = true; break; }
  const n = alpha ? 4 : 3;
  const out = new Uint8Array(18 + width * height * n);
  out[2] = 2;
  out[12] = width & 255; out[13] = width >> 8;
  out[14] = height & 255; out[15] = height >> 8;
  out[16] = alpha ? 32 : 24;
  out[17] = alpha ? 8 : 0;
  let o = 18;
  for (let y = height - 1; y >= 0; y--)
    for (let x = 0; x < width; x++) {
      const i = (y * width + x) * 4;
      out[o++] = rgba[i + 2]; out[o++] = rgba[i + 1]; out[o++] = rgba[i];
      if (alpha) out[o++] = rgba[i + 3];
    }
  return out;
}

// A skin's file name as the game lists it: up to 8 letters, digits, _ or
// -, in capitals, apart from `taken` (file names, upper case).
export function skinFile(name, taken) {
  const stem = (name.replace(/[^A-Za-z0-9_-]/g, "").slice(0, 8) || "SKIN").toUpperCase();
  if (!taken.has(`${stem}.TGA`)) return `${stem}.TGA`;
  for (let k = 2; k < 100; k++) {
    const f = `${stem.slice(0, 8 - String(k).length)}${k}.TGA`;
    if (!taken.has(f)) return f;
  }
  return null;
}

// Whether `a` is nearly `b` (both RGBA of one size): nine in ten pixels
// the same, as when only a little was painted over one of the game's.
export function nearly(a, b) {
  if (a.length !== b.length) return false;
  let close = 0;
  for (let i = 0; i < a.length; i += 4) if (Math.abs(a[i] - b[i]) <= 8 && Math.abs(a[i + 1] - b[i + 1]) <= 8 && Math.abs(a[i + 2] - b[i + 2]) <= 8) close++;
  return close * 10 >= (a.length / 4) * 9;
}
