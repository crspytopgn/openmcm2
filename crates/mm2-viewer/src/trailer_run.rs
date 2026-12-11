//! Trailer mode's part of the game window (see `crate::trailer`): loading
//! each shot's track, running its race ahead unseen to find where the
//! shot starts, and then racing it in front of the film camera.

use super::*;
use crate::trailer::{self, Phase, Sample, Shot, Trailer};

/// Laps for a trailer race: more than any shot reaches, so none ends.
const LAPS: u32 = 30;
/// The longest a jump or crash is looked for, seconds after the gate.
const LOOK_AHEAD: f32 = 600.0;
/// The single race (the event page's first mode after Practice).
const SINGLE_RACE: u32 = 1;

impl App {
    /// Reads the shot list and starts on its first shot.
    pub(crate) fn start_trailer(&mut self, list: &Path) -> Result<(), BoxError> {
        let (settings, shots) = trailer::read_list(list)?;
        eprintln!("trailer: {} shots from {}", shots.len(), list.display());
        self.trailer = Some(Trailer::new(settings, shots));
        self.trailer_load();
        Ok(())
    }

    /// The race for `shot` on the track loaded: the computer rides every
    /// bike, with nothing over the picture.
    fn trailer_race(track: &Track, shot: &Shot) -> Option<Race> {
        let mut r = make_race_as(track, LAPS, PLAYER)?;
        r.autopilot = true;
        r.level = shot.level;
        r.player_indicator = false;
        r.visual_cues = false;
        let stunt = shot.event == frontend::EventKind::Stunt;
        r.stunt_event = stunt;
        r.minutes = stunt.then_some(99.0);
        r.purse = (!stunt).then(|| mm2_physics::career::Tables::shipped().stunt_purse(shot.event as usize));
        // `cam=race view=N`: the game's own camera, N presses on.
        if shot.cam == trailer::Cam::Race {
            for _ in 0..shot.view {
                r.next_view();
            }
        }
        Some(r)
    }

    /// What the menus would start for `shot`, from the game's own tracks,
    /// and the event the track was found under.
    fn trailer_setup(&self, shot: &Shot) -> Option<(frontend::Setup, frontend::EventKind)> {
        let game = self.front.as_ref().and_then(|f| f.game())?.to_path_buf();
        let (event, entry) = find_track(&game, shot)?;
        // The first game's bikes and riders for everyone, when asked
        // (its riders are on the first game's tracks anyway).
        let rides: Vec<Option<roster::Ride>> = match shot.mm1_bikes {
            true => (0..shot.riders).map(|i| roster::Roster::mm1_ride(i, plate_number(i))).collect(),
            false => Vec::new(),
        };
        Some((
            frontend::Setup {
                event,
                track: entry.path,
                course: entry.course,
                laps: LAPS,
                opponents: shot.riders.saturating_sub(1) as u32,
                mode: SINGLE_RACE,
                name: entry.name,
                ride: rides.first().cloned().flatten(),
                level: shot.level,
                names: Vec::new(),
                rides,
                ghost: None,
                net: None,
                random_gates: None,
                mascot: false,
            },
            event,
        ))
    }

    /// Loads the current shot's track.
    fn trailer_load(&mut self) {
        let Some(t) = &mut self.trailer else { return };
        let shot = t.shot().clone();
        eprintln!("trailer: shot {} of {}: {} (line {})", t.index + 1, t.shots.len(), shot.name, shot.line);
        t.phase = Phase::Loading;
        t.director = None;
        // Each shot loads its track afresh, so no ruts or traffic are left
        // over from the shot before.
        self.trailer_unload();
        // The sky is set as a race loads; the look shows at once.
        match (shot.weather, shot.hour) {
            (None, None) => graphics::clear_sky(),
            (w, h) => graphics::set_sky(h, w.unwrap_or(graphics::Weather::Clear)),
        }
        graphics::set_showing(shot.look.unwrap_or(true));
        match self.trailer_setup(&shot) {
            Some((setup, event)) => {
                if let Some(t) = &mut self.trailer {
                    let i = t.index;
                    t.shots[i].event = event;
                }
                self.load(setup)
            }
            None => {
                eprintln!("trailer: line {}: no track {} ({:?}) in the game's files; skipped", shot.line, shot.track, shot.event);
                self.trailer_next();
            }
        }
    }

    /// Puts the track away.
    fn trailer_unload(&mut self) {
        self.race = None;
        self.track = None;
        if let Some(s) = &mut self.sounds {
            s.stop(&self.audio);
        }
        self.sounds = None;
        self.hud = None;
        self.audio.stop_all();
        if let Some(state) = &mut self.state {
            state.renderer = None;
        }
    }

    /// On to the next shot, round to the first again or out of the game
    /// at the end.
    fn trailer_next(&mut self) {
        let Some(t) = &mut self.trailer else { return };
        t.index += 1;
        if t.index >= t.shots.len() {
            if !t.settings.repeat {
                eprintln!("trailer: all shots played");
                self.quit = true;
                return;
            }
            t.index = 0;
        }
        self.trailer_load();
    }

    /// The track is in: runs the race ahead unseen to find where the shot
    /// starts, then races again up to a little before it.
    fn trailer_begin(&mut self) {
        let (Some(t), Some(track)) = (&mut self.trailer, &self.track) else { return };
        let shot = t.shot().clone();
        let kept = shot.stand.as_ref().and_then(|k| t.stands.get(k).copied());
        let renderer = self.state.as_mut().and_then(|s| s.renderer.as_mut());
        let Some((r, director, start)) = plan(track, &shot, t.settings.preroll, kept, renderer) else {
            t.phase = Phase::Gap { left: 0.0 };
            return;
        };
        if let (Some(k), Some(p)) = (&shot.keep, director.stand()) {
            t.stands.insert(k.clone(), p);
        }
        t.director = Some(director);
        t.start = start;
        t.phase = Phase::Preroll { left: (start - r.time).max(0.0) };
        self.race = Some(r);
        self.recording = None;
        self.lap_board = None;
        self.lap_tapes = None;
        self.records = None;
        self.ghost = None;
        self.replay = None;
        self.follow = true;
        if let Some(state) = &self.state {
            state.window.set_cursor_visible(false);
        }
    }

    /// Each frame in trailer mode, `dt` seconds after the last.
    pub(crate) fn trailer_update(&mut self, dt: f32) {
        // A track still loading.
        if self.loading.is_some() {
            self.finish_loading();
            if self.loading.is_none() && self.track.is_some() {
                self.trailer_begin();
            } else if self.loading.is_none() {
                // It failed: back_to_menu left the menus up.
                self.trailer_next();
            }
            return;
        }
        if self.state.is_none() {
            return;
        }
        let Some(t) = &mut self.trailer else { return };
        let steps = t.steps(dt);
        // Only the shot itself is heard.
        self.audio.set_muted(!matches!(t.phase, Phase::Showing { .. }));
        for _ in 0..steps {
            let Some(t) = &mut self.trailer else { return };
            let tick = 1.0 / trailer::STEP_RATE;
            match t.phase {
                Phase::Loading => return,
                Phase::Gap { left } => {
                    if left > tick * 0.5 {
                        t.phase = Phase::Gap { left: left - tick };
                    } else {
                        self.trailer_next();
                        return;
                    }
                }
                Phase::Preroll { left } => {
                    let dt = left.min(tick);
                    self.trailer_step(dt, 0.0);
                    let Some(t) = &mut self.trailer else { return };
                    if left - dt <= 1e-4 {
                        t.phase = Phase::Showing { t: 0.0 };
                    } else {
                        t.phase = Phase::Preroll { left: left - dt };
                    }
                }
                Phase::Showing { t: into } => {
                    let shot = t.shot();
                    if into >= shot.length {
                        t.phase = Phase::Gap { left: t.settings.gap };
                        continue;
                    }
                    let dt = tick * shot.speed(into);
                    self.trailer_step(dt, into);
                    if let Some(t) = &mut self.trailer {
                        t.phase = Phase::Showing { t: into + tick };
                    }
                }
            }
        }
    }

    /// The race on by `dt` seconds, `into` seconds into the shot, with the
    /// film camera.
    fn trailer_step(&mut self, dt: f32, into: f32) {
        let (Some(t), Some(track), Some(r), Some(state)) = (&mut self.trailer, &mut self.track, &mut self.race, &mut self.state) else {
            return;
        };
        let Some(director) = &mut t.director else { return };
        let (eye, target, fov) = step(track, r, director, state.renderer.as_mut(), self.sounds.as_mut().map(|s| (s, &self.audio)), dt, into);
        state.camera = Camera::looking_at(renderer::from_game(eye), renderer::from_game(target));
        state.camera.fov = fov;
    }
}

/// Works a shot out on `track`: runs its race ahead unseen to find where
/// it starts, then races again from the gate up to `preroll` seconds
/// before. The race there, the shot's camera and its starting race time.
fn plan(track: &Track, shot: &Shot, preroll: f32, kept: Option<(Vec3, Option<Vec3>)>, mut renderer: Option<&mut TerrainRenderer>) -> Option<(Race, trailer::Director, f32)> {
    let Some(mut r) = App::trailer_race(track, shot) else {
        eprintln!("trailer: {}: this track has no bike to ride; skipped", shot.name);
        return None;
    };
    let ground = track.ground();
    let step = 1.0 / trailer::STEP_RATE;
    let began = web_time::Instant::now();
    // Ahead, unseen: the watched rider each step until the shot's start
    // is known and its length has run.
    let rider = shot.rider.min(r.racers.len() - 1);
    let mut path: Vec<Sample> = Vec::new();
    let mut start = None;
    let limit = r.lead + LOOK_AHEAD;
    while r.time < limit {
        r.update(&ground, Controls::default(), step);
        let b = &r.racers[rider].bike;
        path.push(Sample { time: r.time, at: b.position(), velocity: b.velocity(), airborne: b.airborne(), crashed: b.crashed() });
        if start.is_none() {
            start = trailer::start_time(shot.at, &path, r.lead, kept.map(|k| k.1.unwrap_or(k.0)));
        }
        if start.is_some_and(|s| r.time > s + shot.race_seconds() + 1.0) {
            break;
        }
    }
    let Some(start) = start else {
        eprintln!("trailer: {}: the rider never got to {:?} in {LOOK_AHEAD:.0} s; skipped (try another rider or at=)", shot.name, shot.at);
        return None;
    };
    // Again from the gate, the same way, to a little before.
    let mut r = App::trailer_race(track, shot)?;
    let from = (start - preroll).max(0.0);
    while r.time + step * 0.5 < from {
        r.update(&ground, Controls::default(), step);
        // The tyres wear their ruts in as they would have been seen.
        if let Some(renderer) = renderer.as_deref_mut() {
            renderer.tyres(&tyre_places(&r, &ground), step);
        }
    }
    eprintln!(
        "trailer: {}: starts {:.1} s after the gate ({:.1} s to work out)",
        shot.name,
        start - r.lead,
        began.elapsed().as_secs_f32()
    );
    let (height, solid) = looks(track);
    let director = trailer::Director::new(shot.clone(), &path, start, &trailer::Scene { height: &height, solid: &solid }, kept);
    Some((r, director, start))
}

/// One step of a shot's race: on by `dt` seconds, `into` seconds into
/// the shot, the dust, sounds and models with it. The film camera's eye,
/// target (game coordinates) and field of view.
fn step(
    track: &mut Track,
    r: &mut Race,
    director: &mut trailer::Director,
    renderer: Option<&mut TerrainRenderer>,
    sounds: Option<(&mut sound::RaceSounds, &audio::Audio)>,
    dt: f32,
    into: f32,
) -> (Vec3, Vec3, f32) {
    track.run_traffic(dt);
    let track = &*track;
    let ground = track.ground();
    let game = r.update(&ground, Controls::default(), dt);
    let rider = director.shot.rider.min(r.racers.len() - 1);
    if director.shot.cam == trailer::Cam::Race {
        r.watched = Some(rider);
    }
    // Where the bikes are drawn, between the computer riders' frames (36
    // a second) and the bike's steps (50 a second), not where their last
    // one left them: a camera on the last frame's place jumped with each,
    // a stutter every few pictures in slow motion.
    let drawn = |b: &crate::race::Bike| b.place().w_axis.truncate();
    let riders: Vec<Vec3> = r.racers.iter().enumerate().filter(|&(i, _)| i != rider && !r.away(i)).map(|(_, x)| drawn(&x.bike)).collect();
    let b = &r.racers[rider].bike;
    let view = trailer::View { at: drawn(b), velocity: b.velocity(), forward: b.forward(), riders: &riders };
    let (height, solid) = looks(track);
    let (eye, target, fov) = director.camera(&view, game, r.fov(), into, dt, &trailer::Scene { height: &height, solid: &solid });
    let mut splashes = Vec::new();
    let mut renderer = renderer;
    if let Some(renderer) = renderer.as_deref_mut() {
        throw_dirt(r, &ground, track.sun, &mut renderer.particles, dt);
        splashes = splash_water(r, &track.water, &mut renderer.particles, dt);
        renderer.tyres(&tyre_places(r, &ground), dt);
    }
    if let Some((sounds, audio)) = sounds {
        let l = listener(r, eye, target);
        sounds.update(audio, r, &l, dt);
        sounds.ambient(audio, &l, |site| track.site(site, r.time), dt);
        for (at, amount) in &splashes {
            sounds.splash(audio, &l, *at, *amount, dt);
        }
    }
    if let Some(renderer) = renderer {
        // The watched rider has the close shadow the player has.
        let me = std::mem::replace(&mut r.player, rider);
        show(r, track, renderer, eye, None);
        r.player = me;
        feel_wrecks(r, renderer);
        feel_riders(r, renderer);
    }
    (eye, target, fov)
}

/// Trailer mode with no window (`--trailer-stills DIR [--trailer FILE]
/// [--size WxH]`): each shot worked out and a few pictures of it saved
/// (DIR/NN-name-K.png), to check the shots without watching them.
pub(crate) fn stills(game: &Path, list: &Path, dir: &Path, size: (u32, u32), per_shot: usize) -> Result<(), BoxError> {
    let (settings, shots) = trailer::read_list(list)?;
    crate::fs::create_dir_all(dir)?;
    let (_, device, queue) = pollster::block_on(gpu(None))?;
    let format = wgpu::TextureFormat::Rgba8UnormSrgb;
    let mut stands = std::collections::HashMap::new();
    for (n, shot) in shots.iter().enumerate() {
        let Some((event, entry)) = find_track(game, shot) else {
            eprintln!("trailer: line {}: no track {}", shot.line, shot.track);
            continue;
        };
        let shot = &Shot { event, ..shot.clone() };
        match (shot.weather, shot.hour) {
            (None, None) => graphics::clear_sky(),
            (w, h) => graphics::set_sky(h, w.unwrap_or(graphics::Weather::Clear)),
        }
        graphics::set_showing(shot.look.unwrap_or(true));
        let mut rides: Vec<Option<roster::Ride>> = Vec::new();
        if shot.mm1_bikes {
            rides = (0..shot.riders).map(|i| roster::Roster::mm1_ride(i, plate_number(i))).collect();
        }
        let mut track = load_track(&entry.path, entry.course, shot.riders, rides, PLAYER, None, None)?;
        let mut renderer = track_renderer(&track, &device, &queue, format);
        let (track, renderer) = (&mut track, &mut renderer);
        let kept = shot.stand.as_ref().and_then(|k| stands.get(k).copied());
        let Some((mut r, mut director, start)) = plan(track, shot, settings.preroll, kept, Some(renderer)) else { continue };
        if let (Some(k), Some(p)) = (&shot.keep, director.stand()) {
            stands.insert(k.clone(), p);
        }
        let tick = 1.0 / trailer::STEP_RATE;
        while r.time + 1e-4 < start {
            let dt = (start - r.time).min(tick);
            step(track, &mut r, &mut director, Some(renderer), None, dt, 0.0);
        }
        let frames = (shot.length * trailer::STEP_RATE).round() as usize;
        let mut wanted: Vec<usize> = (0..per_shot).map(|k| (frames - 1) * k / per_shot.saturating_sub(1).max(1)).collect();
        // MM2_TRAILER_EVERY=n: every n-th step saved instead (n=2 gives
        // 30 pictures a second), to cut a film from the pictures.
        if let Some(n) = std::env::var("MM2_TRAILER_EVERY").ok().and_then(|n| n.parse::<usize>().ok()).filter(|&n| n > 0) {
            wanted = (0..frames).step_by(n).collect();
        }
        wanted.dedup();
        let name: String = shot.name.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' }).collect();
        for f in 0..frames {
            let into = f as f32 * tick;
            let (eye, target, fov) = step(track, &mut r, &mut director, Some(renderer), None, tick * shot.speed(into), into);
            if let Some(k) = wanted.iter().position(|&w| w == f) {
                let target_tex = offscreen(&device, format, size.0, size.1);
                let view = target_tex.create_view(&Default::default());
                let mut camera = Camera::looking_at(renderer::from_game(eye), renderer::from_game(target));
                camera.fov = fov;
                let draw = renderer.render(&device, &queue, &view, size, &camera, r.time);
                let encoder = device.create_command_encoder(&Default::default());
                queue.submit([draw]);
                let out = dir.join(format!("{:02}-{name}-{k}.png", n + 1));
                save_png(&device, &queue, encoder.finish(), &target_tex, &out)?;
            }
        }
        eprintln!("trailer: {} done", shot.name);
    }
    Ok(())
}

/// The ground's height and whether a track object is in the way, for the
/// film cameras.
pub(crate) fn looks(track: &Track) -> (impl Fn(f32, f32) -> f32 + '_, impl Fn(Vec3, Vec3) -> bool + '_) {
    let terrain = &track.terrain;
    let world = &track.world;
    (move |x, z| ride::ground(terrain, x, z), move |a, b| world.crossing_among(a, b, |_| true, false).is_some())
}

/// The track a shot names, and the event it was found under: a track of
/// the game's (or the first game's, `MM1_...`, or the Course Builder's,
/// baked into the game's folders) by its file's name, looked for under
/// the shot's event first; a `.ENV` file's path; or `last-built`, the
/// Course Builder's last track.
fn find_track(game: &Path, shot: &Shot) -> Option<(frontend::EventKind, frontend::TrackEntry)> {
    use frontend::EventKind as E;
    let mut stem = shot.track.clone();
    if stem.eq_ignore_ascii_case("last-built") {
        let last = crate::fs::read_to_string(crate::profile::user_dir().join("Courses").join("last.txt")).ok()?;
        stem = Path::new(last.trim()).file_stem()?.to_string_lossy().into_owned();
    }
    // A file of its own.
    let file = PathBuf::from(&shot.track);
    if file.extension().is_some_and(|e| e.eq_ignore_ascii_case("env")) && crate::fs::is_file(&file) {
        let name = file.file_stem()?.to_string_lossy().into_owned();
        return Some((shot.event, frontend::TrackEntry { path: file, course: shot.course, name, preview: String::new() }));
    }
    let builder = crate::profile::user_dir().join("Courses").join("TERAFORM");
    let events = std::iter::once(shot.event).chain([E::Nationals, E::Supercross, E::Baja, E::Enduro, E::Stunt]);
    for event in events {
        for teraform in [game.join("TERAFORM"), builder.clone()] {
            let folder = teraform.join(event.folder().trim_start_matches("TERAFORM/"));
            let found = frontend::list_tracks(&folder, event)
                .into_iter()
                .filter(|e| e.path.file_stem().and_then(|s| s.to_str()).is_some_and(|s| s.eq_ignore_ascii_case(&stem)))
                .find(|e| e.course == shot.course || !event.courses());
            if let Some(entry) = found {
                return Some((event, entry));
            }
        }
    }
    None
}
