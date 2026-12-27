# Trailer mode

Trailer mode plays a list of shots by itself, so you can film them with a
screen recorder (Steam's game recording, OBS) and cut a trailer from the
recording. It's hidden: nothing in the menus turns it on.

Each shot is a race the computer rides on your own MM2 tracks, filmed with
a film camera (low by the track, alongside, ahead, round the rider, from
the air, by the back wheel, behind the pack), with nothing over the
picture, slow motion where asked, and a short black gap between shots so
the recording is easy to cut. The races run on a steady clock of 60 steps
a second, so a shot looks the same every time it plays.

## Starting it

- From a terminal: `mm2-viewer GAME --trailer` (or `--trailer my-shots.txt`).
- With an environment variable: `OPENMCM2_TRAILER=1`. On Steam (SteamOS
  or the Steam Deck) put this in the game's **Properties → Launch Options**:

      OPENMCM2_TRAILER=1 %command%

  and take it out again to play normally.

**Escape** stops it. The **right arrow** skips to the next shot. When the
list ends the game closes (or starts again with `repeat=yes`).

Pick your graphics first (Enhanced, resolution, full screen) in the
launcher or the game's options: trailer mode uses them as they are, with
dynamic resolution held off so the picture stays sharp.

## The shot list

The first run writes the list to `Trailer/shots.txt` beside your saves
(in `OpenMCM2-data` beside OpenMCM2 itself, or in your user folder if that
can't be written to: `~/.local/share/mm2` on Linux, `%APPDATA%\MM2` on
Windows, `~/Library/Application Support/MM2` on a Mac). Change it and start
trailer mode again. The file explains every setting at the top; a shot
looks like this:

    name="SX triple"  track=SX08 at=jump@6 for=5 cam=low side=26 slow=0.35 slowat=1.0 slowfor=1.8

`at=jump` finds the rider's big jumps by itself, so you don't need to
know where they are in the race. The log says when each shot starts.

The starter list shows off:

- **Then and now**: the same moment with `look=original`, then `look=enhanced`.
- **Dust and dirt**: the gate drop's roost, a wheel-level Baja shot, slow landings.
- **Ruts building up**: `keep=ruts` on a corner on lap one, then
  `at=pass@180 stand=ruts` and `at=pass@420 stand=ruts`: the same spot
  when the rider next comes by, with the ruts worn in (the race runs on
  unseen in between, wearing them in as it goes).
- **Weather and time of day**: one jump under `time=dawn`, `weather=overcast`,
  `weather=rain`, `time=dusk` and `time=night` (these need the enhanced graphics).
- **The Course Builder**: `track=last-built`, the last track you built and
  baked, or any of yours by name.
- **The first game**: `track=MM1_NATION01` and `bikes=mm1` (with your MM1
  folder found or picked in the launcher).

A shot whose track isn't there (no MM1 folder, nothing built yet) is
skipped and the log says why. Online play can't be staged: record a few
seconds of a real online race or free roam.

## Checking shots without watching

`mm2-viewer GAME --trailer-stills DIR [--trailer FILE] [--size 640x360]
[--per-shot 3]` works every shot out with no window and saves a few
pictures of each to DIR, to check the cameras quickly.

For your own clips from a replay, the [replay editor](replay-editor.md)
has the same film cameras, a TV director, camera keys and slow motion.
