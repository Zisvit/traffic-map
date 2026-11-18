//! Key and mouse handling (Python `ui_input`).

use crossterm::event::KeyEvent;

use crate::{MapView, State};

/// Handle one key. Returns `true` when the program must quit.
pub fn handle_key(key: KeyEvent, state: &mut State, map: &mut MapView) -> bool {
    todo!()
}
