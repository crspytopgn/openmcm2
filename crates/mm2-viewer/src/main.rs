//! `mm2-viewer`: the program. Everything is in the library (lib.rs), so
//! another front end (a console's, say) can drive the same game.

// No console window on Windows (it showed behind the game); the launcher
// keeps stderr in last-run.log.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() -> Result<(), mm2_viewer::BoxError> {
    mm2_viewer::main()
}
