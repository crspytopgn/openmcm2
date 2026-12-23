# OpenMCM2 Free Pack: audio credits

Every Freesound recording used in `engine/` and `fx/`. CC0 clips need no credit (they are listed anyway). CC BY clips **must** be credited as below in any release.

## Engines 125, 250 and 400: simulated with firing-order

The rev-step loops the game plays (`engine.scl` beside `engine.ini`, files `fo125_*`, `fo250_*`, `fo400_*`) are OpenMCM2's own, rendered from simulated engines (three 125 and three 250 two-strokes, three 450 four-strokes, in the class folders and their `b/` and `c/`) in [firing-order](https://github.com/Meenic/firing-order) by Meenic (MIT licence). No recording is used; their tone is matched to measurements (numbers only) of crspytopgn's own recordings below. The audio is released under CC0. The patch and renderer are in `tools/freepack/firing-order/`.

Credit line (optional): "125, 250 and 400 engine sounds made with firing-order by Meenic."

## Engines 125, 250 and 400, older versions: recordings by crspytopgn

The whole samples in the original game's slots and take counts (LowTorque, MidTorque, HighTorque, PowerBand, Sputter, Decel, Idle, Rev), played by versions before 0.7.9, are cut from engine recordings made by **crspytopgn**, released under [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/):

- 125: SX125, YZ125 and 2st125cc.
- 250: TC250, YZ250 and TC300 riding, and FC250 off the gas.
- 400: CRF450R, RM-Z450, YZ450F and 450cc.
- These are cut and tiled from steady stretches, with equal-power crossfades for the decel and rev chains, loudness matching and short fades.

Credit line: "Older engine sounds (125, 250, 400) recorded by crspytopgn, CC BY 4.0."

## Engine 600: rendered with engine-sim

Every 600 sound is OpenMCM2's own, rendered from a simulated 597 cc single-cylinder four-stroke in [engine-sim](https://github.com/ange-yaghi/engine-sim) by Ange Yaghi (MIT licence). It is a physical simulation, so no recording is used. The audio is released under CC0. The renderer, engine script and processing (a slow leveller and a look-ahead peak limiter, with no clipping) are in `tools/freepack/engine-sim/`.

Credit line (optional): "600 engine sounds made with engine-sim by Ange Yaghi."

## Engine 500: YouTube recordings

This class is untouched stretches of real onboard recordings, cut into the original game's engine slots (LowTorque, MidTorque, HighTorque, PowerBand, Sputter, Decel, Idle, Rev). The only edits are cuts, 10 ms fades, loudness matching and, for the idles, a 0.1 s loop crossfade. They have no engine.ini, so the game plays them as whole samples the way MM2 does. The Freesound table below no longer applies to the 125, 250, 400 or 500 folders except where noted here.

| Class | Recording | Uploader | Licence | Files |
|---|---|---|---|---|
| 500 | [HELMET CAM: 500cc / Tyler Wozney, Tale Of The 2 Stroke 2.0 Shoot](https://www.youtube.com/watch?v=akMqExb8EWs) (0:35-1:15) | MXPTV | YouTube Standard Licence | all but Rev01 |
| 500 Rev01 | ["motorbike crm 250cc kick start rev engine.wav"](https://freesound.org/people/martian/sounds/148855/) | martian | [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/) | kept from the Freesound set |

The YouTube recordings are not openly licensed; the project owner chose to include them. Recording owners who want theirs removed can open an issue.

## Freesound recordings

| Freesound ID | Title | Author | Licence | Used in |
|---|---|---|---|---|
| [148855](https://freesound.org/people/martian/sounds/148855/) | motorbike crm 250cc kick start rev engine.wav | martian | [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/) | 125/Rev01.wav, 125/Sputter02.wav, 250/Decel03.wav, 250/Idle01.wav, 250/Rev01.wav, 250/Sputter01.wav, 500/Idle01.wav, 500/Rev01.wav, 500/Sputter02.wav, 125/IdleLoop.wav, 250/OffLoop.wav, 250/IdleLoop.wav, 500/OnLoop.wav, 500/IdleLoop.wav |
| [704792](https://freesound.org/people/Olympia_94/sounds/704792/) | HONDA_85CR.wav | Olympia_94 | [CC0 1.0](http://creativecommons.org/publicdomain/zero/1.0/) | 125/Decel01.wav, 125/Decel02.wav, 125/HighTorque01.wav, 125/HighTorque02.wav, 125/HighTorque03.wav, 125/LowTorque01.wav, 125/LowTorque02.wav, 125/MidTorque01.wav, 125/MidTorque02.wav, 125/PowerBand01.wav, 125/PowerBand02.wav, 125/PowerBand03.wav, 125/Sputter01.wav, 250/Decel01.wav, 250/Decel02.wav, 250/HighTorque01.wav, 250/HighTorque02.wav, 250/LowTorque03.wav, 250/MidTorque01.wav, 250/MidTorque02.wav, 250/PowerBand01.wav, 250/PowerBand02.wav, 250/PowerBand03.wav, 250/Sputter02.wav, 500/Decel01.wav, 500/Decel02.wav, 500/HighTorque01.wav, 500/HighTorque02.wav, 500/LowTorque02.wav, 500/LowTorque03.wav, 500/MidTorque01.wav, 500/MidTorque02.wav, 500/PowerBand01.wav, 500/PowerBand02.wav, 500/PowerBand03.wav, 500/Sputter01.wav, 125/OnLoop.wav, 125/OffLoop.wav, 250/OnLoop.wav, 500/OffLoop.wav |
| [148868](https://freesound.org/people/martian/sounds/148868/) | motorbike crm 250 cc onboard ride pullaway.wav | martian | [CC0 1.0](http://creativecommons.org/publicdomain/zero/1.0/) | 125/LowTorque03.wav, 250/LowTorque01.wav, 250/LowTorque02.wav, 250/MidTorque03.wav, 500/LowTorque01.wav |
| [361407](https://freesound.org/people/richwise/sounds/361407/) | Single Cylinder Motorcycle | richwise | [CC0 1.0](http://creativecommons.org/publicdomain/zero/1.0/) | 400/Decel01.wav, 400/Decel02.wav, 400/HighTorque01.wav, 400/Idle01.wav, 400/LowTorque01.wav, 400/LowTorque02.wav, 400/MidTorque01.wav, 400/MidTorque02.wav, 400/Sputter01.wav, 400/Sputter02.wav, 400/OnLoop.wav, 400/OffLoop.wav, 400/IdleLoop.wav |
| [450016](https://freesound.org/people/kyles/sounds/450016/) | motorcycle dirt bike motocross idle stationary revs various on stand nice left nearby right close.wav | kyles | [CC0 1.0](http://creativecommons.org/publicdomain/zero/1.0/) | 400/Rev01.wav |
| [450020](https://freesound.org/people/kyles/sounds/450020/) | motorcycle dirt bike motocross onboard idle start accelerate fast.wav | kyles | [CC0 1.0](http://creativecommons.org/publicdomain/zero/1.0/) | 400/Decel03.wav, 400/HighTorque02.wav, 400/MidTorque03.wav, 400/PowerBand01.wav, 400/PowerBand02.wav, 400/PowerBand03.wav |
| [584891](https://freesound.org/people/KrystianPawlowski/sounds/584891/) | big log on dirt throwing.wav | KrystianPawlowski | [CC0 1.0](http://creativecommons.org/publicdomain/zero/1.0/) | fx/landhard01.wav, fx/landhard02.wav |
| [392008](https://freesound.org/people/burbujafilms/sounds/392008/) | HEAVY BAG DROP DIRT.wav | burbujafilms | [CC0 1.0](http://creativecommons.org/publicdomain/zero/1.0/) | fx/landhard03.wav |
| [746501](https://freesound.org/people/kevp888/sounds/746501/) | 240713_2785-2_FR_Car_and_motorcycle_crash | kevp888 | [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/) | fx/wreck01.wav |
| [841240](https://freesound.org/people/Artninja/sounds/841240/) | rock_hit_impact_dirt_01062026 | Artninja | [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/) | fx/wreck02.wav, fx/wreck03.wav |
| [840799](https://freesound.org/people/Artninja/sounds/840799/) | Rock_impact_debris_sounds_small_01022026 | Artninja | [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/) | fx/wreck04.wav, fx/wreck05.wav |
| [594603](https://freesound.org/people/Edelhanie/sounds/594603/) | Jumping onto rock.wav | Edelhanie | [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/) | fx/wreck06.wav |
| [438301](https://freesound.org/people/craigsmith/sounds/438301/) | G24-02-Body Fall on Dirt.wav | craigsmith | [CC0 1.0](http://creativecommons.org/publicdomain/zero/1.0/) | fx/fall01.wav, fx/fall02.wav |
| [675923](https://freesound.org/people/craigsmith/sounds/675923/) | S03-19 Body falls on dirt; grunts.wav | craigsmith | [CC0 1.0](http://creativecommons.org/publicdomain/zero/1.0/) | fx/fall03.wav |
| [73583](https://freesound.org/people/J.Zazvurek/sounds/73583/) | Body fall in grass CLOSE.mp3 | J.Zazvurek | [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/) | fx/fall04.wav |
| [467122](https://freesound.org/people/CalGre/sounds/467122/) | Dive into Dirt.wav | CalGre | [CC0 1.0](http://creativecommons.org/publicdomain/zero/1.0/) | fx/fall05.wav |
| [819656](https://freesound.org/people/DeqstersLab/sounds/819656/) | Human jumping down to gravel w/ impact | DeqstersLab | [CC0 1.0](http://creativecommons.org/publicdomain/zero/1.0/) | fx/fall06.wav |
| [316719](https://freesound.org/people/YleArkisto/sounds/316719/) | Urheilukilpailut, yleisurheilu, kannustava yleisö / Large, supportive crowd, sports competition, athletics, audience cheering and clapping rhytmically in the stadium, some horns | YleArkisto | [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/) | fx/crowdloop.wav |
| [397434](https://freesound.org/people/FoolBoyMedia/sounds/397434/) | Crowd Cheer | FoolBoyMedia | [CC0 1.0](http://creativecommons.org/publicdomain/zero/1.0/) | fx/applause01.wav |
| [795933](https://freesound.org/people/Sadiquecat/sounds/795933/) | 400 people applauding a theatre show | Sadiquecat | [CC0 1.0](http://creativecommons.org/publicdomain/zero/1.0/) | fx/applause02.wav |
| [645337](https://freesound.org/people/fxcv/sounds/645337/) | concert crowd cheering | fxcv | [CC0 1.0](http://creativecommons.org/publicdomain/zero/1.0/) | fx/applause03.wav |
| [524276](https://freesound.org/people/Garuda1982/sounds/524276/) | bicycle braking on dirt road or gravel recorded with Sony PCM D100 | Garuda1982 | [CC0 1.0](http://creativecommons.org/publicdomain/zero/1.0/) | fx/roost01.wav, fx/roost02.wav |
| [584323](https://freesound.org/people/Vendarro/sounds/584323/) | Abrupt stopping on gravel road 2.wav | Vendarro | [CC0 1.0](http://creativecommons.org/publicdomain/zero/1.0/) | fx/roost03.wav |

23 source recordings (7 CC BY, 16 CC0). Rev loops (`OnLoop`/`OffLoop`/`IdleLoop`, with source spans in seconds): 125 on 704792 53.6–55.6, off 704792 64.8–66.5, idle 148855 24.3–25.8; 250 on 704792 35.0–37.0, off 148855 18.2–20.0, idle 148855 24.3–25.8; 400 on 361407 21.3–22.9, off 361407 31.0–32.7, idle 361407 41.0–44.0; 500 on 148855 13.3–14.8, off 704792 68.7–70.3, idle 148855 24.3–25.8.

All edits (trimming, time-warping to a steady pitch, pitch-shifting, loudness matching, fades, loop crossfades) are by the OpenMCM2 project.

## Made in code

`fx/whistle_up.wav` and `fx/whistle_down.wav`, the out-of-bounds slide whistle, are OpenMCM2's own, synthesised by `tools/freepack/make_whistle.py` on the main branch (CC0). No recording is used.

`fx/waypoint.wav`, the checkpoint sound (a wooden clapper and a flag snap), is made the same way by `tools/freepack/make_waypoint.py PACK clack`. It replaces the old two-note chime.

Attribution line for CC BY sources, e.g. in the game credits:


> "motorbike crm 250cc kick start rev engine.wav" by martian (https://freesound.org/people/martian/sounds/148855/), CC BY 4.0; "motorcycle_nsuMax_1954_engine.wav" by photomonster (https://freesound.org/people/photomonster/sounds/218352/), CC BY 3.0; "Moottoripyörä, vanha, lämmittely, kaasutus / An old motorbike, warm-up, revving, Norton, a four-stroke racer" by YleArkisto (https://freesound.org/people/YleArkisto/sounds/255128/), CC BY 4.0; "240713_2785-2_FR_Car_and_motorcycle_crash" by kevp888 (https://freesound.org/people/kevp888/sounds/746501/), CC BY 4.0; "rock_hit_impact_dirt_01062026" by Artninja (https://freesound.org/people/Artninja/sounds/841240/), CC BY 4.0; "Rock_impact_debris_sounds_small_01022026" by Artninja (https://freesound.org/people/Artninja/sounds/840799/), CC BY 4.0; "Jumping onto rock.wav" by Edelhanie (https://freesound.org/people/Edelhanie/sounds/594603/), CC BY 4.0; "Body fall in grass CLOSE.mp3" by J.Zazvurek (https://freesound.org/people/J.Zazvurek/sounds/73583/), CC BY 4.0; "Urheilukilpailut, yleisurheilu, kannustava yleisö / Large, supportive crowd, sports competition, athletics, audience cheering and clapping rhytmically in the stadium, some horns" by YleArkisto (https://freesound.org/people/YleArkisto/sounds/316719/), CC BY 4.0
