#!/usr/bin/env python3
"""Measure the frame time of a crowded traffic map.

Two scenes are timed without a terminal:

* The render-only scene draws a fixed set of 200 comets, zoom x12, 300
  times.  The remote points and the birth times are deterministic, so
  two runs on the same machine are comparable.  Its statistics are
  printed with the labels ``mean``, ``median`` and ``p95``.
* The pipeline scene measures a whole frame of the live program: the
  sockets of a poll become flows and events, the events move the
  animator, the state is updated, the expired comets are pruned and the
  frame is drawn.  Its statistics carry the ``pipeline`` prefix.

Both scenes use the same anchor, zoom and terminal size.  This is a
measurement tool: it neither starts a terminal nor captures packets.
"""

from __future__ import annotations

import statistics
import time
from collections.abc import Iterator
from dataclasses import replace

from trafficmap.anim import PATH_SAMPLES
from trafficmap.collector_ss import SocketRow
from trafficmap.config import Config, load_config
from trafficmap.flows import FlowTable
from trafficmap.geo import Geo, GeoResolver
from trafficmap.projection import great_circle
from trafficmap.ui import _Map, _State, _spawn_pulses, _render
from trafficmap.ui_const import SNAPSHOT_COLS, SNAPSHOT_ROWS, ZOOM_PRESETS

#: The anchor of the scene, the same as ``--anchor 56.8587,35.9176``.
ANCHOR = (56.8587, 35.9176)

#: The moment the frames of the render-only scene are drawn.  Every
#: comet is still alive then.
FRAME_NOW = 0.6

#: Number of frames that are timed, in both scenes.
FRAMES = 300

#: Number of comets, each on its own route, in the render-only scene.
COMETS = 200

#: Births are spread over the first half second.  At ``FRAME_NOW`` the
#: comets are between 0.1 and 0.6 seconds old, well inside ``COMET_TTL``.
BIRTH_SPAN = 0.5

#: Twenty real public addresses from the fixtures and the dumps.  They
#: are resolved once with a fixed home, so anycast places are stable.
PIPELINE_IPS = (
    "1.1.1.1",
    "8.8.8.8",
    "142.250.185.78",
    "9.9.9.9",
    "104.16.24.84",
    "140.82.121.3",
    "149.154.167.50",
    "91.108.56.106",
    "3.173.21.63",
    "64.233.165.188",
    "13.107.42.14",
    "8.8.4.4",
    "1.1.1.2",
    "193.29.139.249",
    "194.109.5.14",
    "145.100.128.9",
    "213.127.129.83",
    "84.25.32.9",
    "199.165.136.101",
    "11.0.0.1",
)

#: Ten pids over twenty addresses give the 200 flows of the pipeline.
PIPELINE_PIDS = tuple(range(100, 110))

#: Length of a poll of the pipeline, in seconds.  The table computes its
#: rates over this interval, the same way the live collector does.
POLL_SECONDS = 0.02
POLL_MS = round(POLL_SECONDS * 1000)

#: Bytes each socket gains per frame.  Over a 0.02 s poll these are
#: rates far above the 4 KiB/s threshold that spawns comets.
TX_STEP = 20_000
RX_STEP = 8_000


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


def make_scene(cfg: Config) -> tuple[_State, _Map]:
    """Build the state and the map shared by both scenes.

    The anchor, the zoom and the terminal size are the same in both
    scenes, so only the work inside a frame differs.

    Args:
        cfg: The configuration of the program.

    Returns:
        The state and the map of one scene.
    """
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
    return state, map_


def print_samples(samples: list[float], prefix: str = "") -> None:
    """Print the mean, the median and the p95 of the frame times.

    Args:
        samples: The frame times, in milliseconds.
        prefix: A label in front of every statistic.  The render-only
            scene passes an empty string, so its labels stay unchanged.
    """
    p95 = statistics.quantiles(samples, n=20, method="inclusive")[18]
    print(f"{prefix}mean   : {statistics.mean(samples):.2f} ms")
    print(f"{prefix}median : {statistics.median(samples):.2f} ms")
    print(f"{prefix}p95    : {p95:.2f} ms")


def benchmark_render(cfg: Config) -> list[float]:
    """Time the drawing of a fixed crowd of comets.

    Args:
        cfg: The configuration of the program.

    Returns:
        The times of the timed frames, in milliseconds.
    """
    state, map_ = make_scene(cfg)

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

    print(f"scene: {len(alive)} comets, {FRAMES} frames")
    return samples


def pipeline_rows(frame: int) -> list[SocketRow]:
    """Build the sockets of one poll of the pipeline scene.

    Every row has a distinct local port, and every address/pid pair has
    its own flow.  The byte counters grow with the frame, so each poll
    carries a delta and the flows stay above the spawn threshold.

    Args:
        frame: The index of the frame, zero for the warm-up frame.

    Returns:
        The 200 sockets of the poll.
    """
    rows: list[SocketRow] = []
    sent = frame * TX_STEP
    received = frame * RX_STEP
    index = 0
    for pid in PIPELINE_PIDS:
        for ip in PIPELINE_IPS:
            port = 50000 + index
            rows.append(
                SocketRow(
                    proto="tcp",
                    local=("10.0.0.2", port),
                    remote=(ip, 443),
                    state="ESTAB",
                    pid=pid,
                    process="bench",
                    bytes_sent=sent,
                    bytes_received=received,
                    key=f"tcp|10.0.0.2:{port}|{ip}:443|{pid}",
                )
            )
            index += 1
    return rows


def benchmark_pipeline(cfg: Config) -> list[float]:
    """Time a whole frame: sockets, flows, events, state and drawing.

    Args:
        cfg: The configuration of the program.

    Returns:
        The times of the timed frames, in milliseconds.
    """
    resolver = GeoResolver(cfg.city_db, cfg.asn_db, cfg.cache_dir, scatter=False)
    resolver.set_home(*ANCHOR)
    table = FlowTable(resolver, poll_ms=POLL_MS)

    state, map_ = make_scene(cfg)

    def step(frame: int, now: float) -> None:
        events = table.update(pipeline_rows(frame), now)
        for event in events:
            state.animator.handle_event(event, now)
        state.update(table.flows(), table.stats())
        _spawn_pulses(state, [], now)
        state.animator.prune(now)
        _render(map_, state, now, state.stats)

    # One warm-up frame fills the caches of the land, the coast, the
    # borders and the places, and gives the table its baseline counters.
    step(0, 0.0)

    flows = table.flows()
    alive = [comet for comet in state.animator.comets if not comet.expired(0.0)]
    assert len(flows) == COMETS, f"{len(flows)} flows, expected {COMETS}"
    assert alive, "no comet alive after the warm-up frame"
    print(f"pipeline scene: {len(flows)} flows, {FRAMES} frames")

    samples: list[float] = []
    for frame in range(1, FRAMES + 1):
        now = frame * POLL_SECONDS
        start = time.perf_counter()
        step(frame, now)
        samples.append((time.perf_counter() - start) * 1000.0)
    return samples


def main() -> None:
    """Build both scenes, time their frames and print the statistics."""
    cfg = replace(load_config([]), anchor=ANCHOR, no_anchor=True)

    print_samples(benchmark_render(cfg))
    print_samples(benchmark_pipeline(cfg), "pipeline ")


if __name__ == "__main__":
    main()
