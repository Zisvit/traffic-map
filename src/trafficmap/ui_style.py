"""Palette and painting helpers of the curses interface.

The colours, the ASCII glyphs and the few functions that write on the
screen live here, so that the rest of the interface needs no knowledge
of the terminal itself.
"""

from __future__ import annotations

import curses
from dataclasses import dataclass

from trafficmap.anim import (
    STYLE_ANCHOR,
    STYLE_COMET_HEAD,
    STYLE_LAND,
    STYLE_PEER,
    STYLE_PULSE,
    STYLE_PULSE_DIM,
    STYLE_TRAIL_BRIGHT,
    STYLE_TRAIL_DIM,
    STYLE_TRAIL_MID,
)
from trafficmap.worldmap import (
    BORDER_CROSS,
    BORDER_DOWN,
    BORDER_HORIZONTAL,
    BORDER_UP,
    BORDER_VERTICAL,
)


@dataclass(frozen=True, slots=True)
class _Colour:
    """The colours of one kind of element of the map.

    Attributes:
        fg: The colour of the glyphs, ``-1`` for the default one.
        bg: The colour of the background, ``-1`` for the default one.
        attr: The attributes of the glyphs.
    """

    fg: int
    bg: int
    attr: int


#: The palette of the interface.  The first entry is the default one and
#: needs no colour pair: it is the colour of the terminal itself.
_PALETTE: tuple[_Colour, ...] = (
    _Colour(-1, -1, 0),  # 0: the default colour
    _Colour(curses.COLOR_BLUE, -1, 0),  # 1: the land
    _Colour(curses.COLOR_WHITE, -1, curses.A_BOLD),  # 2: the anchor
    _Colour(curses.COLOR_YELLOW, -1, 0),  # 3: a peer
    _Colour(curses.COLOR_GREEN, -1, curses.A_DIM),  # 4: an outgoing tail
    _Colour(curses.COLOR_GREEN, -1, 0),  # 5: an outgoing tail
    _Colour(curses.COLOR_GREEN, -1, curses.A_BOLD),  # 6: an outgoing comet
    _Colour(curses.COLOR_CYAN, -1, curses.A_DIM),  # 7: an incoming tail
    _Colour(curses.COLOR_CYAN, -1, 0),  # 8: an incoming tail
    _Colour(curses.COLOR_CYAN, -1, curses.A_BOLD),  # 9: an incoming comet
    _Colour(curses.COLOR_YELLOW, -1, curses.A_BOLD),  # 10: a warning
    _Colour(curses.COLOR_WHITE, curses.COLOR_BLUE, 0),  # 11: a panel
    _Colour(curses.COLOR_WHITE, -1, curses.A_DIM),  # 12: a country label
    _Colour(curses.COLOR_MAGENTA, -1, curses.A_BOLD),  # 13: a pulse
    _Colour(curses.COLOR_WHITE, -1, curses.A_DIM),  # 14: a country border
    _Colour(curses.COLOR_CYAN, -1, curses.A_DIM),  # 15: a city label
)

_C_DEFAULT = 0
_C_LAND = 1
_C_ANCHOR = 2
_C_PEER = 3
_C_OUT = (4, 5, 6)
_C_IN = (7, 8, 9)
_C_WARNING = 10
_C_PANEL = 11
_C_LABEL = 12
_C_PULSE = 13
_C_BORDER = 14
_C_CITY = 15

#: The colour of every style of the canvas, for the comets that leave.
_OUT_BY_STYLE: dict[int, int] = {
    STYLE_TRAIL_DIM: _C_OUT[0],
    STYLE_TRAIL_MID: _C_OUT[1],
    STYLE_TRAIL_BRIGHT: _C_OUT[2],
    STYLE_COMET_HEAD: _C_OUT[2],
}

#: The colour of every style of the canvas, for the comets that come.
_IN_BY_STYLE: dict[int, int] = {
    STYLE_TRAIL_DIM: _C_IN[0],
    STYLE_TRAIL_MID: _C_IN[1],
    STYLE_TRAIL_BRIGHT: _C_IN[2],
    STYLE_COMET_HEAD: _C_IN[2],
}

#: The colour of every style of the canvas that is not a comet.
_PLAIN_BY_STYLE: dict[int, int] = {
    0: _C_DEFAULT,
    STYLE_LAND: _C_LAND,
    STYLE_PEER: _C_PEER,
    STYLE_ANCHOR: _C_ANCHOR,
    STYLE_PULSE: _C_PULSE,
    STYLE_PULSE_DIM: _C_PULSE,
}

#: The glyph of every style of the canvas, for the ASCII mode.  The
#: empty cell is a space, so that the grid keeps its places.
_ASCII_GLYPHS: dict[int, str] = {
    0: " ",
    STYLE_LAND: "#",
    STYLE_TRAIL_DIM: "-",
    STYLE_TRAIL_MID: "-",
    STYLE_TRAIL_BRIGHT: "-",
    STYLE_PEER: "*",
    STYLE_COMET_HEAD: "+",
    STYLE_ANCHOR: "O",
    STYLE_PULSE: "*",
    STYLE_PULSE_DIM: "*",
}

#: The glyph of a cell whose style is not known.
_ASCII_UNKNOWN = " "

#: The glyph of every direction of a country border, in Braille mode.
#: A single dot is less disruptive than a box-drawing character: the
#: land around it is still one Braille block, and the border reads as a
#: dotted line of the map rather than a second drawing.
_BORDER_GLYPHS: dict[int, str] = {
    BORDER_HORIZONTAL: "·",
    BORDER_VERTICAL: "·",
    BORDER_DOWN: "·",
    BORDER_UP: "·",
    BORDER_CROSS: "·",
}

#: The same glyphs in ASCII mode, for a font without Braille.  A dot
#: is as quiet as the Braille middle dot and needs no box drawing.
_BORDER_ASCII: dict[int, str] = {
    BORDER_HORIZONTAL: ".",
    BORDER_VERTICAL: ".",
    BORDER_DOWN: ".",
    BORDER_UP: ".",
    BORDER_CROSS: ".",
}


def _init_colours() -> None:
    """Give every colour of the palette a pair of the terminal."""
    if not curses.has_colors():
        return
    try:
        curses.start_color()
        curses.use_default_colors()
    except curses.error:  # pragma: no cover - a terminal without colours
        return
    for index, colour in enumerate(_PALETTE):
        if index == 0:
            continue
        try:
            curses.init_pair(index, colour.fg, colour.bg)
        except curses.error:  # pragma: no cover - a terminal with few pairs
            return


def _attr(colour: int) -> int:
    """Return the attribute of a colour of the palette.

    Args:
        colour: The index of the colour.

    Returns:
        The attribute to give to ``addstr``.
    """
    if not curses.has_colors():
        return _PALETTE[colour].attr
    return curses.color_pair(colour) | _PALETTE[colour].attr


def _paint(stdscr: "curses.window", frame: _Frame) -> None:
    """Draw a frame on the screen.

    Args:
        stdscr: The screen of the terminal.
        frame: The frame to draw.
    """
    for line, segments in enumerate(frame.rows):
        column = 0
        for text, colour in segments:
            _addstr(stdscr, line, column, text, colour)
            column += len(text)
    for line, column, text, colour in frame.overlays:
        _addstr(stdscr, line, column, text, colour)
    for index, segments in enumerate(frame.status):
        line = frame.map_height + index
        try:
            # A status line gets shorter when the view goes back to the
            # whole world: without this the tail of the old line stays
            # on the screen.
            stdscr.move(line, 0)
            stdscr.clrtoeol()
        except curses.error:
            pass
        column = 0
        for text, colour in segments:
            _addstr(stdscr, line, column, text, colour)
            column += len(text)
    stdscr.refresh()


def _addstr(
    stdscr: "curses.window", line: int, column: int, text: str, colour: int
) -> None:
    """Write a piece of text on the screen, and survive the edge of it.

    Args:
        stdscr: The screen of the terminal.
        line: The line of the text.
        column: The column of the text.
        text: The text.
        colour: The colour of the text.
    """
    if not text:
        return
    try:
        stdscr.addstr(line, column, text, _attr(colour))
    except curses.error:
        # The text does not fit: the edge of the screen is not worth a
        # crash.
        pass
