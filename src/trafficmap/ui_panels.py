"""The panels and the formatting helpers of the curses interface.

The status bar, the panels drawn over the map and the few functions
that turn numbers into the text of the interface live here.  They only
need the state of the interface and the map, not the terminal itself.
"""

from __future__ import annotations

from collections import Counter
from typing import TYPE_CHECKING

from trafficmap.flows import TOP_LIMIT, UNKNOWN_PROCESS, Flow, Stats
from trafficmap.ui_const import (
    HELP_LINES,
    HELP_PANEL_COLUMNS,
    MIN_ZOOM,
    TOP_PANEL_COLUMNS,
    TOP_PANEL_ROWS,
)
from trafficmap.ui_map import _Map
from trafficmap.ui_style import _C_DEFAULT, _C_PANEL, _C_WARNING

if TYPE_CHECKING:  # pragma: no cover - annotation only, keeps ui import acyclic
    from trafficmap.ui import _State

#: The units of the rates, in bytes per second.
_RATE_UNITS = (
    ("KB", 1_000.0),
    ("MB", 1_000.0**2),
    ("GB", 1_000.0**3),
    ("TB", 1_000.0**4),
)


def _is_root() -> bool:
    """Tell whether the program runs as root.

    The body lives in :mod:`trafficmap.ui` (Task 7 moves it to the
    collector module); looking it up at call time keeps the tests of the
    status bar able to patch the facade.
    """
    from trafficmap import ui

    return ui._is_root()


def _empty_stats() -> Stats:
    """Return the statistics of a machine that has no traffic yet."""
    return Stats(
        tx_rate=0.0,
        rx_rate=0.0,
        flows=0,
        peers=0,
        countries=Counter(),
        top=[],
        local=0,
        unknown=0,
    )


def _label_of(flow: Flow) -> str:
    """Return the name of a flow, as the status bar shows it.

    Args:
        flow: The flow.

    Returns:
        The name of the process and the port of the flow,
        ``"firefox:443"`` for example.
    """
    return f"{flow.process or UNKNOWN_PROCESS}:{flow.port}"


def _filtered_stats(state: _State, table_stats: Stats) -> Stats:
    """Return the statistics of the flows that are on the map.

    The rates of the machine, and the number of the local and of the
    unknown addresses, are the ones of the whole machine: they tell
    what the machine does, not what the map shows.  The number of the
    flows, the number of the peers, the countries and the busiest
    flows are the ones of the flows that pass the filter.

    Args:
        state: What the interface knows.
        table_stats: The statistics of the table of the flows.

    Returns:
        The statistics of the visible flows.
    """
    countries: Counter[str] = Counter()
    peers: set[str] = set()
    totals: dict[str, float] = {}
    for flow in state.visible_flows:
        peers.add(flow.remote.ip)
        countries[flow.remote.country] += 1
        label = _label_of(flow)
        totals[label] = totals.get(label, 0.0) + flow.tx_rate + flow.rx_rate
    top = sorted(totals.items(), key=lambda item: (-item[1], item[0]))
    return Stats(
        tx_rate=table_stats.tx_rate,
        rx_rate=table_stats.rx_rate,
        flows=len(state.visible_flows),
        peers=len(peers),
        countries=countries,
        top=top[:TOP_LIMIT],
        local=table_stats.local,
        unknown=table_stats.unknown,
    )


def _format_rate(value: float) -> str:
    """Format a rate in bytes per second.

    A rate is not an amount of bytes: it is what flows every second.
    The units are the decimal ones, and the value has one decimal, so
    that a rate of nine megabytes a second reads ``"9.0 MB/s"`` and not
    ``"9.0M"``.

    Args:
        value: The rate, in bytes per second.

    Returns:
        The rate with a decimal unit, ``"2.4 MB/s"`` for example.
    """
    number = float(value)
    if number < 1000.0:
        return f"{int(number)} B/s"
    for unit, scale in _RATE_UNITS:
        if number < scale * 1000.0:
            return f"{number / scale:.1f} {unit}/s"
    return f"{number / _RATE_UNITS[-1][1]:.1f} PB/s"


def _format_zoom(zoom: float) -> str:
    """Format the zoom factor for the status bar.

    Args:
        zoom: The zoom factor.

    Returns:
        The factor, ``"x3"`` for a preset and ``"x1.6"`` for a step of
        the wheel.
    """
    rounded = round(zoom)
    if abs(zoom - rounded) < 0.05:
        return f"x{rounded}"
    return f"x{zoom:.1f}"


def _format_coords(lat: float, lon: float) -> str:
    """Format a place for the status bar.

    Args:
        lat: The latitude, in degrees.
        lon: The longitude, in degrees.

    Returns:
        The place as ``"55.8N 37.6E"``.
    """
    north = "N" if lat >= 0 else "S"
    east = "E" if lon >= 0 else "W"
    return f"{abs(lat):.1f}{north} {abs(lon):.1f}{east}"


def _format_packets(value: float) -> str:
    """Format a rate of packets per second.

    Args:
        value: The rate, in packets per second.

    Returns:
        The rate, ``"834 pkt/s"`` or ``"12.4k pkt/s"`` for example.
    """
    number = float(value)
    if number < 1000.0:
        return f"{int(number)} pkt/s"
    return f"{number / 1000.0:.1f}k pkt/s"


def _top_panel(map_: _Map, state: _State) -> list[tuple[int, int, str, int]]:
    """Return the panel of the busiest flows.

    The panel is drawn over the last columns of the map.

    Args:
        map_: The map.
        state: What the interface knows.

    Returns:
        The lines of the panel, each a ``(line, column, text, colour)``.
    """
    column = max(0, map_.cols - TOP_PANEL_COLUMNS)
    lines = [" busiest flows"]
    busiest = sorted(
        state.visible_flows, key=lambda flow: -(flow.tx_rate + flow.rx_rate)
    )
    for flow in busiest[:TOP_PANEL_ROWS]:
        arrow = "↑" if flow.tx_rate >= flow.rx_rate else "↓"
        rate = _format_rate(flow.tx_rate + flow.rx_rate)
        label = _label_of(flow)[:14].ljust(14)
        lines.append(f" {label} {flow.remote.country:<2} {arrow}{rate:>6}")
    return _panel_lines(lines, column, TOP_PANEL_COLUMNS)


def _help_panel(map_: _Map) -> list[tuple[int, int, str, int]]:
    """Return the panel of the keys.

    The panel is drawn on the left of the map, so that it does not
    cover the panel of the busiest flows.

    Args:
        map_: The map.

    Returns:
        The lines of the panel, each a ``(line, column, text, colour)``.
    """
    column = 2
    return _panel_lines(list(HELP_LINES), column, HELP_PANEL_COLUMNS)


def _panel_lines(
    lines: list[str], column: int, width: int
) -> list[tuple[int, int, str, int]]:
    """Return the lines of a panel, on a background of their own.

    Args:
        lines: The lines of the panel.
        column: The column the panel starts at.
        width: The width of the panel.

    Returns:
        The lines of the panel, each a ``(line, column, text, colour)``.
    """
    return [
        (index, column, line[:width].ljust(width), _C_PANEL)
        for index, line in enumerate(lines)
    ]


def _status_lines(
    map_: _Map, state: _State, stats: Stats
) -> list[list[tuple[str, int]]]:
    """Return the three lines of the status bar.

    Args:
        map_: The map.
        state: What the interface knows.
        stats: The statistics of the traffic.

    Returns:
        The lines of the status bar, each a list of ``(text, colour)``.
    """
    parts = [
        f"↑ {_format_rate(stats.tx_rate)}",
        f"↓ {_format_rate(stats.rx_rate)}",
        f"flows {stats.flows}",
        f"peers {stats.peers}",
        f"local {stats.local}",
    ]
    if stats.unknown:
        parts.append(f"unknown {stats.unknown}")
    if state.packet_rate > 0:
        parts.append(_format_packets(state.packet_rate))
    countries = [code for code, _ in stats.countries.most_common(4) if code != "--"]
    if countries:
        parts.append(" ".join(countries))
    first = [("   ".join(parts)[: map_.cols], _C_DEFAULT)]

    items = []
    for label, rate in stats.top[:3]:
        arrow = state.directions.get(label, "·")
        items.append(f"{label} {arrow}{_format_rate(rate)}")
    second = [(" · ".join(items)[: map_.cols], _C_DEFAULT)]

    third: list[tuple[str, int]] = []
    # The warnings stay whatever the width of the terminal is: they say
    # what the map shows and what is broken with it.
    fixed: list[tuple[str, int]] = []
    parts: list[tuple[str, int]] = []
    sockets_without_root = state.sockets_only and not _is_root()
    if sockets_without_root:
        # Not root and the sockets are read: they show only the
        # sockets of the user.  With root, or with the packets of the
        # machine, this warning would be a lie.
        #
        # The warning comes before the error of the collector: it is
        # short, and the error is long enough to be cut by the width
        # of the terminal.
        fixed.append(("no root: only your sockets", _C_WARNING))
    if state.error:
        # The collector is down: the banner comes first, it is the
        # most important thing the user has to know.
        fixed.append((f"{state.error_label}: {state.error}", _C_WARNING))
    parts.append((state.anchor_text, _C_DEFAULT))
    if map_.zoom > MIN_ZOOM:
        viewport = map_.viewport()
        parts.append((f"zoom {_format_zoom(map_.zoom)}", _C_DEFAULT))
        parts.append(
            (
                f"at {_format_coords(viewport.center_lat, viewport.center_lon)}",
                _C_DEFAULT,
            )
        )
    if state.filter_input is not None:
        parts.append((f"filter: {state.filter_input}", _C_DEFAULT))
    elif state.filter:
        parts.append((f"filter: {state.filter}", _C_DEFAULT))
    if state.paused:
        parts.append(("paused", _C_WARNING))
    hints = ("q quit  ? help", _C_DEFAULT)
    parts.append(hints)
    # The last parts are the least important ones: they are the first
    # to go when the line is too long.
    while len(parts) > 1 and _length(_join(fixed + parts)) > map_.cols:
        parts.pop()
    third = _cut(_join(fixed + parts), map_.cols)

    return [first, second, third]


def _join(parts: list[tuple[str, int]]) -> list[tuple[str, int]]:
    """Join the pieces of a line with a dot between them.

    Args:
        parts: The pieces of the line.

    Returns:
        The pieces of the line, with the separators between them.
    """
    segments: list[tuple[str, int]] = []
    for index, (text, colour) in enumerate(parts):
        if index:
            segments.append((" · ", _C_DEFAULT))
        segments.append((text, colour))
    return segments


def _length(segments: list[tuple[str, int]]) -> int:
    """Return the length of a line, in characters.

    Args:
        segments: The pieces of the line.

    Returns:
        The number of characters of the line.
    """
    return sum(len(text) for text, _ in segments)


def _cut(segments: list[tuple[str, int]], width: int) -> list[tuple[str, int]]:
    """Cut a list of segments to a width.

    The text that does not fit is cut with an ellipsis, so that the
    user knows that the line says more than it shows.

    Args:
        segments: The segments of the line.
        width: The width of the line, in characters.

    Returns:
        The segments that fit in the width.
    """
    cut: list[tuple[str, int]] = []
    left = width
    for text, colour in segments:
        if left <= 0:
            break
        if len(text) > left:
            piece = text[: max(0, left - 1)].rstrip() + "…"
            cut.append((piece, colour))
            break
        cut.append((text, colour))
        left -= len(text)
    return cut
