//! The original's developer overlay, for the cut content extra. Retail
//! MM2 shows it only with the hidden registry `TestKey`: holding ` (grave)
//! and pressing D steps through its pages and then turns it off. Rows are
//! 8 pixel Courier from (3, 3), white at 0xa0 alpha, titles red at 0xc0
//! (DebugOverlay 0x447de0). The port has two of its pages: Profile (the
//! frame's times, in the port's own stages) and KrustyBike (the player's
//! place, heading and time to 60 mph).

/// 60 mph in feet a second, as KrustyBike times it.
const SIXTY: f32 = 87.9996;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Page {
    Profile,
    KrustyBike,
}

/// Milliseconds and the most in the last second, as the original's
/// peak keepers.
#[derive(Default)]
struct Peak {
    now: u32,
    most: u32,
    this: u32,
}

impl Peak {
    fn record(&mut self, ms: u32, new_second: bool) {
        self.now = ms;
        self.this = self.this.max(ms);
        if new_second {
            self.most = self.this;
            self.this = 0;
        }
    }

    fn row(&self, name: &str) -> String {
        format!("{name}{:3} ({})", self.now, self.most)
    }
}

#[derive(Default)]
pub struct Overlay {
    page: Option<usize>,
    elapsed: Peak,
    prep: Peak,
    draw: Peak,
    second: f32,
    to60: f32,
    armed: bool,
    last60: f32,
}

const PAGES: [Page; 2] = [Page::Profile, Page::KrustyBike];

impl Overlay {
    /// ` + D: the next page, off after the last (Enable, ShowNextPage,
    /// Disable).
    pub fn step(&mut self) {
        self.page = match self.page {
            None => Some(0),
            Some(p) if p + 1 < PAGES.len() => Some(p + 1),
            Some(_) => None,
        };
    }

    pub fn off(&mut self) {
        self.page = None;
    }

    pub fn page(&self) -> Option<Page> {
        self.page.map(|p| PAGES[p])
    }

    /// A frame's times: all of it, the update and the drawing, seconds.
    pub fn times(&mut self, elapsed: f32, prep: f32, draw: f32) {
        self.second += elapsed;
        let new = self.second >= 1.0;
        if new {
            self.second = 0.0;
        }
        let ms = |s: f32| (s * 1000.0).round() as u32;
        self.elapsed.record(ms(elapsed), new);
        self.prep.record(ms(prep), new);
        self.draw.record(ms(draw), new);
    }

    /// KrustyBike's timer, each tick of the race: armed below 0.2 ft/s,
    /// running from there until 60 mph.
    pub fn ride(&mut self, speed: f32, dt: f32) {
        if self.armed && speed > 0.2 {
            self.to60 += dt;
            if speed >= SIXTY {
                self.last60 = self.to60;
                self.armed = false;
            }
        }
        if speed < 0.2 {
            self.to60 = 0.0;
            self.armed = true;
        }
    }

    /// The shown page's rows, each with whether it is a title.
    pub fn rows(&self, screen: (u32, u32, u32), gpu: &str, place: glam::Vec3, heading: f32) -> Vec<(String, bool)> {
        match self.page() {
            None => Vec::new(),
            Some(Page::Profile) => vec![
                (format!("R {} x {} 32 bit(x{})", screen.0, screen.1, screen.2), true),
                (gpu.to_string(), false),
                (self.elapsed.row("ElapsedTime:   "), false),
                (self.prep.row("PrepFrameTime: "), false),
                (self.draw.row("UpdateScrnTime:"), false),
            ],
            Some(Page::KrustyBike) => vec![
                ("KrustyBike".into(), true),
                ("Position/Heading=".into(), false),
                (format!("{:.2}, {:.2}, {:.2} / ({:.0})", place.x, place.y, place.z, heading), false),
                (format!("Last TimeTo60 = {:.2}  seconds", self.last60), false),
                (format!("TimeTo60 = {:.2}  seconds", self.to60), false),
            ],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_cycle_then_off() {
        let mut o = Overlay::default();
        o.step();
        assert_eq!(o.page(), Some(Page::Profile));
        o.step();
        assert_eq!(o.page(), Some(Page::KrustyBike));
        o.step();
        assert_eq!(o.page(), None);
    }

    #[test]
    fn times_to_sixty() {
        let mut o = Overlay::default();
        o.ride(0.0, 0.02);
        let mut v = 0.0;
        for _ in 0..250 {
            v += 0.5;
            o.ride(v, 0.02);
        }
        // 88 ft/s at 0.5 a tick is tick 176: 3.52 s.
        assert!((o.last60 - 3.52).abs() < 0.03, "{}", o.last60);
    }
}
