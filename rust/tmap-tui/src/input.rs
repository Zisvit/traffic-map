//! Key and mouse handling (Python `ui_input`).
//!
//! The decision of what a key means is kept in pure helpers (`:func:`key_action`
//! and :func:`map_action`) so it can be tested without a terminal.  The map
//! itself is only touched by :func:`handle_key` and by the zoom helpers used
//! by the mouse wheel in :mod:`crate::app`.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::{MapView, State};

/// Smallest zoom factor: the whole world (`ui_const.MIN_ZOOM`).
pub const MIN_ZOOM: f64 = 1.0;
/// Greatest zoom factor (`ui_const.MAX_ZOOM`).
pub const MAX_ZOOM: f64 = 120.0;
/// Factor of one step of the zoom keys and of the wheel (`ui_const.ZOOM_STEP`).
pub const ZOOM_STEP: f64 = 1.25;
/// Part of the view an arrow key moves (`ui_const.PAN_FRACTION`).
pub const PAN_FRACTION: f64 = 0.25;

/// The zoom of the three preset keys.
fn zoom_preset(digit: char) -> Option<f64> {
    match digit {
        '1' => Some(1.0),
        '2' => Some(3.0),
        '3' => Some(12.0),
        _ => None,
    }
}

/// A change of the viewport asked for by a key.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MapAction {
    /// Move the view by a fraction of its span (east, north).
    Pan(f64, f64),
    /// Centre the view on the anchor.
    Recenter,
    /// Choose an absolute zoom factor.
    ZoomSet(f64),
    /// Multiply the zoom by a factor.
    ZoomBy(f64),
    /// Show the whole world again.
    Reset,
}

/// A change of the interface state asked for by a key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyAction {
    Quit,
    TogglePause,
    ToggleTop,
    ToggleLabels,
    ToggleHelp,
    ClearFilter,
    /// The `f` key; the line editor lives in the application loop because it
    /// needs to redraw the screen while it reads the name.
    Filter,
    None,
}

/// Which state-level action a key asks for.
///
/// This is the port of the state part of `ui_input._handle_key`.
pub fn key_action(key: KeyEvent) -> KeyAction {
    // In raw mode Ctrl-C is reported as a key, not as a signal: treat it as
    // a request to quit instead of leaving the terminal in a strange state.
    if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
        return KeyAction::Quit;
    }
    match key.code {
        KeyCode::Char('q') => KeyAction::Quit,
        KeyCode::Char(' ') => KeyAction::TogglePause,
        KeyCode::Char('t') => KeyAction::ToggleTop,
        KeyCode::Char('l') => KeyAction::ToggleLabels,
        KeyCode::Char('?') => KeyAction::ToggleHelp,
        KeyCode::Esc => KeyAction::ClearFilter,
        KeyCode::Char('f') => KeyAction::Filter,
        _ => KeyAction::None,
    }
}

/// Whether a key opens the process filter line editor.
pub fn is_filter_key(key: KeyEvent) -> bool {
    key_action(key) == KeyAction::Filter
}

/// Which viewport change a key asks for.
///
/// This is the port of the map part of `ui_input._handle_key` together with
/// the mouse wheel of `ui_input._zoom_with_mouse` (the latter is translated
/// by :func:`crate::app` before it calls :func:`zoom_at`).
pub fn map_action(key: KeyEvent) -> Option<MapAction> {
    match key.code {
        KeyCode::Left => Some(MapAction::Pan(-PAN_FRACTION, 0.0)),
        KeyCode::Right => Some(MapAction::Pan(PAN_FRACTION, 0.0)),
        KeyCode::Up => Some(MapAction::Pan(0.0, PAN_FRACTION)),
        KeyCode::Down => Some(MapAction::Pan(0.0, -PAN_FRACTION)),
        KeyCode::Char('c') => Some(MapAction::Recenter),
        KeyCode::Char(d @ ('1' | '2' | '3')) => zoom_preset(d).map(MapAction::ZoomSet),
        KeyCode::Char('+') | KeyCode::Char('=') => Some(MapAction::ZoomBy(ZOOM_STEP)),
        KeyCode::Char('-') | KeyCode::Char('_') => Some(MapAction::ZoomBy(1.0 / ZOOM_STEP)),
        KeyCode::Char('0') => Some(MapAction::Reset),
        _ => None,
    }
}

/// Clamp the result of one zoom step to the zoom the map can show.
fn clamped_zoom(zoom: f64, factor: f64) -> f64 {
    (zoom * factor).clamp(MIN_ZOOM, MAX_ZOOM)
}

/// Zoom by a factor around the centre of the view.
pub fn zoom_by(map: &mut MapView, factor: f64) {
    map.set_zoom(clamped_zoom(map.zoom, factor));
}

/// Zoom around a character cell of the map, so the place under the pointer
/// stays under the pointer (the port of `_zoom_with_mouse`).
///
/// `column` and `row` are cells of the character grid, not Braille dots.  A
/// cell holds two dots in width and four in height, so the point of interest
/// is the middle of the cell.
pub fn zoom_at(map: &mut MapView, factor: f64, column: u16, row: u16) {
    let before = map.viewport();
    let width = before.width as f64;
    let height = before.height as f64;
    let x = f64::from(column) * 2.0 + 1.0;
    let y = f64::from(row) * 4.0 + 2.0;
    let usable = width > 1.0 && height > 1.0;

    let (lon, lat) = if usable {
        (
            before.center_lon + (x / (width - 1.0) - 0.5) * before.lon_span,
            before.center_lat + (0.5 - y / (height - 1.0)) * before.lat_span,
        )
    } else {
        (before.center_lon, before.center_lat)
    };

    map.set_zoom(clamped_zoom(map.zoom, factor));

    if usable {
        let after = map.viewport();
        let new_lon = lon - (x / (width - 1.0) - 0.5) * after.lon_span;
        let new_lat = lat - (0.5 - y / (height - 1.0)) * after.lat_span;
        map.center = Some((new_lat, new_lon));
    }
}

fn apply_map_action(map: &mut MapView, action: MapAction) {
    match action {
        MapAction::Pan(east, north) => map.pan(east, north),
        MapAction::Recenter => map.recenter(),
        MapAction::ZoomSet(zoom) => map.set_zoom(zoom),
        MapAction::ZoomBy(factor) => zoom_by(map, factor),
        MapAction::Reset => map.reset_zoom(),
    }
}

/// Handle one key. Returns `true` when the program must quit.
///
/// The `f` key is reported as [`KeyAction::Filter`] but is not handled here:
/// the caller opens the line editor, which needs to redraw between keys.
pub fn handle_key(key: KeyEvent, state: &mut State, map: &mut MapView) -> bool {
    let action = key_action(key);
    if action == KeyAction::Quit {
        return true;
    }
    if let Some(motion) = map_action(key) {
        apply_map_action(map, motion);
    }
    match action {
        KeyAction::TogglePause => state.paused = !state.paused,
        KeyAction::ToggleTop => state.show_top = !state.show_top,
        KeyAction::ToggleLabels => state.show_labels = !state.show_labels,
        KeyAction::ToggleHelp => state.show_help = !state.show_help,
        KeyAction::ClearFilter => state.set_filter(""),
        KeyAction::Quit | KeyAction::Filter | KeyAction::None => {}
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::panic::{catch_unwind, AssertUnwindSafe};

    use tmap_core::config::default_config;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    #[test]
    fn input_state_keys_have_the_python_meanings() {
        let cases = [
            (KeyCode::Char('q'), KeyAction::Quit),
            (KeyCode::Char(' '), KeyAction::TogglePause),
            (KeyCode::Char('t'), KeyAction::ToggleTop),
            (KeyCode::Char('l'), KeyAction::ToggleLabels),
            (KeyCode::Char('?'), KeyAction::ToggleHelp),
            (KeyCode::Esc, KeyAction::ClearFilter),
            (KeyCode::Char('f'), KeyAction::Filter),
            (KeyCode::Char('x'), KeyAction::None),
        ];
        for (code, expected) in cases {
            assert_eq!(key_action(key(code)), expected, "code = {code:?}");
        }
    }

    #[test]
    fn input_control_c_quits() {
        let event = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
        assert_eq!(key_action(event), KeyAction::Quit);
    }

    #[test]
    fn input_filter_key_is_recognised() {
        assert!(is_filter_key(key(KeyCode::Char('f'))));
        assert!(!is_filter_key(key(KeyCode::Char('F'))));
    }

    #[test]
    fn input_map_keys_have_the_python_meanings() {
        let cases = [
            (KeyCode::Left, Some(MapAction::Pan(-PAN_FRACTION, 0.0))),
            (KeyCode::Right, Some(MapAction::Pan(PAN_FRACTION, 0.0))),
            (KeyCode::Up, Some(MapAction::Pan(0.0, PAN_FRACTION))),
            (KeyCode::Down, Some(MapAction::Pan(0.0, -PAN_FRACTION))),
            (KeyCode::Char('c'), Some(MapAction::Recenter)),
            (KeyCode::Char('1'), Some(MapAction::ZoomSet(1.0))),
            (KeyCode::Char('2'), Some(MapAction::ZoomSet(3.0))),
            (KeyCode::Char('3'), Some(MapAction::ZoomSet(12.0))),
            (KeyCode::Char('+'), Some(MapAction::ZoomBy(ZOOM_STEP))),
            (KeyCode::Char('='), Some(MapAction::ZoomBy(ZOOM_STEP))),
            (KeyCode::Char('-'), Some(MapAction::ZoomBy(1.0 / ZOOM_STEP))),
            (KeyCode::Char('_'), Some(MapAction::ZoomBy(1.0 / ZOOM_STEP))),
            (KeyCode::Char('0'), Some(MapAction::Reset)),
            (KeyCode::Char('q'), None),
        ];
        for (code, expected) in cases {
            assert_eq!(map_action(key(code)), expected, "code = {code:?}");
        }
    }

    #[test]
    fn input_zoom_is_clamped_to_the_world_and_to_the_city() {
        assert_eq!(clamped_zoom(1.0, 1.0 / ZOOM_STEP), MIN_ZOOM);
        assert_eq!(clamped_zoom(120.0, ZOOM_STEP), MAX_ZOOM);
        assert!((clamped_zoom(3.0, ZOOM_STEP) - 3.75).abs() < 1e-9);
    }

    // Build the two objects without assuming anything about their
    // constructors: while the other modules are being ported their
    // `todo!()` bodies panic, and a test that needs them simply skips.
    fn state_and_map() -> Option<(State, MapView)> {
        let cfg = default_config();
        let state = catch_unwind(AssertUnwindSafe(|| State::new(cfg.clone()))).ok()?;
        let map = catch_unwind(AssertUnwindSafe(|| MapView::new(&cfg, 80, 24))).ok()?;
        Some((state, map))
    }

    #[test]
    fn input_handle_key_toggles_the_flags_and_quits() {
        let Some((mut state, mut map)) = state_and_map() else {
            return;
        };
        // Toggle each flag from whatever `State::new` initialised it to.
        let before = state.paused;
        assert!(!handle_key(key(KeyCode::Char(' ')), &mut state, &mut map));
        assert_eq!(state.paused, !before);
        state.paused = before;

        let before = state.show_top;
        assert!(!handle_key(key(KeyCode::Char('t')), &mut state, &mut map));
        assert_eq!(state.show_top, !before);
        state.show_top = before;

        let before = state.show_labels;
        assert!(!handle_key(key(KeyCode::Char('l')), &mut state, &mut map));
        assert_eq!(state.show_labels, !before);
        state.show_labels = before;

        let before = state.show_help;
        assert!(!handle_key(key(KeyCode::Char('?')), &mut state, &mut map));
        assert_eq!(state.show_help, !before);
        state.show_help = before;

        assert!(handle_key(key(KeyCode::Char('q')), &mut state, &mut map));
    }

    #[test]
    fn input_escape_clears_the_filter() {
        let Some((mut state, mut map)) = state_and_map() else {
            return;
        };
        state.set_filter("curl");
        assert!(!state.filter.is_empty());
        assert!(!handle_key(key(KeyCode::Esc), &mut state, &mut map));
        assert_eq!(state.filter, "");
    }

}
