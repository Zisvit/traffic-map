"""Rendering of the frames of the curses interface.

The frame of a map, the cells the comets touch and the overlays of the
labels and the panels live here.  The interface only asks for a frame
and paints it; nothing in here needs the screen itself.
"""

from __future__ import annotations

import math
from dataclasses import dataclass, field

from trafficmap.anim import STYLE_LAND, Animator
from trafficmap.braille import Canvas
from trafficmap.flows import Stats
from trafficmap.places import COUNTRY_MIN_ZOOM, Label, layout_labels
from trafficmap.projection import Viewport, project
from trafficmap.ui_const import (
    BORDER_MIN_ZOOM,
    HELP_LINES,
    HELP_PANEL_COLUMNS,
    MIN_ZOOM,
    TOP_PANEL_COLUMNS,
    TOP_PANEL_ROWS,
    _EDGE_ARROWS,
)
from trafficmap.ui_map import _normalize_lon
from trafficmap.ui_panels import _help_panel, _status_lines, _top_panel
from trafficmap.ui_style import (
    _ASCII_GLYPHS,
    _ASCII_UNKNOWN,
    _BORDER_ASCII,
    _BORDER_GLYPHS,
    _C_ANCHOR,
    _C_BORDER,
    _C_CITY,
    _C_DEFAULT,
    _C_LABEL,
    _C_PEER,
    _IN_BY_STYLE,
    _OUT_BY_STYLE,
    _PLAIN_BY_STYLE,
)

#: The canvas the incoming comets are drawn on a second time, to know
#: which cells they touch.  It is kept between the frames and cleared
#: at every frame: a new one at every frame would cost an allocation
#: the size of the map at every frame.
_scratch: Canvas | None = None

#: The size the scratch canvas was built for.
_scratch_size: tuple[int, int] = (0, 0)


@dataclass(frozen=True, slots=True)
class _Frame:
    """One frame of the interface, ready to be painted.

    Attributes:
        cols: The width of the screen, in characters.
        map_height: The number of lines the map takes.
        rows: The lines of the map, each a list of ``(text, colour)``.
        overlays: The pieces of text that are put on the map, each a
            ``(line, column, text, colour)``.
        status: The lines of the status bar, each a list of
            ``(text, colour)``.
    """

    cols: int
    map_height: int
    rows: list[list[tuple[str, int]]] = field(default_factory=list)
    overlays: list[tuple[int, int, str, int]] = field(default_factory=list)
    status: list[list[tuple[str, int]]] = field(default_factory=list)

    def text(self) -> str:
        """Return the frame as plain text, without any escape.

        The overlays are put over the map, as the terminal shows them:
        the labels, the panels and the arrows belong to the picture of
        a frame.

        Returns:
            The lines of the map and of the status bar, one per line.
        """
        lines = [list("".join(text for text, _ in row)) for row in self.rows]
        for line, column, text, _colour in self.overlays:
            if not (0 <= line < len(lines)):
                continue
            row = lines[line]
            for offset, char in enumerate(text):
                if 0 <= column + offset < len(row):
                    row[column + offset] = char
        lines.extend("".join(text for text, _ in row) for row in self.status)
        return "\n".join("".join(row) for row in lines) + "\n"


def _scratch_canvas(width: int, height: int) -> Canvas:
    """Return the scratch canvas of the incoming comets, empty.

    The canvas of the last frame is reused when it has the right size,
    and it is cleared: it holds nothing but the comets of this frame.

    Args:
        width: The width of the canvas, in dots.
        height: The height of the canvas, in dots.

    Returns:
        The scratch canvas, empty.
    """
    global _scratch, _scratch_size
    if _scratch is None or _scratch_size != (width, height):
        _scratch = Canvas(width, height)
        _scratch_size = (width, height)
    else:
        _scratch.clear()
    return _scratch


def _in_cells(
    animator: Animator, viewport: Viewport, width: int, height: int, now: float
) -> dict[int, dict[int, str]]:
    """Return the cells the incoming comets are on.

    The canvas holds the style of a dot, not the direction of the comet
    it belongs to, so the comets that come to the machine are drawn a
    second time on a scratch canvas: the cells that canvas touches are
    the cells to paint in cyan.

    Args:
        animator: The animation of the map.
        viewport: The part of the world the canvas shows.
        width: The width of the canvas, in dots.
        height: The height of the canvas, in dots.
        now: The moment of the frame, in seconds.

    Returns:
        The direction of the comets of every cell, by line and column.
    """
    cells: dict[int, dict[int, str]] = {}
    comets = [
        comet
        for comet in animator.comets
        if comet.kind == "in" and not comet.expired(now)
    ]
    if not comets:
        return cells
    scratch = _scratch_canvas(width, height)
    for comet in comets:
        points = comet.trail(now, animator.trail_length)
        if not points:
            continue
        previous: tuple[int, int] | None = None
        for lat, lon in points:
            point = project(lat, lon, viewport)
            if point is None:
                previous = None
                continue
            if previous is not None:
                scratch.line(previous[0], previous[1], point[0], point[1], 1)
            else:
                # The first point of the trail has no line to it: it
                # is marked by itself, or the head of a newborn comet
                # would be painted in the colour of the other comets.
                scratch.set(point[0], point[1], 1)
            previous = point
    for cy, row in enumerate(scratch.cell_styles()):
        for cx, style in enumerate(row):
            if style:
                cells.setdefault(cy, {})[cx] = "in"
    return cells


def _colour_of(style: int, direction: str | None) -> int:
    """Return the colour of a cell of the map.

    Args:
        style: The style of the cell.
        direction: The direction of the comet the cell belongs to, if
            any.

    Returns:
        The index of the colour in the palette.
    """
    if direction == "in" and style in _IN_BY_STYLE:
        return _IN_BY_STYLE[style]
    if direction == "out" and style in _OUT_BY_STYLE:
        return _OUT_BY_STYLE[style]
    if style in _OUT_BY_STYLE:
        return _OUT_BY_STYLE[style]
    return _PLAIN_BY_STYLE.get(style, _C_DEFAULT)


def _text_rows(canvas: Canvas, styles: list[list[int]], ascii_mode: bool) -> list[str]:
    """Return the text of every character row of the map.

    The Braille mode uses the characters the canvas builds: one cell of
    the canvas is one character of the Unicode block U+2800, and the
    eight dots of the cell are the eight dots of the character.

    The ASCII mode uses one character per cell instead: the character is
    the glyph of the style of the cell, so a terminal whose font has no
    Braille glyphs still shows the map.  The styles are the same, only
    the characters change.

    Args:
        canvas: The canvas of the map.
        styles: The style of every cell of the canvas, one list per row.
        ascii_mode: Whether the map is drawn with ASCII characters.

    Returns:
        The text of the rows of the map, one string per character row.
    """
    if not ascii_mode:
        return canvas.rows()
    return [
        "".join(_ASCII_GLYPHS.get(style, _ASCII_UNKNOWN) for style in row)
        for row in styles
    ]


def _render(
    map_: "_Map", state: "_State", now: float, stats: Stats
) -> _Frame:
    """Draw one frame of the map.

    Args:
        map_: The map: the canvas, the land and the viewport.
        state: What the interface knows.
        now: The moment of the frame, in seconds.
        stats: The statistics of the traffic.

    Returns:
        The frame, ready to be painted.
    """
    canvas = map_.canvas
    canvas.clear()
    canvas.blit_land(map_.coastline_mask())
    viewport = map_.viewport()
    state.animator.draw(canvas, viewport, now)

    style_rows = canvas.cell_styles()
    text_rows = _text_rows(canvas, style_rows, state.cfg.ascii)
    overrides = _in_cells(state.animator, viewport, canvas.width, canvas.height, now)

    rows: list[list[tuple[str, int]]] = []
    for y, style_row in enumerate(style_rows):
        text = text_rows[y]
        row_overrides = overrides.get(y, {})
        segments: list[tuple[str, int]] = []
        start = 0
        current = _colour_of(style_row[0], row_overrides.get(0))
        for x in range(1, len(style_row)):
            colour = _colour_of(style_row[x], row_overrides.get(x))
            if colour != current:
                segments.append((text[start:x], current))
                start = x
                current = colour
        segments.append((text[start:], current))
        rows.append(segments)

    overlays: list[tuple[int, int, str, int]] = []
    overlays.extend(_border_overlays(map_, style_rows, state.cfg.ascii))
    overlays.extend(_place_overlays(state, viewport, map_))
    overlays.extend(_anchor_overlays(state, viewport, map_))
    overlays.extend(_edge_markers(state, viewport, map_))
    if state.show_top:
        overlays.extend(_top_panel(map_, state))
    if state.show_help:
        overlays.extend(_help_panel(map_))

    return _Frame(
        cols=map_.cols,
        map_height=map_.map_height,
        rows=rows,
        overlays=overlays,
        status=_status_lines(map_, state, stats),
    )


def _border_overlays(
    map_: "_Map", style_rows: list[list[int]], ascii_mode: bool
) -> list[tuple[int, int, str, int]]:
    """Return the country borders as character cells.

    A border cell that holds a peer, a comet or the anchor is left to
    the element that is already there: the data is more important than
    the line of the border.

    Args:
        map_: The map whose borders are drawn.
        style_rows: The style of every cell of the map.
        ascii_mode: Whether the map is drawn with ASCII characters.

    Returns:
        The border cells, each a ``(line, column, text, colour)``.
    """
    glyphs = _BORDER_ASCII if ascii_mode else _BORDER_GLYPHS
    overlays: list[tuple[int, int, str, int]] = []
    for (line, column), code in sorted(map_.borders().items()):
        if not (0 <= line < len(style_rows) and 0 <= column < len(style_rows[line])):
            continue
        if style_rows[line][column] > STYLE_LAND:
            continue
        overlays.append((line, column, glyphs.get(code, "·"), _C_BORDER))
    return overlays


def _anchor_overlays(
    state: "_State", viewport: Viewport, map_: "_Map"
) -> list[tuple[int, int, str, int]]:
    """Return the name of the anchor next to its dot, when zoomed in.

    Args:
        state: What the interface knows.
        viewport: The part of the world the canvas shows.
        map_: The map.

    Returns:
        The label of the anchor, or an empty list when the map is not
        zoomed in or the anchor is not known.
    """
    anchor = state.anchor
    if map_.zoom < BORDER_MIN_ZOOM or anchor is None:
        return []
    if anchor.lat is None or anchor.lon is None:
        return []
    point = project(anchor.lat, anchor.lon, viewport)
    if point is None:
        return []
    line = point[1] // 4
    column = point[0] // 2
    name = (anchor.city or "you").strip()
    text = f" {name}"[: max(0, map_.cols - column - 1)]
    if line >= map_.map_height or not text.strip():
        return []
    return [(line, column + 1, text, _C_ANCHOR)]


def _edge_markers(
    state: "_State", viewport: Viewport, map_: "_Map"
) -> list[tuple[int, int, str, int]]:
    """Return arrows to the peers and the anchor that are off the map.

    A zoomed view leaves most of the traffic outside the map.  An arrow
    on the edge says in which direction the peer is, so that the map
    does not look empty when the flows are just over the horizon.

    Args:
        state: What the interface knows.
        viewport: The part of the world the canvas shows.
        map_: The map.

    Returns:
        The edge arrows, each a ``(line, column, text, colour)``.
    """
    if map_.zoom <= MIN_ZOOM:
        return []
    markers: dict[tuple[int, int], tuple[str, int]] = {}
    places: list[tuple[float, float, int]] = []
    for peer in state.animator.visible_peers:
        geo = peer.geo
        if geo.lat is not None and geo.lon is not None:
            places.append((geo.lat, geo.lon, _C_PEER))
    anchor = state.anchor
    if anchor is not None and anchor.lat is not None and anchor.lon is not None:
        places.append((anchor.lat, anchor.lon, _C_ANCHOR))
    for lat, lon, colour in places:
        cell = _edge_cell(lat, lon, viewport, map_)
        if cell is None:
            continue
        line, column, arrow = cell
        markers.setdefault((line, column), (arrow, colour))
    return [
        (line, column, arrow, colour)
        for (line, column), (arrow, colour) in markers.items()
    ]


def _edge_cell(
    lat: float, lon: float, viewport: Viewport, map_: "_Map"
) -> tuple[int, int, str] | None:
    """Return the edge cell and the arrow of a point outside the view.

    Args:
        lat: The latitude of the point.
        lon: The longitude of the point.
        viewport: The part of the world the canvas shows.
        map_: The map.

    Returns:
        ``(line, column, arrow)``, or ``None`` when the point is on the
        map (or the map is too small for a marker).
    """
    dlon = _normalize_lon(lon - viewport.center_lon) / viewport.lon_span
    dlat = (viewport.center_lat - lat) / viewport.lat_span
    if abs(dlon) <= 0.5 and abs(dlat) <= 0.5:
        return None
    tx = 0.5 / abs(dlon) if dlon else float("inf")
    ty = 0.5 / abs(dlat) if dlat else float("inf")
    step = min(tx, ty)
    x = 0.5 + dlon * step
    y = 0.5 + dlat * step
    column = min(max(int(x * map_.cols), 0), map_.cols - 1)
    line = min(max(int(y * map_.map_height), 0), map_.map_height - 1)
    angle = math.atan2(dlat, dlon)
    octant = int((angle + math.pi / 8.0) / (math.pi / 4.0)) % 8
    return (line, column, _EDGE_ARROWS[octant])


def _place_overlays(
    state: "_State", viewport: Viewport, map_: "_Map"
) -> list[tuple[int, int, str, int]]:
    """Return the names of the countries and the cities of the view.

    The labels are placed on the character grid: they step aside for
    one another, for the panels and for the dots that are already on
    the map.  The moving comets are not part of the grid: a label that
    stepped aside for a comet would step back a moment later.

    Args:
        state: What the interface knows.
        viewport: The part of the world the canvas shows.
        map_: The map.

    Returns:
        The labels, each a ``(line, column, text, colour)``.
    """
    if not state.show_labels or map_.zoom < COUNTRY_MIN_ZOOM:
        return []
    countries, cities = map_.places()
    if not countries and not cities:
        return []
    labels: list[Label] = layout_labels(
        countries,
        cities,
        viewport,
        map_.zoom,
        map_.cols,
        map_.map_height,
        _blocked_cells(state, viewport, map_),
    )
    overlays: list[tuple[int, int, str, int]] = []
    for label in labels:
        colour = _C_CITY if label.kind == "city" else _C_LABEL
        text = label.text
        if label.marker and state.cfg.ascii:
            # The bullet is not an ASCII character: the plain mode
            # keeps to the characters every font has.
            text = "o"
        overlays.append((label.line, label.column, text, colour))
    return overlays


def _blocked_cells(
    state: "_State", viewport: Viewport, map_: "_Map"
) -> set[tuple[int, int]]:
    """Return the cells a place label must leave alone.

    The panels, the dot of the anchor and its name, the arrows to the
    peers that are off the map and the dots of the peers on it.  The
    moving comets are not here: a label that stepped aside for a comet
    would step back a moment later.

    Args:
        state: What the interface knows.
        viewport: The part of the world the canvas shows.
        map_: The map.

    Returns:
        The cells that are taken, by ``(line, column)``.
    """
    blocked: set[tuple[int, int]] = set()
    if state.show_top:
        first = max(0, map_.cols - TOP_PANEL_COLUMNS)
        for line in range(min(TOP_PANEL_ROWS + 1, map_.map_height)):
            for column in range(first, map_.cols):
                blocked.add((line, column))
    if state.show_help:
        last = min(map_.cols, 2 + HELP_PANEL_COLUMNS)
        for line in range(min(len(HELP_LINES), map_.map_height)):
            for column in range(2, last):
                blocked.add((line, column))
    for line, column, text, _colour in _anchor_overlays(state, viewport, map_):
        for offset in range(len(text)):
            blocked.add((line, column + offset))
    anchor = state.anchor
    if anchor is not None and anchor.lat is not None and anchor.lon is not None:
        point = project(anchor.lat, anchor.lon, viewport)
        if point is not None:
            blocked.add((point[1] // 4, point[0] // 2))
    for peer in state.animator.visible_peers:
        geo = peer.geo
        if geo.lat is None or geo.lon is None:
            continue
        point = project(geo.lat, geo.lon, viewport)
        if point is not None:
            blocked.add((point[1] // 4, point[0] // 2))
    for line, column, _text, _colour in _edge_markers(state, viewport, map_):
        blocked.add((line, column))
    return blocked
