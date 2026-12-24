//! The rider's and the bike's riding poses (KrustyBike 0x48f390 picks them
//! each frame, 0x48fe50 plays them through 0x4aa250, 0x4aa2b0 and
//! 0x4aa6b0): Rider.mcf's turn and lean motions mixed by the steer, the
//! rider's weight fore and aft, and the rear tyre's speed.
//!
//! Each turn motion sweeps the bars from the centre to full right and
//! back (its first half), then to full left and back (its second half).
//! The steer picks a phase through it (`f_65c`), and a small state
//! machine (`f_520`) keeps where a turn is: steering in plays the lean-in
//! quarter, and once the bars have passed 0.9 and come back, the return
//! quarter plays instead, so the rider swings back through the centre.
//!
//! The rider's place fore and aft (`f_640`, 0.25 back to 0.75 forward,
//! eased over 0.126 s) picks two neighbouring motions of three (forward,
//! centred, back) and how much of each (`f_650`, `f_654`). At 14 ft/s and
//! more the rider rides the Lean motions (Turn1D–3D); slower, the Turn
//! motions (LeanR01–03, foot out) mix in, all of them at a standstill
//! (`f_660`). In the air with the air pose on, the cross-up motions
//! (CrosOv1–3) play at the air pose's phase instead, and the bike plays
//! CrosBik1–3. Backing up plays BackUpTop at the steer and BackUpBottom,
//! the paddling legs, at the paddle's phase.

/// The rider's motions by the game's index (`f_66c[i]`, set up in
/// 0x4087e0); index 9 is never loaded.
const RIDER: [&str; 17] = [
    "LeanR01", "LeanR02", "LeanR03", "Turn1D", "Turn1U", "Turn2D", "Turn2U", "Turn3D", "Turn3U", "",
    "Wheelie", "CrosOv1", "CrosOv2", "CrosOv3", "LookBack", "Victory", "BackUpTop",
];
/// The bike's (`f_6b4[i]`): the bars' turn, or the cross-up.
const BIKE: [&str; 17] = [
    "BLeanR02", "BLeanR02", "BLeanR02", "BTurn2D", "BTurn2U", "BTurn2D", "BTurn2U", "BTurn2D",
    "BTurn2U", "", "BWheelie", "CrosBik1", "CrosBik2", "CrosBik3", "BLookBack", "", "bBackUpTop",
];
const BACK_UP_BOTTOM: &str = "BackUpBottom";
/// `f_650` while backing up.
const BACKING: usize = 16;
/// The first cross-up row.
const CROSS: usize = 11;

/// Below this rear tyre speed the slow motions mix in, ft/s (0x5558f8),
/// all of them at a standstill (1/14, 0x5558ec).
const SLOW: f32 = 14.0;
/// The fore-aft place's lag, s: 6.3 steps of 0.02 (0x555b64).
const PLACE_LAG: f32 = 0.126;
/// Bars past this are a full turn, whose return plays on the way back
/// (0x5558d8).
const FULL: f32 = 0.9;
/// Bars within this of the centre end the return (0x5558d0).
const CENTRE: f32 = 0.032;
/// The air pose turns on with the front tyre this far clear and the rear
/// 1 ft (0x5557e0, 0x5558c8).
const AIR_FRONT: f32 = 2.0;
const AIR_REAR: f32 = 1.0;

/// What a frame's pose reads from the bike.
#[derive(Debug, Clone, Copy, Default)]
pub struct Inputs {
    /// The bars as the game reads them (`f_504`): −1..1, left positive.
    pub steer: f32,
    /// The rider's weight (`f_508`): −1 (back) to 1 (forward).
    pub lean: f32,
    /// The computer's riders skip the lag (0x414000 sets `f_640` straight
    /// from the lean).
    pub computer: bool,
    pub bike: mm2_physics::bike::PoseInputs,
    /// How fast the bike falls, ft/s (down positive): only for the drawn
    /// landing squat (`Eased`).
    pub fall: f32,
}

/// A motion to mix: its name, the phase through it (0 to 1), its weight,
/// and its layer (a later layer replaces the frames it moves).
pub type Mix = (&'static str, f32, f32, u8);

/// One rider's pose between frames.
#[derive(Debug, Clone, Copy)]
pub struct Pose {
    /// `f_520`: 1 steering, 2 at full right, 3 coming back from it, 4 at
    /// full left, 5 coming back from that.
    state: u8,
    /// `f_65c`, the phase through the turn motions.
    phase: f32,
    /// `f_640`, the rider's place fore and aft.
    place: f32,
    /// The bars last frame (`f_510`).
    last: f32,
    /// The air pose was on last frame.
    air: bool,
}

impl Default for Pose {
    /// As a reset leaves it (0x408450).
    fn default() -> Self {
        Pose {
            state: 1,
            phase: 0.5,
            place: 0.5,
            last: 0.0,
            air: false,
        }
    }
}

impl Pose {
    /// Moves on by `dt` seconds and returns the rider's and the bike's
    /// mixes, and whether the bike is drawn crossed up by its motion
    /// (rather than by the physics' turn).
    pub fn update(&mut self, i: &Inputs, dt: f32) -> (Vec<Mix>, Vec<Mix>) {
        // The weight's lag (0x406ee0, every step).
        let target = 0.5 + 0.25 * i.lean.clamp(-1.0, 1.0);
        if i.computer {
            self.place = target;
        } else {
            self.place += (target - self.place) * dt.min(PLACE_LAG) / PLACE_LAG;
        }
        let b = &i.bike;
        let s = i.steer;
        let x = (0.75 - self.place) * 3.99;
        // round(x − 0.5) in the FPU's round-to-even.
        let row = (x - 0.5).round_ties_even().max(0.0) as usize;
        let front = if b.airborne || b.rear_down { -b.depth[0] } else { 0.0 };
        let clear = b.airborne && front > AIR_FRONT && b.depth[1] < -AIR_REAR;
        let (rows, weight, slow);
        match b.air_pose.filter(|_| clear) {
            Some(p) => {
                // In the air: the cross-ups, at the air pose's phase.
                self.air = true;
                self.phase = p;
                rows = (row + CROSS, (row + CROSS + 1).min(CROSS + 2));
                weight = x - row as f32;
                slow = None;
            }
            None => {
                if self.air {
                    // The pose ended (0x40d9d0): carry on from the bars.
                    self.air = false;
                    self.state = resume(s);
                }
                if let Some(paddle) = b.paddle.filter(|_| b.rear_speed <= SLOW) {
                    self.steer(s);
                    self.last = s;
                    let rider = vec![
                        (RIDER[BACKING], self.phase, 1.0, 0),
                        (BACK_UP_BOTTOM, paddle, 1.0, 1),
                    ];
                    return (rider, vec![(BIKE[BACKING], self.phase, 1.0, 0)]);
                }
                self.steer(s);
                if b.rear_speed <= SLOW {
                    // LeanR rows, with the Turn D rows mixed in by speed.
                    let d = row * 2 + 3;
                    rows = (row, row + 1);
                    weight = x - row as f32;
                    slow = Some((d, (d + 2).min(8), (SLOW - b.rear_speed) / SLOW));
                } else {
                    // Turn{row+1}D and the next.
                    let r = row * 2 + 3;
                    rows = (r, r + 2);
                    // Fully back (out of reach, as x stays under 2) the
                    // speed would pick between the last two.
                    weight = match row {
                        2 if b.rear_speed <= 32.0 => (b.rear_speed - SLOW) * 0.0555,
                        _ => x - row as f32,
                    };
                    slow = None;
                }
            }
        }
        self.last = s;
        let w = weight.clamp(0.0, 1.0);
        let p = self.phase;
        let pair = |names: &[&'static str; 17], scale: f32| {
            [
                (names[rows.0], p, (1.0 - w) * scale, 0),
                (names[rows.1], p, w * scale, 0),
            ]
        };
        match slow {
            Some((c, d, g)) => {
                // 0x4aa6b0: (A, B) and (C, D) by the weight, then the two
                // by 1 − g.
                let g = g.clamp(0.0, 1.0);
                let mut rider = pair(&RIDER, g).to_vec();
                rider.push((RIDER[c], p, (1.0 - w) * (1.0 - g), 0));
                rider.push((RIDER[d], p, w * (1.0 - g), 0));
                let mut bike = pair(&BIKE, g).to_vec();
                bike.push((BIKE[c], p, (1.0 - w) * (1.0 - g), 0));
                bike.push((BIKE[d], p, w * (1.0 - g), 0));
                (rider, bike)
            }
            None => (pair(&RIDER, 1.0).to_vec(), pair(&BIKE, 1.0).to_vec()),
        }
    }

    /// Whether the bike's cross-up motion is playing: the bike is then
    /// drawn turned by it, not by the physics.
    pub fn crossed(&self) -> bool {
        self.air
    }

    /// The bars' phase through the turn motions on the ground (0x48f390's
    /// `f_520` switch).
    fn steer(&mut self, s: f32) {
        // The lean-in quarters: right 0 to 0.25, left 0.5 to 0.75.
        let right = || (-0.25 * s).clamp(0.0, 0.25);
        let left = || (0.25 * s + 0.5).clamp(0.5, 0.75);
        self.phase = match self.state {
            1 => {
                if s >= 0.0 {
                    if s > FULL {
                        self.state = 4;
                    }
                    left()
                } else {
                    if s < -FULL {
                        self.state = 2;
                    }
                    right()
                }
            }
            2 => {
                if self.last < s {
                    self.state = 3;
                    (0.25 * s + 0.5).clamp(0.25, 0.5)
                } else {
                    right()
                }
            }
            3 => {
                if s <= -CENTRE {
                    (0.25 * s + 0.5).clamp(0.25, 0.5)
                } else {
                    self.state = 1;
                    if s >= 0.0 {
                        left()
                    } else {
                        right()
                    }
                }
            }
            4 => {
                if s < self.last {
                    self.state = 5;
                    (1.0 - 0.25 * s).clamp(0.75, 1.0)
                } else {
                    left()
                }
            }
            _ => {
                if s >= CENTRE {
                    (1.0 - 0.25 * s).clamp(0.75, 1.0)
                } else {
                    self.state = 1;
                    // As the game has it: the centre either way.
                    if s < 0.0 {
                        0.5
                    } else {
                        right()
                    }
                }
            }
        };
    }
}

/// The steer state the bars leave when the air pose ends (0x40d9d0).
fn resume(s: f32) -> u8 {
    if s > 0.0 {
        if s > FULL {
            4
        } else if s >= CENTRE {
            5
        } else {
            1
        }
    } else if s >= -FULL {
        if s <= -CENTRE {
            3
        } else {
            1
        }
    } else {
        2
    }
}

/// Taunting (action 9, "Taunting", Space from the factory): in the air
/// with the air pose on, the rider looks round at the nearest rider
/// (0x48f230 starts it, 0x48fe50 runs it). LookBack and bLookBack play at
/// a phase 0.5 ± the turn of the head: it turns toward the rider, follows
/// it while it is near, holds 0.24 s and turns back. It counts as a trick
/// (`f_430`), so landing before it is over throws the rider.
#[derive(Debug, Clone, Copy)]
pub struct Taunt {
    /// The rider looked at.
    pub target: usize,
    /// Where the rider is, from the bike's heading (`f_1558`), rad.
    angle: f32,
    /// The head's goal and where it is, in its own units (`f_1550`,
    /// `f_1554`); in the hold, the hold's time left.
    aim: f32,
    at: f32,
    turning: bool,
    settling: bool,
}

/// Turns of the head, in its units per radian of the rider's angle
/// (0x559538 × 0x55584c), and phase per unit (0x559554).
const HEAD: f32 = 0.369_63 * 0.7;
const HEAD_PHASE: f32 = 0.71;
/// The farthest the head turns, rad (0x559540).
const HEAD_MAX: f32 = 2.7;
/// Riders nearer than this to straight ahead are not looked at, rad
/// (0x559544).
const TAUNT_MIN: f32 = 0.698;
const TAUNT_HOLD: f32 = 0.24;

impl Taunt {
    /// Starts looking at rider `target`, `angle` from the bike's heading,
    /// unless it is ahead.
    pub fn start(target: usize, angle: f32) -> Option<Taunt> {
        if angle.abs() <= TAUNT_MIN {
            return None;
        }
        let (angle, aim) = if angle > HEAD_MAX {
            (HEAD_MAX, 0.7)
        } else if angle < -HEAD_MAX {
            (-HEAD_MAX, -0.7)
        } else {
            (angle, angle * HEAD)
        };
        Some(Taunt {
            target,
            angle,
            aim,
            at: 0.0,
            turning: true,
            settling: false,
        })
    }

    /// The phase through LookBack this frame, with the target `angle` from
    /// the heading now; `None` once it is over.
    pub fn update(&mut self, dt: f32, angle: f32) -> Option<f32> {
        let phase = |u: f32| Some(u * HEAD_PHASE + 0.5);
        if self.settling {
            // Back to the front.
            if self.aim >= 0.0 {
                self.at -= dt;
                if self.at >= 0.0 {
                    return phase(self.at);
                }
            } else {
                self.at += dt;
                if self.at <= 0.0 {
                    return phase(self.at);
                }
            }
            return None;
        }
        if !self.turning {
            // The hold.
            self.at -= dt;
            if self.at < 0.0 {
                let u = self.angle * HEAD;
                self.settling = true;
                self.at = u;
                self.aim = u;
                return phase(u);
            }
            return phase(self.angle * HEAD);
        }
        let toward = self.aim.signum();
        if self.aim != 0.0 {
            self.at += dt * toward;
            if (self.aim - self.at) * toward >= 0.0 {
                if (self.aim - self.at) * toward >= 0.1 {
                    return phase(self.at);
                }
                // Near the goal: follow the rider.
                let u = angle * HEAD;
                if (angle - self.angle) * toward >= 0.0 {
                    if angle.abs() <= HEAD_MAX {
                        self.angle = angle;
                        self.aim = u;
                    } else {
                        self.angle = HEAD_MAX * toward;
                        self.aim = 0.7 * toward;
                    }
                    return phase(self.at);
                }
                if (u - self.at) * toward >= 0.0 {
                    self.angle = angle;
                    self.aim = u;
                    return phase(self.at);
                }
                // It has gone past the head: hold where the head is.
                self.angle = self.at / HEAD;
                self.at = TAUNT_HOLD;
                self.turning = false;
                return phase(self.at);
            }
        }
        self.turning = false;
        self.at = TAUNT_HOLD;
        phase(self.angle * HEAD)
    }
}

/// The angle from a bike at `from` heading along `forward` to `to`, as the
/// game measures it (atan2 of x over z, less the heading), −π..π.
pub fn angle_to(from: glam::Vec3, forward: glam::Vec3, to: glam::Vec3) -> f32 {
    use std::f32::consts::{PI, TAU};
    let d = to - from;
    let mut a = d.x.atan2(d.z) - forward.x.atan2(forward.z);
    if a < -PI {
        a += TAU;
    } else if a > PI {
        a -= TAU;
    }
    a
}

/// How long the drawn bars and weight take to follow the real ones with
/// the Enhanced look's `ease` on, s: about the time a rider's arms and
/// body take to swing into a turn and back.
const STEER_EASE: f32 = 0.12;
const LEAN_EASE: f32 = 0.1;
/// The drawn bars' fastest swing, full lock per second: a keyboard's
/// let-go (the bars jump to the centre in one step) or a stick's flick
/// takes at least a quarter of a second from full lock.
const STEER_SWING: f32 = 4.0;

/// A value eased toward a target as a critically damped spring: no
/// overshoot, smooth both into and out of a move, and the same at any
/// frame rate.
#[derive(Debug, Clone, Copy, Default)]
pub struct Ease {
    value: f32,
    rate: f32,
    primed: bool,
}

impl Ease {
    /// Moves on by `dt` toward `target`, settling in about `time` s and
    /// moving at most `fastest` a second; returns where it is.
    pub fn follow(&mut self, target: f32, dt: f32, time: f32, fastest: f32) -> f32 {
        if !self.primed || !target.is_finite() || !self.value.is_finite() {
            *self = Ease { value: target, rate: 0.0, primed: true };
            return target;
        }
        if dt <= 0.0 {
            return self.value;
        }
        let omega = 2.0 / time;
        let x = omega * dt;
        let decay = 1.0 / (1.0 + x + 0.48 * x * x + 0.235 * x * x * x);
        let most = fastest * time;
        let change = (self.value - target).clamp(-most, most);
        let goal = self.value - change;
        let temp = (self.rate + omega * change) * dt;
        self.rate = (self.rate - omega * temp) * decay;
        let mut out = goal + (change + temp) * decay;
        // Never past the target.
        if (target - self.value > 0.0) == (out > target) {
            out = target;
            self.rate = (out - target) / dt;
        }
        self.value = out;
        out
    }

    /// Jumps straight to `value`, as after a crash or a restart.
    pub fn reset(&mut self) {
        self.primed = false;
    }
}

/// The riding pose as drawn with the Enhanced look's `ease` on: the same
/// motions as the game's (`Pose`), fed bars and weight that swing in and
/// out smoothly rather than in the keyboard's steps, so the rider's body
/// and the bars move as a real rider's do. Only the picture: the riding,
/// the rider's probes and the tapes use the game's own pose.
#[derive(Debug, Clone, Copy, Default)]
pub struct Eased {
    pose: Pose,
    steer: Ease,
    lean: Ease,
    /// In the air last frame, and how fast it was falling then, ft/s.
    air: bool,
    fall: f32,
    /// The landing squat (0 to 1, drawn by crate::ride_fit::SquatRig)
    /// and how fast it moves, a second.
    squat: f32,
    squat_rate: f32,
}

/// Landings falling slower than this, ft/s, aren't soaked up; this much
/// faster is a full squat.
const SQUAT_FROM: f32 = 5.0;
const SQUAT_SPAN: f32 = 20.0;
/// The squat's spring: how quickly it goes down and comes back (rad/s)
/// and how damped (a little under critical, so the rider rises back just
/// past straight and settles).
const SQUAT_SPRING: f32 = 9.0;
const SQUAT_DAMPING: f32 = 0.6;
/// The kick a full landing gives the spring, so that it bottoms out at
/// about 1 (the damped spring's first peak from rest is 0.53 of
/// kick / spring with this damping).
const SQUAT_KICK: f32 = SQUAT_SPRING / 0.53;

impl Eased {
    /// The rider's and the bike's mixes as drawn, for the frame's `i`.
    pub fn update(&mut self, i: &Inputs, dt: f32) -> (Vec<Mix>, Vec<Mix>) {
        self.land(i.bike.airborne, i.fall, dt);
        let mut eased = *i;
        eased.steer = self.steer.follow(i.steer, dt, STEER_EASE, STEER_SWING).clamp(-1.0, 1.0);
        eased.lean = self.lean.follow(i.lean, dt, LEAN_EASE, f32::INFINITY).clamp(-1.0, 1.0);
        self.pose.update(&eased, dt)
    }

    /// Starts again from the game's pose, as when it isn't drawn eased.
    pub fn reset(&mut self, pose: &Pose) {
        self.pose = *pose;
        self.steer.reset();
        self.lean.reset();
        (self.air, self.fall, self.squat, self.squat_rate) = (false, 0.0, 0.0, 0.0);
    }

    /// How deep the rider squats now, 0 to 1.
    pub fn squat(&self) -> f32 {
        self.squat.clamp(0.0, 1.0)
    }

    /// The landing squat: touching down after falling at `fall` ft/s kicks
    /// it down by how hard the landing was; then it springs back up.
    fn land(&mut self, airborne: bool, fall: f32, dt: f32) {
        if airborne {
            self.air = true;
            self.fall = fall.max(0.0);
        } else if self.air {
            self.air = false;
            let hard = ((self.fall - SQUAT_FROM) / SQUAT_SPAN).clamp(0.0, 1.0);
            self.squat_rate += hard * SQUAT_KICK;
        }
        // In small steps, the same at any frame rate.
        let mut left = dt.clamp(0.0, 0.25);
        while left > 1e-6 {
            let h = left.min(1.0 / 240.0);
            let pull = -SQUAT_SPRING * SQUAT_SPRING * self.squat - 2.0 * SQUAT_DAMPING * SQUAT_SPRING * self.squat_rate;
            self.squat_rate += pull * h;
            self.squat += self.squat_rate * h;
            left -= h;
        }
        if !self.squat.is_finite() || !self.squat_rate.is_finite() {
            (self.squat, self.squat_rate) = (0.0, 0.0);
        }
    }
}

/// The rider's and the bike's motions while taunting.
pub fn taunting(phase: f32) -> (Vec<Mix>, Vec<Mix>) {
    (vec![(RIDER[14], phase, 1.0, 0)], vec![(BIKE[14], phase, 1.0, 0)])
}

#[cfg(test)]
mod tests {
    use super::*;
    use mm2_physics::bike::PoseInputs;

    fn riding(speed: f32) -> Inputs {
        Inputs {
            bike: PoseInputs {
                rear_down: true,
                rear_speed: speed,
                ..Default::default()
            },
            ..Default::default()
        }
    }

    fn main(mix: &[Mix]) -> Mix {
        *mix.iter().max_by(|a, b| a.2.total_cmp(&b.2)).unwrap()
    }

    #[test]
    fn centred_rider_at_speed() {
        let mut pose = Pose::default();
        let (rider, bike) = pose.update(&riding(50.0), 0.02);
        let m = main(&rider);
        assert_eq!((m.0, m.1), ("Turn2D", 0.5));
        assert!(m.2 > 0.99);
        assert_eq!(main(&bike).0, "BTurn2D");
    }

    #[test]
    fn standstill_rides_the_slow_motions() {
        let mut pose = Pose::default();
        let (rider, bike) = pose.update(&riding(0.0), 0.02);
        assert_eq!(main(&rider).0, "LeanR02");
        assert_eq!(main(&bike).0, "BLeanR02");
        // Halfway to 14 ft/s, half each.
        let (rider, _) = pose.update(&riding(7.0), 0.02);
        let lean: f32 = rider.iter().filter(|m| m.0 == "LeanR02").map(|m| m.2).sum();
        assert!((lean - 0.5).abs() < 0.01, "{rider:?}");
    }

    #[test]
    fn weight_back_eases_in() {
        let mut pose = Pose::default();
        let mut i = riding(50.0);
        i.lean = -1.0;
        let (rider, _) = pose.update(&i, 0.02);
        assert_eq!(main(&rider).0, "Turn2D");
        for _ in 0..20 {
            pose.update(&i, 0.02);
        }
        let (rider, _) = pose.update(&i, 0.02);
        assert_eq!(main(&rider).0, "Turn3D");
    }

    #[test]
    fn full_turn_returns_through_the_far_quarter() {
        let mut pose = Pose::default();
        let mut i = riding(50.0);
        // Full left: the lean-in quarter to 0.75.
        i.steer = 1.0;
        let (rider, _) = pose.update(&i, 0.02);
        assert_eq!(rider[0].1, 0.75);
        // Letting go plays the return quarter, 0.75 to 1.
        i.steer = 0.5;
        let (rider, _) = pose.update(&i, 0.02);
        assert!((rider[0].1 - 0.875).abs() < 1e-6);
        // A small turn stays on the lean-in quarter.
        let mut pose = Pose::default();
        i.steer = 0.5;
        pose.update(&i, 0.02);
        i.steer = 0.25;
        let (rider, _) = pose.update(&i, 0.02);
        assert!((rider[0].1 - 0.5625).abs() < 1e-6);
    }

    #[test]
    fn air_pose_plays_the_cross_ups() {
        let mut pose = Pose::default();
        let mut i = riding(50.0);
        i.bike.airborne = true;
        i.bike.depth = [-3.0, -3.0];
        i.bike.air_pose = Some(0.25);
        let (rider, bike) = pose.update(&i, 0.02);
        assert_eq!((main(&rider).0, main(&rider).1), ("CrosOv2", 0.25));
        assert_eq!(main(&bike).0, "CrosBik2");
        assert!(pose.crossed());
    }

    #[test]
    fn backing_up_paddles() {
        let mut pose = Pose::default();
        let mut i = riding(-2.0);
        i.bike.paddle = Some(0.3);
        let (rider, _) = pose.update(&i, 0.02);
        assert_eq!(rider[0].0, "BackUpTop");
        assert_eq!((rider[1].0, rider[1].1, rider[1].3), ("BackUpBottom", 0.3, 1));
    }
    #[test]
    fn taunt_turns_holds_and_comes_back() {
        assert!(Taunt::start(0, 0.5).is_none());
        let mut t = Taunt::start(0, 1.5).unwrap();
        let mut last = 0.5;
        let mut phases = Vec::new();
        while let Some(p) = t.update(0.02, 1.5) {
            phases.push(p);
            last = p;
            assert!(phases.len() < 500);
        }
        let top = phases.iter().cloned().fold(0.0, f32::max);
        // 1.5 rad round: 0.5 + 1.5 × 0.2587 × 0.71.
        assert!((top - (0.5 + 1.5 * HEAD * HEAD_PHASE)).abs() < 0.02, "{top}");
        assert!((last - 0.5).abs() < 0.02, "{last}");
        // Turning, holding 0.24 s and back: about 0.39 + 0.24 + 0.39 s.
        assert!((45..=60).contains(&phases.len()), "{}", phases.len());
    }

    #[test]
    fn taunt_looks_the_other_way_too() {
        let mut t = Taunt::start(0, -2.0).unwrap();
        let low = (0..30).filter_map(|_| t.update(0.02, -2.0)).fold(1.0, f32::min);
        assert!(low < 0.5 - 0.3, "{low}");
    }

    #[test]
    fn eased_bars_swing_back_smoothly_at_any_frame_rate() {
        // A keyboard's let-go: full lock, then the centre at once.
        let run = |dt: f32| {
            let mut e = Ease::default();
            e.follow(1.0, dt, STEER_EASE, STEER_SWING);
            let mut at = Vec::new();
            let mut t = 0.0;
            let mut last = 1.0f32;
            while t < 0.6 - 1e-4 {
                let v = e.follow(0.0, dt, STEER_EASE, STEER_SWING);
                // Never past the centre, never back out, never faster than
                // the fastest swing.
                assert!(v >= 0.0 && v <= last + 1e-6, "{v} after {last}");
                assert!((last - v) / dt <= STEER_SWING + 1e-3, "{}", (last - v) / dt);
                last = v;
                t += dt;
                at.push((t, v));
            }
            let when = |time: f32| at.iter().find(|p| p.0 >= time - 1e-4).unwrap().1;
            (when(0.1), when(0.2), when(0.6))
        };
        let (a30, b30, c30) = run(1.0 / 30.0);
        let (a240, b240, c240) = run(1.0 / 240.0);
        assert!(a240 > 0.4 && b240 > 0.05 && c240 < 0.01, "{a240} {b240} {c240}");
        assert!((a30 - a240).abs() < 0.12 && (b30 - b240).abs() < 0.08 && c30 < 0.01, "{a30} {b30} {c30}");
    }

    #[test]
    fn eased_pose_follows_the_game_pose() {
        let mut game = Pose::default();
        let mut drawn = Eased::default();
        let mut i = riding(50.0);
        // Held steady, the drawn pose comes to the game's.
        i.steer = 0.6;
        let mut shown = (vec![], vec![]);
        let mut real = (vec![], vec![]);
        for _ in 0..100 {
            real = game.update(&i, 0.01);
            shown = drawn.update(&i, 0.01);
        }
        assert!((main(&real.0).1 - main(&shown.0).1).abs() < 1e-3);
        // Let go: the game's snaps to the centre, the drawn swings back.
        i.steer = 0.0;
        let real = game.update(&i, 0.01);
        let shown = drawn.update(&i, 0.01);
        assert!((main(&real.0).1 - 0.5).abs() < 1e-6);
        assert!(main(&shown.0).1 > 0.6, "{}", main(&shown.0).1);
    }

    #[test]
    fn landing_squats_by_how_hard_and_springs_back() {
        let land = |fall: f32, dt: f32| {
            let mut e = Eased::default();
            let mut i = riding(40.0);
            i.bike.airborne = true;
            i.fall = fall;
            e.update(&i, dt);
            i.bike.airborne = false;
            let (mut deepest, mut t, mut at) = (0.0f32, 0.0, 0.0);
            while t < 1.5 {
                e.update(&i, dt);
                t += dt;
                if e.squat() > deepest {
                    (deepest, at) = (e.squat(), t);
                }
            }
            (deepest, at, e.squat())
        };
        assert_eq!(land(4.0, 1.0 / 60.0).0, 0.0);
        let (soft, _, _) = land(15.0, 1.0 / 60.0);
        let (hard, when, after) = land(40.0, 1.0 / 60.0);
        assert!(soft > 0.2 && soft < 0.5, "{soft}");
        assert!(hard > 0.85 && hard <= 1.0, "{hard}");
        assert!(when > 0.08 && when < 0.2, "{when}");
        assert!(after.abs() < 0.02, "{after}");
        let (hard30, when30, _) = land(40.0, 1.0 / 30.0);
        assert!((hard30 - hard).abs() < 0.05 && (when30 - when).abs() < 0.04, "{hard30} {when30}");
    }

    #[test]
    fn angle_to_a_rider_behind_on_the_left() {
        let a = angle_to(glam::Vec3::ZERO, glam::Vec3::Z, glam::Vec3::new(1.0, 0.0, -1.0));
        assert!((a - 2.356).abs() < 1e-3);
    }
}
