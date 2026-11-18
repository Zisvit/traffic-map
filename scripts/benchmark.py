#!/usr/bin/env python3
"""Measure the frame time of a crowded traffic map.

A fixed scene of 200 comets is rendered 300 times without a terminal, and
the mean, median and 95th percentile of the frame times are printed in
milliseconds.  The remote points and the birth times are deterministic, so
two runs on the same machine are comparable.  This is a measurement tool:
it neither starts a terminal nor captures packets.
"""

from __future__ import annotations

import statistics
import time
from collections.abc import Iterator
from dataclasses import replace

from trafficmap.anim import PATH_SAMPLES
from trafficmap.config import load_config
from trafficmap.geo import Geo
from trafficmap.projection import great_circle
from trafficmap.ui import _Map, _State, _render
from trafficmap.ui_const import SNAPSHOT_COLS, SNAPSHOT_ROWS, ZOOM_PRESETS

#: The anchor of the scene, the same as ``--anchor 56.8587,35.9176``.
ANCHOR = (56.8587, 35.9176)

#: The moment the frames are drawn.  Every comet is still alive then.
FRAME_NOW = 0.6

#: Number of frames that are timed.
FRAMES = 300

#: Number of comets, each on its own route.
COMETS = 200

#: Births are spread over the first half second.  At ``FRAME_NOW`` the
#: comets are between 0.1 and 0.6 seconds old, well inside ``COMET_TTL``.
BIRTH_SPAN = 0.5


def remote_points(count: int) -> Iterator[tuple[float, float]]:
    """Yield distinct remote places for the routes of the comets.

    Latitudes are spread evenly and longitudes step by a number coprime
    with ``count``, so every point is different and the set does not
    depend on chance.

    Args:
        count: How many places to yield.

    Yields:
        ``(lat, lon)`` pairs in degrees.
    """
    for index in range(count):
        lat = -80.0 + 160.0 * index / (count - 1)
        lon = -180.0 + 360.0 * ((index * 37) % count) / count
        yield (lat, lon)


def main() -> None:
    """Build the scene, time the frames and print the three statistics."""
    cfg = replace(load_config([]), anchor=ANCHOR, no_anchor=True)

    state = _State(cfg)
    map_ = _Map(cfg, SNAPSHOT_COLS, SNAPSHOT_ROWS)
    # Key 3 of the presets is the 12x zoom: ZOOM_PRESETS[3] == 12.0.
    map_.zoom = ZOOM_PRESETS[3]

    spot = Geo(
        ip=f"{ANCHOR[0]:.4f},{ANCHOR[1]:.4f}",
        lat=ANCHOR[0],
        lon=ANCHOR[1],
        country="--",
        city=None,
        asn=None,
        org=None,
    )
    state.anchor = spot
    state.animator.anchor = spot
    map_.anchor = spot

    for index, remote in enumerate(remote_points(COMETS)):
        born = index * BIRTH_SPAN / COMETS
        path = great_circle(ANCHOR, remote, PATH_SAMPLES)
        state.animator.spawn("out", path, born)

    # Guard the premise: a later change must not quietly shrink the
    # scene or send two comets along the same route.
    alive = [comet for comet in state.animator.comets if not comet.expired(FRAME_NOW)]
    assert len(alive) == COMETS, f"{len(alive)} comets alive, expected {COMETS}"
    routes = {tuple(comet.path) for comet in alive}
    assert len(routes) == COMETS, f"{len(routes)} distinct routes, expected {COMETS}"

    # Fill the caches of the land, the coast, the borders and the places
    # before the timed loop, so that only the frame drawing is measured.
    _render(map_, state, FRAME_NOW, state.stats)

    samples: list[float] = []
    for _ in range(FRAMES):
        start = time.perf_counter()
        _render(map_, state, FRAME_NOW, state.stats)
        samples.append((time.perf_counter() - start) * 1000.0)

    p95 = statistics.quantiles(samples, n=20, method="inclusive")[18]
    print(f"scene: {len(alive)} comets, {FRAMES} frames")
    print(f"mean   : {statistics.mean(samples):.2f} ms")
    print(f"median : {statistics.median(samples):.2f} ms")
    print(f"p95    : {p95:.2f} ms")


if __name__ == "__main__":
    main()
