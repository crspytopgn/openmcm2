//! Pad vibration from the player's riding: a thump on landing, as hard
//! as the bike comes down, a knock over a sharp bump, a knock as hard as
//! the hit when the bike runs into something without crashing (a tree, a
//! fence, another rider; not steering, however sharp), a jolt as a crash
//! starts, a thump each time the thrown rider hits the ground and, while
//! they slide and roll, a rumble as strong as they are fast that judders
//! like rough ground and dies away as they come to rest. Not the game's:
//! its DirectInput force feedback was for joysticks that had it, and is
//! not studied here. The profile's Force Feedback box turns it on and its
//! slider sets the strength.

use glam::Vec3;

/// A landing falling slower than this, ft/s, is felt not at all…
const SOFT: f32 = 5.0;
/// …and one this fast at full strength (a level landing crashes the
/// game's bike from 44).
const HARD: f32 = 32.0;
/// A rise in speed upwards in one frame on the ground, ft/s, that
/// counts as a bump, and the rise felt at full strength.
const BUMP: f32 = 4.0;
const BUMP_FULL: f32 = 14.0;
/// A change in the bike's speed along the ground in one frame, ft/s, that
/// is a hit, and the change felt at full strength. Measured on a PS5 at
/// 120 fps: steering at speed turns the bike's motion by up to 6.5 a
/// frame, running into trees, fences and riders by 14 to 35.
const HIT: f32 = 10.0;
const HIT_FULL: f32 = 30.0;
/// The tumbling rider's rumble at full speed, heavy and light motor…
const TUMBLE: [f32; 2] = [0.4, 0.55];
/// …felt from this speed, ft/s, and at full strength from this one.
const TUMBLE_SLOW: f32 = 2.0;
const TUMBLE_FAST: f32 = 30.0;
/// The judder: bumps per foot slid, and how deep each one dips (0 a
/// steady rumble, 1 to nothing between bumps).
const JUDDER_PER_FT: f32 = 0.18;
const JUDDER_DEPTH: f32 = 0.6;

/// What the vibration needs of the player's bike each frame.
#[derive(Debug, Clone, Copy, Default)]
pub struct Feel {
    pub airborne: bool,
    pub crashed: bool,
    /// The thrown rider touching the ground.
    pub tumbling: bool,
    pub velocity: Vec3,
    /// The thrown rider's velocity (zero when not thrown).
    pub rider_velocity: Vec3,
}

/// One kick: both motors' strengths, fading to nothing over its length.
struct Pulse {
    strength: [f32; 2],
    left: f32,
    length: f32,
}

#[derive(Default)]
pub struct Rumble {
    last: Option<Feel>,
    /// How fast the bike was falling on its last frame in the air.
    fall: f32,
    /// How fast the thrown rider was falling on their last frame off the
    /// ground.
    rider_fall: f32,
    /// Where the judder is, in bumps.
    judder: f32,
    pulses: Vec<Pulse>,
}

impl Rumble {
    /// The heavy and light motors' strengths for this frame, 0 to 1.
    pub fn update(&mut self, now: Feel, dt: f32) -> [f32; 2] {
        if let Some(was) = self.last {
            if now.airborne {
                self.fall = -now.velocity.y;
            } else if was.airborne {
                // Touching down: the bike's speed now is after the hit, so
                // the fall is the last frame in the air's.
                let s = ((self.fall - SOFT) / (HARD - SOFT)).clamp(0.0, 1.0);
                if s > 0.0 {
                    let wreck = if now.crashed { 0.5 } else { 1.0 };
                    self.kick([(0.2 + 0.8 * s) * wreck, (0.3 + 0.7 * s) * wreck], 0.18 + 0.27 * s);
                }
            } else if !now.crashed {
                let rise = now.velocity.y - was.velocity.y;
                let s = ((rise - BUMP) / (BUMP_FULL - BUMP)).clamp(0.0, 1.0);
                if s > 0.0 {
                    self.kick([0.25 + 0.45 * s, 0.35 + 0.45 * s], 0.11);
                }
            }
            // Running into something and riding on: the bike's speed along
            // the ground jumps (a landing's own change is its thump's).
            if !now.crashed && !was.crashed && now.airborne == was.airborne {
                let d = now.velocity - was.velocity;
                let hit = Vec3::new(d.x, 0.0, d.z).length();
                let s = ((hit - HIT) / (HIT_FULL - HIT)).clamp(0.0, 1.0);
                if s > 0.0 {
                    eprintln!("rumble: a hit, {hit:.1} ft/s in a frame");
                    self.kick([0.35 + 0.65 * s, 0.25 + 0.55 * s], 0.1 + 0.15 * s);
                }
            }
            if now.crashed && !was.crashed {
                self.kick([1.0, 1.0], 0.6);
            }
            // The thrown rider hitting the ground again: a thump as hard as
            // they come down, like a landing's but shorter.
            if now.crashed && was.crashed {
                if !now.tumbling {
                    self.rider_fall = -now.rider_velocity.y;
                } else if !was.tumbling {
                    let s = ((self.rider_fall - SOFT) / (HARD - SOFT)).clamp(0.0, 1.0);
                    if s > 0.0 {
                        self.kick([0.3 + 0.6 * s, 0.4 + 0.5 * s], 0.12 + 0.2 * s);
                    }
                }
            }
        }
        if !now.crashed {
            self.rider_fall = 0.0;
        }
        self.last = Some(now);

        let mut out = [0.0; 2];
        if now.tumbling {
            let speed = now.rider_velocity.length();
            let s = ((speed - TUMBLE_SLOW) / (TUMBLE_FAST - TUMBLE_SLOW)).clamp(0.0, 1.0);
            self.judder += speed * JUDDER_PER_FT * dt;
            let judder = 1.0 - JUDDER_DEPTH * (self.judder * std::f32::consts::PI).sin().abs();
            out = TUMBLE.map(|t| t * s * judder);
        }
        for p in &mut self.pulses {
            let fade = p.left / p.length;
            for (o, s) in out.iter_mut().zip(p.strength) {
                *o = o.max(s * fade);
            }
            p.left -= dt;
        }
        self.pulses.retain(|p| p.left > 0.0);
        out
    }

    /// Starts again, for a new race or a restart.
    pub fn reset(&mut self) {
        *self = Rumble::default();
    }

    fn kick(&mut self, strength: [f32; 2], length: f32) {
        self.pulses.push(Pulse { strength, left: length, length });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DT: f32 = 1.0 / 60.0;

    fn air(vy: f32) -> Feel {
        Feel { airborne: true, velocity: Vec3::new(0.0, vy, 30.0), ..Default::default() }
    }

    fn ground(vy: f32) -> Feel {
        Feel { velocity: Vec3::new(0.0, vy, 30.0), ..Default::default() }
    }

    #[test]
    fn landings_thump_as_hard_as_they_come_down() {
        let land = |fall: f32| {
            let mut r = Rumble::default();
            r.update(ground(0.0), DT);
            r.update(air(-fall), DT);
            r.update(ground(0.0), DT)
        };
        assert_eq!(land(5.0), [0.0; 2], "a hop is not felt");
        let (soft, hard) = (land(15.0), land(35.0));
        assert!(soft[0] > 0.0 && hard[0] > soft[0] && hard[1] > soft[1]);
        assert!(land(80.0)[0] <= 1.0);
    }

    #[test]
    fn a_kick_fades_out() {
        let mut r = Rumble::default();
        r.update(ground(0.0), DT);
        r.update(air(-40.0), DT);
        let first = r.update(ground(0.0), DT);
        let next = r.update(ground(0.0), DT);
        assert!(next[0] < first[0]);
        for _ in 0..60 {
            r.update(ground(0.0), DT);
        }
        assert_eq!(r.update(ground(0.0), DT), [0.0; 2]);
    }

    #[test]
    fn crashes_jolt_and_tumbling_rumbles() {
        let mut r = Rumble::default();
        r.update(ground(0.0), DT);
        let crash = Feel { crashed: true, ..ground(0.0) };
        assert_eq!(r.update(crash, DT), [1.0, 1.0]);
        for _ in 0..60 {
            r.update(crash, DT);
        }
        assert_eq!(r.update(crash, DT), [0.0; 2]);
        let fast = Feel { tumbling: true, rider_velocity: Vec3::new(0.0, 0.0, 40.0), ..crash };
        let first = r.update(fast, DT);
        assert!(first[0] > 0.0 && first[0] <= TUMBLE[0] && first[1] <= TUMBLE[1]);
    }

    #[test]
    fn a_slide_rumbles_as_fast_as_it_goes_and_judders() {
        let crash = |v: f32| Feel {
            crashed: true,
            tumbling: true,
            rider_velocity: Vec3::new(v, 0.0, 0.0),
            ..ground(0.0)
        };
        let mut r = Rumble::default();
        r.update(crash(0.0), DT);
        // At a steady fast slide: it comes and goes, never above full.
        let felt: Vec<f32> = (0..60).map(|_| r.update(crash(30.0), DT)[0]).collect();
        let (lo, hi) = felt.iter().fold((f32::MAX, 0.0f32), |(l, h), &v| (l.min(v), h.max(v)));
        assert!(hi <= TUMBLE[0] + 1e-6 && hi > 0.3, "{hi}");
        assert!(lo < hi * 0.6, "a judder, not a steady buzz: {lo}..{hi}");
        // Slower is weaker, and at rest nothing.
        let mean = |r: &mut Rumble, v: f32| (0..60).map(|_| r.update(crash(v), DT)[0]).sum::<f32>() / 60.0;
        let (fast, slow) = (mean(&mut r, 30.0), mean(&mut r, 8.0));
        assert!(slow < fast * 0.5, "{slow} vs {fast}");
        assert_eq!(r.update(crash(1.0), DT), [0.0; 2], "come to rest");
    }

    #[test]
    fn the_thrown_rider_thumps_down_as_hard_as_they_fall() {
        let hit = |fall: f32| {
            let mut r = Rumble::default();
            let thrown = |vy: f32, touching: bool| Feel {
                crashed: true,
                tumbling: touching,
                rider_velocity: Vec3::new(0.0, vy, 0.0),
                ..ground(0.0)
            };
            r.update(thrown(0.0, false), DT);
            for _ in 0..60 {
                r.update(thrown(-fall, false), DT); // the crash's jolt dies away
            }
            r.update(thrown(0.0, true), DT)
        };
        assert_eq!(hit(3.0), [0.0; 2], "a roll, not a fall: rest is nothing");
        let (soft, hard) = (hit(12.0), hit(30.0));
        assert!(soft[0] > 0.0 && hard[0] > soft[0], "{soft:?} {hard:?}");
    }

    #[test]
    fn running_into_something_knocks_as_hard_as_the_hit() {
        let hit = |from: Vec3, to: Vec3| {
            let mut r = Rumble::default();
            r.update(Feel { velocity: from, ..Default::default() }, DT);
            r.update(Feel { velocity: to, ..Default::default() }, DT)
        };
        let ahead = Vec3::new(0.0, 0.0, 40.0);
        // A rider's shove sideways, a tree that stops the bike.
        let (shove, tree) = (hit(ahead, Vec3::new(14.0, 0.0, 36.0)), hit(ahead, Vec3::new(0.0, 0.0, 5.0)));
        assert!(shove[0] > 0.0 && tree[0] > shove[0], "{shove:?} {tree:?}");
        assert!(tree[0] <= 1.0);
        // Braking hard and steering at speed are not hits (the sharpest
        // turn measured on the console: 6.5 ft/s in a frame).
        assert_eq!(hit(ahead, Vec3::new(0.0, 0.0, 39.0)), [0.0; 2]);
        assert_eq!(hit(ahead, Vec3::new(6.4, 0.0, 39.5)), [0.0; 2]);
        // Nor is a crash's own frame (it has its jolt) or a landing's.
        let mut r = Rumble::default();
        r.update(Feel { velocity: ahead, airborne: true, ..Default::default() }, DT);
        let land = r.update(Feel { velocity: Vec3::new(0.0, 0.0, 20.0), ..Default::default() }, DT);
        assert_eq!(land, [0.0; 2], "a gentle landing that slows the bike");
    }

    #[test]
    fn riding_along_is_still() {
        let mut r = Rumble::default();
        for i in 0..120 {
            // Gentle ground: up and down at a few ft/s, round a bend while
            // speeding up.
            let (vy, a) = ((i as f32 * 0.1).sin() * 4.0, i as f32 * 0.02);
            let v = Vec3::new(a.sin() * (30.0 + i as f32 * 0.2), vy, a.cos() * (30.0 + i as f32 * 0.2));
            assert_eq!(r.update(Feel { velocity: v, ..Default::default() }, DT), [0.0; 2]);
        }
    }
}
