//! The game for a front end without winit (a games console): it makes
//! the GPU's surface and the sound output itself, and calls
//! [`Game::frame`] once a frame. The desktop and the browser run the same
//! game through winit (`main`).
//!
//! ```text
//! let mut game = Game::new(vec!["mm2-viewer".into(), game_folder])?;
//! let pull = game.pull_audio(48000.0);    // to the audio thread
//! game.set_pads(Box::new(my_pad));        // with the `pads` feature
//! game.start(Box::new(my_host), &instance, surface)?;  // or start_on(…, adapter)
//! while game.frame() {}
//! game.exit();
//! ```

use crate::{audio, graphics, host::Host, BoxError};

/// One game, run by a front end.
pub struct Game {
    app: crate::App,
}

impl Game {
    /// The game as `args` asks, the program's name first: the menus,
    /// given a game folder. The command line is the process's from now
    /// on. An error when it asks for nothing to run (a job with no
    /// window, which has then been done). Give at least the game folder
    /// (with none, `mm2-viewer` starts the launcher's way instead), and
    /// check it holds `UI/MAINMENU.DAT` first: without, the program ends
    /// with its usage.
    pub fn new(args: Vec<String>) -> Result<Game, BoxError> {
        crate::set_args(args);
        match crate::prepare()? {
            Some(app) => Ok(Game { app }),
            None => Err("the command line asks for no game to run".into()),
        }
    }

    /// The sound, for a front end that plays it itself: the mixer runs at
    /// `rate` (frames a second), and its audio thread takes the samples.
    pub fn pull_audio(&self, rate: f32) -> audio::Pull {
        self.app.audio.pull(rate)
    }

    /// The pad, from the front end's own reading of it (in place of
    /// gilrs's joysticks).
    #[cfg(feature = "pads")]
    pub fn set_pads(&mut self, source: Box<dyn crate::PadSource>) {
        self.app.pads = Some(crate::pad::Pads::from_source(source));
    }

    /// Starts drawing into `surface`, made by `instance` for the screen
    /// `host` stands for: picks the GPU as the desktop does.
    pub fn start(&mut self, host: Box<dyn Host>, instance: &wgpu::Instance, surface: wgpu::Surface<'static>) -> Result<(), BoxError> {
        graphics::set_screen(host.size());
        let gpu = pollster::block_on(crate::gpu_from(instance, Some(&surface)))?;
        self.state(host, surface, gpu)
    }

    /// Starts drawing into `surface` on a GPU the front end found itself
    /// (`adapter`); the game opens the device on it as it wants it.
    pub fn start_on(&mut self, host: Box<dyn Host>, surface: wgpu::Surface<'static>, adapter: wgpu::Adapter) -> Result<(), BoxError> {
        graphics::set_screen(host.size());
        let gpu = pollster::block_on(crate::gpu_on(adapter))?;
        self.state(host, surface, gpu)
    }

    fn state(
        &mut self,
        host: Box<dyn Host>,
        surface: wgpu::Surface<'static>,
        gpu: (wgpu::Adapter, wgpu::Device, wgpu::Queue),
    ) -> Result<(), BoxError> {
        let state = self.app.make_state(host, surface, gpu, false)?;
        self.app.state = Some(state);
        Ok(())
    }

    /// One frame: moves the game on and shows it (waiting for the screen
    /// as the surface's present mode does). False once the game has ended.
    pub fn frame(&mut self) -> bool {
        self.app.frame();
        !self.app.quit
    }

    /// The screen is now `width`×`height` pixels.
    pub fn resize(&mut self, width: u32, height: u32) {
        self.app.resize(width, height);
    }

    /// The game is in front (or not: the system's menu over it).
    pub fn focus(&mut self, on: bool) {
        self.app.focus(on);
    }

    /// The system's menu is over the game (`true`, a console's home
    /// button) or gone again: a race stands still and quiet meanwhile, as
    /// the original never did when its window went to the background.
    pub fn hold(&mut self, on: bool) {
        self.app.system_hold(on);
    }

    /// The player left: notes the time played, as closing the window
    /// does.
    pub fn exit(&mut self) {
        self.app.note_playtime();
    }
}
