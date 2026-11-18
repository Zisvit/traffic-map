"""Input handling of the curses interface.

The keys, the wheel of the mouse and the line editor of the process
filter live here: they only change the state of the interface and the
map, and ask for a redraw when the text of the filter changes.
"""

from __future__ import annotations

import curses
from typing import TYPE_CHECKING, Callable

from trafficmap.ui_const import (
    MAX_ZOOM,
    MIN_ZOOM,
    PAN_FRACTION,
    ZOOM_PRESETS,
    ZOOM_STEP,
)
from trafficmap.ui_style import _addstr

if TYPE_CHECKING:  # pragma: no cover - annotation only, keeps ui import acyclic
    from trafficmap.ui import _State
    from trafficmap.ui_map import _Map


def _handle_key(key: int, state: _State, map_: _Map) -> bool:
    """Take one key of the terminal into account.

    The escape key takes the filter of the process away: the flows of
    the other processes come back on the map at once.

    Args:
        key: The key.
        state: What the interface knows.
        map_: The map, whose zoom level the keys change.

    Returns:
        ``False`` when the program must stop.
    """
    if key == ord("q"):
        return False
    if key == ord(" "):
        state.paused = not state.paused
    elif key == ord("t"):
        state.show_top = not state.show_top
    elif key == ord("l"):
        state.show_labels = not state.show_labels
    elif key == ord("?"):
        state.show_help = not state.show_help
    elif key == curses.KEY_LEFT:
        map_.pan(-PAN_FRACTION, 0.0)
    elif key == curses.KEY_RIGHT:
        map_.pan(PAN_FRACTION, 0.0)
    elif key == curses.KEY_UP:
        map_.pan(0.0, PAN_FRACTION)
    elif key == curses.KEY_DOWN:
        map_.pan(0.0, -PAN_FRACTION)
    elif key == ord("c"):
        map_.recenter()
    elif key in (ord("1"), ord("2"), ord("3")):
        map_.set_zoom(ZOOM_PRESETS[key - ord("0")])
    elif key in (ord("+"), ord("=")):
        map_.zoom_by(ZOOM_STEP)
    elif key in (ord("-"), ord("_")):
        map_.zoom_by(1.0 / ZOOM_STEP)
    elif key == ord("0"):
        map_.reset_zoom()
    elif key == 27:
        # The escape key gives the filter up: every flow is on the map
        # again, and the status bar does not show a filter any more.
        state.set_filter("")
    return True


def _read_filter(
    stdscr: "curses.window",
    state: _State,
    redraw: Callable[[], None],
) -> None:
    """Ask for the name of a process.

    The name is read until the enter key, which takes it, or the escape
    key, which gives it up.  The screen is drawn again after every
    key, so that the name is seen while it is written.

    The filter is applied as soon as it is known: the peers of the
    flows that it leaves out are hidden at once, and they come back at
    once when it is removed.

    Args:
        stdscr: The screen of the terminal.
        state: What the interface knows.
        redraw: The function that draws the frame again.
    """
    stdscr.nodelay(False)
    stdscr.timeout(100)
    text = ""
    state.filter_input = text
    redraw()
    while True:
        key = stdscr.getch()
        if key == -1:
            continue
        if key in (10, 13, curses.KEY_ENTER):
            state.set_filter(text.strip())
            break
        if key == 27:
            # The escape key gives the filter up: the map shows every
            # flow again.
            state.set_filter("")
            break
        if key in (curses.KEY_BACKSPACE, 127, 8):
            text = text[:-1]
        elif 32 <= key < 127:
            text += chr(key)
        else:
            continue
        state.filter_input = text
        redraw()
    state.filter_input = None
    stdscr.nodelay(True)


def _zoom_with_mouse(map_: _Map, event: tuple[int, int, int, int, int]) -> None:
    """Zoom the map in or out with the wheel of the mouse.

    The wheel zooms around the point under the pointer: the city under
    the mouse stays under the mouse.  A wheel that is not on the map
    zooms around the middle of the map.

    Args:
        map_: The map to zoom.
        event: The event of the mouse, as ``curses.getmouse`` returns
            it: the id, the column, the line, the state of the buttons
            and the buttons.
    """
    _, mouse_x, mouse_y, _, buttons = event
    if mouse_y >= map_.map_height:
        cursor = None
    else:
        # A character cell of the map holds two dots in width and four
        # in height; the wheel is over the middle of the cell.
        cursor = (mouse_x * 2 + 1, mouse_y * 4 + 2)
    if buttons & curses.BUTTON4_PRESSED:
        map_.zoom_by(ZOOM_STEP, cursor)
    elif buttons & curses.BUTTON5_PRESSED:
        map_.zoom_by(1.0 / ZOOM_STEP, cursor)
