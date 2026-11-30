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
(on Linux and SteamOS `~/.local/share/mm2/Trailer/shots.txt`, on Windows
`%APPDATA%\MM2\Trailer\shots.txt`, on a Mac
`~/Library/Application Support/MM2/Trailer/shots.txt`). Change it and start
trailer mode again. The file explains every setting at the top; a shot
looks like this:

    name="SX triple"  track=SX08 at=jump@6 for=5 cam=low side=26 slow=0.35 slowat=1.0 slowfor=1.8

`at=jump` finds the rider's big jumps by itself, so you don't need to
know where they are in the race. The log says when each shot starts.

## Checking shots without watching

`mm2-viewer GAME --trailer-stills DIR [--trailer FILE] [--size 640x360]
[--per-shot 3]` works every shot out with no window and saves a few
pictures of each to DIR, to check the cameras quickly.
