# Replay editor

An extra (Extras > Replay editor, `--replay-editor`), off by default.
Off, replays are exactly the original's VCR player. On, the player stays
as it is and these keys are added on top.

## Cameras (Tab goes round)

| Camera | What it does |
| --- | --- |
| Race camera | The race's own cameras, as the VCR player shows them (C for the next view, as in a race). |
| Free camera | Fly it yourself. It starts and stops smoothly, like a camera on a crane. |
| Film camera | Trailer mode's cameras over the tape. C goes round: chase, trackside, alongside, in front, round the rider, helicopter, by the wheel, the pack. |
| TV director | Cameras by the track and round the rider, cut by themselves. The tape knows where the rider goes next, so a trackside camera is set up for each big jump and crash. The cuts are worked out once for the whole tape, so a moment looks the same each time it plays. |
| Camera path | Glides between your camera keys (needs two). |

## Keys

| Key | Does |
| --- | --- |
| Tab | Next camera |
| C | Next film camera (film camera and TV director) |
| WASD, Q/E, Shift | Fly the free camera (arrow keys or the right mouse button look round) |
| Z / X, mouse wheel | Zoom in / out (free camera, while held) |
| N / M | Tilt left / right (free camera, while held) |
| B | Zoom and tilt back to straight |
| T | Free camera keeps the rider in view |
| , / . | Slower (1/2, 1/4, 1/8, 1/20) / back towards full speed; the change eases in |
| I / O, L | Mark In and Out, loop between them |
| K | Camera key: where the camera is, its zoom and tilt, and the speed chosen |
| Backspace | Take away the nearest key |
| R | Record a clip (In to Out when both are marked, otherwise until R again) |
| H | Hide the player and the editor's line |
| ? | Help line |

On a pad: X changes the camera, Y adds a key, the D-pad's left and right
change the speed, A pauses, Back records, the left stick's click aims at
the rider, and the sticks and triggers fly the free camera (smoothly).

## Speed ramps

Each camera key keeps the slow motion step chosen when it was made. On
the camera path the replay eases from one key's speed to the next, so a
path can run at full speed into a jump, slow to 1/8 over the top and
speed up again for the landing.

## Keys kept with the replay

A saved replay's keys and marks are kept beside it, as
`<replay>.vcr.cam`, and come back when it is played again. The race just
run keeps its keys while it plays; saving it (the VCR player's Save
button) keeps them with the saved replay. The file is plain text:

```
in 12.300
out 18.000
loop
key <time> <x> <y> <z> <yaw> <pitch> <fov> <roll> <speed>
```

Clips are 30 frames a second, without sound: on a desktop in the `Clips`
folder beside your saves (a Motion JPEG `.avi`, `.mov` on a Mac), in a
browser to your downloads.
