//! The replay editor's film cameras: trailer mode's cameras (close
//! behind, low by the track, alongside, round the rider, from the air ...)
//! over a tape, and a TV director that cuts between them by itself.
//!
//! A tape knows where the rider goes next, so the cameras by the track
//! are set before the rider gets there, beside a big jump or a crash
//! where there is one coming. The cuts are worked out once for the
//! whole tape, so a moment looks the same each time it is played, wound
//! back or looped, and in a clip.

use crate::replay::{Replay, Taped};
use crate::trailer::{self, At, Cam, Director, Sample, Scene, Shot, View};
use glam::Vec3;
use mm2_formats::trn::Terrain;

/// Samples of the rider a second, for setting the cameras.
const RATE: f32 = 30.0;

/// The TV director's round of cameras between jumps and crashes, with
/// how long each is held, seconds.
const ROUND: [(Cam, f32); 8] = [
    (Cam::Low, 5.0),
    (Cam::Chase, 4.0),
    (Cam::Low, 5.5),
    (Cam::Side, 3.5),
    (Cam::Low, 5.0),
    (Cam::Heli, 4.5),
    (Cam::Low, 5.0),
    (Cam::Front, 3.0),
];

/// How far into a camera by the track the moment it was set for comes
/// (the trailer director stands it beside this part of its shot).
const MID: f32 = 0.55;

/// The longest and shortest a camera set for a jump or crash is held.
const EVENT_LONGEST: f32 = 8.0;
const EVENT_SHORTEST: f32 = 1.8;

/// One camera between two tape times.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Cut {
    pub from: f32,
    pub to: f32,
    pub cam: Cam,
    /// The other side of the rider (for the camera alongside).
    pub flip: bool,
}

/// Where rider `rider` goes along the whole tape.
pub fn rider_path(rp: &Replay, rider: usize, terrain: &Terrain) -> Vec<Sample> {
    let (start, end) = (rp.start(), rp.end());
    let n = ((end - start) * RATE).ceil().max(0.0) as usize;
    (0..=n)
        .filter_map(|i| {
            let time = (start + i as f32 / RATE).min(end);
            let s = rp.line.sample(rider, time)?;
            let t = Taped::from_state(&s, terrain);
            Some(Sample { time, at: t.position, velocity: t.velocity, airborne: t.airborne, crashed: t.crashed })
        })
        .collect()
}

/// The cuts from `start` to `end`: `round` over and over, with a camera
/// by the track set for each big jump and crash.
pub fn cuts(path: &[Sample], start: f32, end: f32, round: &[(Cam, f32)]) -> Vec<Cut> {
    let moments: Vec<f32> = {
        let mut m: Vec<f32> = trailer::jumps(path).iter().map(|&(up, down)| (up + down) * 0.5).chain(trailer::crashes(path)).collect();
        m.sort_by(f32::total_cmp);
        m
    };
    let mut out = Vec::new();
    let mut t = start;
    let mut i = 0;
    let mut sides = 0;
    while t < end - 0.01 {
        // A jump or crash a little way on: a camera by the track for it,
        // the moment a little past halfway through, as trailer mode
        // stands one.
        let moment = moments.iter().copied().find(|&m| m > t + EVENT_SHORTEST * MID && m < t + EVENT_LONGEST * MID);
        let (cam, length) = match moment {
            Some(m) => (Cam::Low, ((m - t) / MID).clamp(EVENT_SHORTEST, EVENT_LONGEST)),
            None => {
                let c = round[i % round.len()];
                i += 1;
                c
            }
        };
        let mut to = (t + length).min(end);
        // Not a scrap of a cut at the end.
        if end - to < 1.5 {
            to = end;
        }
        let flip = cam == Cam::Side && {
            sides += 1;
            sides % 2 == 0
        };
        out.push(Cut { from: t, to, cam, flip });
        t = to;
    }
    out
}

/// The cuts for one film camera: the moving ones all the tape long, the
/// one by the track set again every few seconds (and for each jump).
pub fn film_cuts(path: &[Sample], start: f32, end: f32, cam: Cam) -> Vec<Cut> {
    match cam {
        Cam::Low => cuts(path, start, end, &[(Cam::Low, 5.0)]),
        _ => vec![Cut { from: start, to: end.max(start), cam, flip: false }],
    }
}

/// The film camera running over a tape.
pub struct Cams {
    /// The film camera, or none for the TV director.
    kind: Option<Cam>,
    rider: usize,
    path: Vec<Sample>,
    cuts: Vec<Cut>,
    /// The cut showing, and its camera.
    live: Option<(usize, Director)>,
    /// The tape time last shown.
    last: f32,
}

impl Cams {
    /// `kind` none: the TV director.
    pub fn new(rp: &Replay, rider: usize, terrain: &Terrain, kind: Option<Cam>) -> Cams {
        let path = rider_path(rp, rider, terrain);
        let (start, end) = (rp.start(), rp.end());
        let cuts = match kind {
            Some(c) => film_cuts(&path, start, end, c),
            None => cuts(&path, start, end, &ROUND),
        };
        Cams { kind, rider, path, cuts, live: None, last: f32::NAN }
    }

    /// Whether these are the cameras for `kind` on `rider`.
    pub fn fits(&self, kind: Option<Cam>, rider: usize) -> bool {
        self.kind == kind && self.rider == rider
    }

    /// The cut at tape time `time`.
    fn cut_at(&self, time: f32) -> Option<usize> {
        if self.cuts.is_empty() {
            return None;
        }
        Some(self.cuts.partition_point(|c| c.to <= time).min(self.cuts.len() - 1))
    }

    /// The camera's eye and target (game coordinates) and field of view
    /// at tape time `time`. `game` is the race camera's own.
    pub fn camera(&mut self, time: f32, view: &View, game: (Vec3, Vec3), game_fov: f32, scene: &Scene) -> (Vec3, Vec3, f32) {
        let Some(i) = self.cut_at(time) else { return (game.0, game.1, game_fov) };
        let step = if self.last.is_nan() { 0.0 } else { time - self.last };
        self.last = time;
        // A new cut, or the tape wound or put back to In: the camera
        // starts afresh rather than swinging across.
        let jumped = step.abs() > 0.5;
        if jumped || self.live.as_ref().is_none_or(|(at, _)| *at != i) {
            let cut = self.cuts[i];
            let mut shot = Shot::new(0);
            shot.cam = cut.cam;
            shot.at = At::Clock(0.0);
            shot.length = (cut.to - cut.from).max(0.1);
            if cut.flip {
                shot.side = Some(-13.0);
            }
            self.live = Some((i, Director::new(shot, &self.path, cut.from, scene, None)));
        }
        let (_, director) = self.live.as_mut().expect("set above");
        let from = self.cuts[i].from;
        director.camera(view, game, game_fov, time - from, step.abs(), scene)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn path(seconds: f32, jump_at: Option<f32>) -> Vec<Sample> {
        let n = (seconds * RATE) as usize;
        (0..=n)
            .map(|i| {
                let time = i as f32 / RATE;
                let airborne = jump_at.is_some_and(|j| time >= j && time < j + 1.2);
                Sample { time, at: Vec3::new(time * 40.0, 0.0, 0.0), velocity: Vec3::X * 40.0, airborne, crashed: false }
            })
            .collect()
    }

    #[test]
    fn the_cuts_cover_the_tape_end_to_end() {
        let p = path(60.0, None);
        let c = cuts(&p, 0.0, 60.0, &ROUND);
        assert_eq!(c.first().unwrap().from, 0.0);
        assert_eq!(c.last().unwrap().to, 60.0);
        for w in c.windows(2) {
            assert_eq!(w[0].to, w[1].from);
            assert_ne!(w[0], w[1]);
        }
        // The round goes on: more than one kind of camera.
        assert!(c.iter().any(|x| x.cam == Cam::Chase) && c.iter().any(|x| x.cam == Cam::Low));
        // The two cameras alongside are on either side.
        let sides: Vec<bool> = c.iter().filter(|x| x.cam == Cam::Side).map(|x| x.flip).collect();
        assert!(sides.contains(&true) && sides.contains(&false), "{sides:?}");
        // No scrap at the end.
        assert!(c.last().unwrap().to - c.last().unwrap().from >= 1.5);
    }

    #[test]
    fn a_big_jump_gets_a_camera_by_the_track() {
        let p = path(40.0, Some(12.0));
        let c = cuts(&p, 0.0, 40.0, &ROUND);
        let mid = 12.6;
        let cut = c.iter().find(|x| x.from <= mid && x.to > mid).unwrap();
        assert_eq!(cut.cam, Cam::Low);
        // The jump a little past halfway through it.
        let f = (mid - cut.from) / (cut.to - cut.from);
        assert!((f - MID).abs() < 0.15, "{f} {cut:?}");
    }

    #[test]
    fn one_film_camera() {
        let p = path(30.0, None);
        assert_eq!(film_cuts(&p, 2.0, 30.0, Cam::Chase), [Cut { from: 2.0, to: 30.0, cam: Cam::Chase, flip: false }]);
        let low = film_cuts(&p, 0.0, 30.0, Cam::Low);
        assert!(low.len() >= 5 && low.iter().all(|c| c.cam == Cam::Low));
    }
}
