# UI Cleanup and Hardening Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Protect the comet animation with a low-traffic regression test, split the 2741-line `ui.py` into focused modules without changing behavior, document the Braille max-style rule, add a headless systemd unit, and add a frame-time benchmark.

**Architecture:** Pure extraction: each new module receives an exact list of existing symbols copied verbatim from `src/trafficmap/ui.py`; `ui.py` keeps `_State`, the frame loop, `run`, `snapshot`, and re-exports every name imported by tests and `__main__.py`. Shared constants move to `ui_const.py`, palette/colours/glyphs/curses painting to `ui_style.py`. Because annotations in this project are postponed (`from __future__ import annotations`), modules may refer to `_State` and `_Map` in type hints without importing `ui.py`, so no runtime cycle is introduced.

**Tech Stack:** Python 3.11+, pytest, curses, systemd unit files, `statistics` for the benchmark.

---

### Task 1: Low-traffic comet regression test

**Files:**
- Create: `tests/fixtures/low_traffic.jsonl`
- Test: `tests/test_ui_snapshot.py`

- [ ] **Step 1: Add the fixture**

Create `tests/fixtures/low_traffic.jsonl` with five ticks at `t = 0.0 … 4.0`. Each tick has two `ESTAB` TCP sockets of local host `10.0.0.2`: one to `142.250.185.78:443` (process `chromium`) with `tx` growing by 2000 and `rx` by 9000 per tick, and one to `104.16.24.84:443` (process `curl`, `pid` 100) with `tx` growing by 8000 and `rx` by 1000 per tick. Both rates are below the old 32 KiB/s threshold and above the new 4 KiB/s threshold. Use the same JSON shape as `tests/fixtures/mock.jsonl`.

- [ ] **Step 2: Write the failing test**

Add to `tests/test_ui_snapshot.py` (next to the other snapshot tests):

```python
def test_low_traffic_still_draws_comets(tmp_path):
    """Ordinary traffic must spawn comets with a visible tail."""
    fixture = Path(__file__).parent / "fixtures" / "low_traffic.jsonl"
    out = snapshot_path(tmp_path, "low_traffic.txt")
    code = main(
        [
            "--mock", str(fixture),
            "--snapshot", str(out),
            "--frames", "4",
            "--anchor", "52.37,4.90",
            "--ascii",
        ]
    )
    assert code == 0
    text = out.read_text(encoding="utf-8")
    assert "+" in text, "no comet head on the map"
    assert "-" in text, "no comet tail on the map"
```

- [ ] **Step 3: Prove the test guards the threshold**

Run: `.venv/bin/pytest tests/test_ui_snapshot.py::test_low_traffic_still_draws_comets -v`
Expected: PASS at HEAD. Then, without committing, temporarily set `MIN_SPAWN_RATE = 32 * 1024` in `src/trafficmap/anim.py`, re-run the same test, confirm it FAILS (no `+`/`-`), and restore the file with `git checkout -- src/trafficmap/anim.py`.

- [ ] **Step 4: Run the suite and commit**

Run: `make test` → all pass. Commit:

```bash
git add tests/fixtures/low_traffic.jsonl tests/test_ui_snapshot.py
git commit -m "test: guard comet spawning at ordinary traffic rates"
```

---

### Task 2: Extract `ui_const.py`

**Files:**
- Create: `src/trafficmap/ui_const.py`
- Modify: `src/trafficmap/ui.py`

- [ ] **Step 1: Move the constants verbatim**

Copy these module-level constants from `src/trafficmap/ui.py` into the new `src/trafficmap/ui_const.py` with their existing docstrings/comments, in this order: `MIN_COLS`, `MIN_ROWS`, `SNAPSHOT_COLS`, `SNAPSHOT_ROWS`, `STATUS_ROWS`, `TOP_PANEL_ROWS`, `TOP_PANEL_COLUMNS`, `HELP_PANEL_COLUMNS`, `HELP_LINES`, `BORDERS_NAME`, `COUNTRIES_NAME`, `CITIES_NAME`, `BORDER_MIN_ZOOM`, `MIN_ZOOM`, `MAX_ZOOM`, `ZOOM_PRESETS`, `ZOOM_STEP`, `PAN_FRACTION`, `WORLD_SPAN`, `_EDGE_ARROWS`, `RETRY_FIRST`, `RETRY_STEP`, `RETRY_MAX`, `PACKET_RATE_TTL`. `COUNTRY_MIN_ZOOM` is **not** moved: it is imported from `trafficmap.places` and must stay there. Add `from __future__ import annotations` at the top. Do not rename or change any value.

- [ ] **Step 2: Re-export from `ui.py`**

Delete the moved definitions from `ui.py` and add immediately after its existing imports:

```python
from trafficmap.ui_const import (
    _EDGE_ARROWS,
    BORDER_MIN_ZOOM,
    BORDERS_NAME,
    CITIES_NAME,
    COUNTRIES_NAME,
    HELP_LINES,
    HELP_PANEL_COLUMNS,
    MAX_ZOOM,
    MIN_COLS,
    MIN_ROWS,
    MIN_ZOOM,
    PACKET_RATE_TTL,
    PAN_FRACTION,
    RETRY_FIRST,
    RETRY_MAX,
    RETRY_STEP,
    SNAPSHOT_COLS,
    SNAPSHOT_ROWS,
    STATUS_ROWS,
    TOP_PANEL_COLUMNS,
    TOP_PANEL_ROWS,
    WORLD_SPAN,
    ZOOM_PRESETS,
    ZOOM_STEP,
)
```

- [ ] **Step 3: Verify and commit**

Run `make lint && make test`; both must pass with no test edits. Commit with `refactor(ui): move shared constants to ui_const`.

---

### Task 3: Extract `ui_style.py`

**Files:**
- Create: `src/trafficmap/ui_style.py`
- Modify: `src/trafficmap/ui.py`

- [ ] **Step 1: Move the colour and glyph layer verbatim**

Move from `ui.py` into `ui_style.py`: the `_Colour` dataclass, `_PALETTE`, the `_C_*` colour indexes (`_C_DEFAULT`, `_C_LAND`, `_C_ANCHOR`, `_C_PEER`, `_C_OUT`, `_C_IN`, `_C_WARNING`, `_C_PANEL`, `_C_LABEL`, `_C_PULSE`, `_C_BORDER`, `_C_CITY`), `_OUT_BY_STYLE`, `_IN_BY_STYLE`, `_PLAIN_BY_STYLE`, `_ASCII_GLYPHS`, `_ASCII_UNKNOWN`, `_BORDER_GLYPHS`, `_BORDER_ASCII`, and the functions `_init_colours`, `_attr`, `_paint`, `_addstr`. Keep the bodies byte-for-byte; only add the imports they need (`curses`, `dataclasses.dataclass`, style constants from `trafficmap.anim`).

- [ ] **Step 2: Re-export from `ui.py`**

Delete the moved definitions/functions from `ui.py` and add to its import block:

```python
from trafficmap.ui_style import (
    _ASCII_GLYPHS,
    _ASCII_UNKNOWN,
    _BORDER_ASCII,
    _BORDER_GLYPHS,
    _C_ANCHOR,
    _C_BORDER,
    _C_CITY,
    _C_DEFAULT,
    _C_IN,
    _C_LABEL,
    _C_LAND,
    _C_OUT,
    _C_PANEL,
    _C_PEER,
    _C_PULSE,
    _C_WARNING,
    _IN_BY_STYLE,
    _OUT_BY_STYLE,
    _PALETTE,
    _PLAIN_BY_STYLE,
    _Colour,
    _addstr,
    _attr,
    _init_colours,
    _paint,
)
```

- [ ] **Step 3: Verify and commit**

Run `make lint && make test`; all pass. Commit with `refactor(ui): move palette and painting to ui_style`.

---

### Task 4: Extract `ui_map.py`

**Files:**
- Create: `src/trafficmap/ui_map.py`
- Modify: `src/trafficmap/ui.py`

- [ ] **Step 1: Move the map model verbatim**

Move the class `_Map` and the helpers `_load_places`, `_normalize_lon`, `_clamp_lat`, `_shows_the_whole_world`, `_sample_mask` from `ui.py` into `ui_map.py`. Copy their bodies unchanged; add the imports they currently rely on (`Callable`, `Path`, `GeoJSON` loaders from `trafficmap.worldmap` and `trafficmap.places`, `Viewport` from `trafficmap.projection`, `Canvas` from `trafficmap.braille`, `log`, and the constants from `trafficmap.ui_const`). Use `from __future__ import annotations`.

- [ ] **Step 2: Re-export from `ui.py`**

Delete the moved code from `ui.py` and add to its import block:

```python
from trafficmap.ui_map import (
    _Map,
    _clamp_lat,
    _load_places,
    _normalize_lon,
    _sample_mask,
    _shows_the_whole_world,
)
```

The helpers are still used by `_edge_cell` in `ui.py` until Task 6 moves rendering; all other modules keep referring to `_Map` through the `ui.py` façade.

- [ ] **Step 3: Verify and commit**

Run `make lint && make test`; all pass. Commit with `refactor(ui): move the map model to ui_map`.

---

### Task 5: Extract `ui_panels.py`

**Files:**
- Create: `src/trafficmap/ui_panels.py`
- Modify: `src/trafficmap/ui.py`

- [ ] **Step 1: Move panel and formatting code verbatim**

Move `_empty_stats`, `_label_of`, `_filtered_stats`, `_format_rate`, `_format_zoom`, `_format_coords`, `_format_packets`, `_top_panel`, `_help_panel`, `_panel_lines`, `_status_lines`, `_join`, `_length`, `_cut` from `ui.py` into `ui_panels.py`. Add needed imports: `Stats`/`Flow`, colours from `trafficmap.ui_style`, constants from `trafficmap.ui_const`. Keep every body unchanged.

- [ ] **Step 2: Re-export from `ui.py`**

Delete the moved functions from `ui.py`; add:

```python
from trafficmap.ui_panels import (
    _cut,
    _empty_stats,
    _filtered_stats,
    _format_coords,
    _format_packets,
    _format_rate,
    _format_zoom,
    _help_panel,
    _join,
    _label_of,
    _length,
    _panel_lines,
    _status_lines,
    _top_panel,
)
```

- [ ] **Step 3: Verify and commit**

Run `make lint && make test`; all pass. Commit with `refactor(ui): move panels and formatters to ui_panels`.

---

### Task 6: Extract `ui_render.py`

**Files:**
- Create: `src/trafficmap/ui_render.py`
- Modify: `src/trafficmap/ui.py`

- [ ] **Step 1: Move rendering code verbatim**

Move `_Frame`, `_scratch_canvas`, `_in_cells`, `_colour_of`, `_text_rows`, `_render`, `_border_overlays`, `_anchor_overlays`, `_edge_markers`, `_edge_cell`, `_place_overlays`, `_blocked_cells` from `ui.py` into `ui_render.py`. Add imports: `dataclasses.dataclass`, `Canvas`, `project`, place helpers, colours/glyphs from `trafficmap.ui_style`, constants from `trafficmap.ui_const`. Keep bodies unchanged and annotate `_State`/`_Map` only in strings (postponed annotations).

- [ ] **Step 2: Re-export from `ui.py`**

Delete moved code; add:

```python
from trafficmap.ui_render import (
    _Frame,
    _anchor_overlays,
    _blocked_cells,
    _border_overlays,
    _colour_of,
    _edge_cell,
    _edge_markers,
    _in_cells,
    _place_overlays,
    _render,
    _scratch_canvas,
    _text_rows,
)
```

Note: `_paint` actually lives in `ui_style.py` (Task 3); do not import it here — keep the single re-export from `ui_style`.

- [ ] **Step 3: Verify and commit**

Run `make lint && make test`; all pass. Commit with `refactor(ui): move rendering to ui_render`.

---

### Task 7: Extract `ui_collect.py`

**Files:**
- Create: `src/trafficmap/ui_collect.py`
- Modify: `src/trafficmap/ui.py`

- [ ] **Step 1: Move collector plumbing verbatim**

Move `_is_root`, `_clock_of`, `_ProcessLookup`, `_FallbackCollector`, `make_collector`, `_Sample`, `_CollectorThread`, `_drain_bursts`, `_error_text` from `ui.py` into `ui_collect.py`. Add imports: `queue`, `threading`, `time`, `Callable`, `Config`, the three collectors, `Burst`, `log`, `RETRY_*` from `trafficmap.ui_const`, `PACKET_RATE_TTL`. Keep bodies unchanged.

- [ ] **Step 2: Re-export from `ui.py`**

Delete moved code; add:

```python
from trafficmap.ui_collect import (
    _CollectorThread,
    _FallbackCollector,
    _ProcessLookup,
    _Sample,
    _clock_of,
    _drain_bursts,
    _error_text,
    _is_root,
    make_collector,
)
```

Keep `RETRY_FIRST`/`RETRY_MAX` re-exported from `ui_const` (Task 2) — tests import them from `ui.py`.

- [ ] **Step 3: Verify and commit**

Run `make lint && make test`; all pass. Commit with `refactor(ui): move collector plumbing to ui_collect`.

---

### Task 8: Extract `ui_input.py`

**Files:**
- Create: `src/trafficmap/ui_input.py`
- Modify: `src/trafficmap/ui.py`

- [ ] **Step 1: Move input helpers verbatim**

Move `_handle_key`, `_read_filter`, `_zoom_with_mouse` from `ui.py` into `ui_input.py`. Add imports: `curses`, `_addstr` from `trafficmap.ui_style`, `MIN_ZOOM`/`MAX_ZOOM`/`PAN_FRACTION` from `trafficmap.ui_const`. Keep bodies unchanged; `_State` and `_Map` are annotations only.

- [ ] **Step 2: Re-export from `ui.py`**

Delete moved functions; add `from trafficmap.ui_input import _handle_key, _read_filter, _zoom_with_mouse` to the import block.

- [ ] **Step 3: Verify, commit, and check the size of the façade**

Run `make lint && make test`; all pass. Run `wc -l src/trafficmap/ui.py src/trafficmap/ui_*.py` and record the numbers in the commit message body. Commit with `refactor(ui): move input handling to ui_input`.

---

### Task 9: Document the Braille max-style rule

**Files:**
- Modify: `README.md`
- Modify: `docs/superpowers/specs/2026-10-21-traffic-map-design.md`

- [ ] **Step 1: Add the explanation**

In `README.md`, after the paragraph that lists the Braille glyphs and colours, add a subsection:

```markdown
### Почему градиент виден поверх суши

Пиксели Braille собираются в ячейки по 2×4 точки. У ячейки один цвет,
и он равен **максимальному** стилю среди её точек: свежий яркий хвост
кометы перекрывает и старый тусклый след, и берег под ним. Поэтому
градиент из трёх зелёных оттенков читается как единая линия, а не рвётся
на стыке ячеек:

    точки ячейки:  · ·      стили:  0 2
                   · ·              0 5   →  стиль ячейки = 5 (яркий)

Стиль 1 (берег) всегда младше стилей 2–6, поэтому карта остаётся фоном.
```

In `docs/superpowers/specs/2026-10-21-traffic-map-design.md`, add an identical short note to the Braille rendering section, and fix the stale line `след — 12 предыдущих точек с затуханием` to `след — TRAIL_LENGTH предыдущих точек с затуханием`.

- [ ] **Step 2: Verify and commit**

Run `grep -n "максимальному" README.md docs/superpowers/specs/2026-10-21-traffic-map-design.md` → both found. Commit with `docs: explain the Braille max-style rule`.

---

### Task 10: Add the headless systemd unit

**Files:**
- Create: `trafficmap-dump.service`

- [ ] **Step 1: Write the unit**

Create `trafficmap-dump.service` with this exact content:

```ini
# Юнит systemd для headless-дампа карты трафика.
#
# В отличие от trafficmap.service, TTY не нужен: программа пишет поток
# событий в JSONL, а не рисует карту в curses.

[Unit]
Description=Traffic map JSONL dump
Documentation=file:///opt/traffic-map/README.md
After=network-online.target
Wants=network-online.target

[Service]
Type=simple
User=root
WorkingDirectory=/opt/traffic-map
ExecStart=/opt/traffic-map/.venv/bin/tmap --dump /var/log/trafficmap.jsonl
Restart=on-failure
RestartSec=5
StandardOutput=journal
StandardError=journal

[Install]
WantedBy=multi-user.target
```

- [ ] **Step 2: Verify**

Run `systemd-analyze verify trafficmap-dump.service` if the command exists; otherwise state that the check is unavailable and verify by reading the file.

- [ ] **Step 3: Commit**

Commit with `feat: add a headless dump systemd unit`.

---

### Task 11: Add the frame-time benchmark

**Files:**
- Create: `scripts/benchmark.py`
- Create: `docs/performance.md`

- [ ] **Step 1: Write the benchmark**

Create `scripts/benchmark.py` that:
1. Builds a `Config` with the real assets and `--anchor 56.8587,35.9176` semantics (set `cfg.anchor` directly).
2. Creates a `_State` and a `_Map` at `SNAPSHOT_COLS × SNAPSHOT_ROWS`, sets `map_.zoom = ZOOM_PRESETS[3]` — that preset is the ×12 zoom; key `12` does not exist.
3. Spawns 200 comets along 200 distinct great-circle routes from the anchor to fixed remote points, with `now=0.0` and staggered birth times so they are all alive at `now=0.6`.
4. Calls `_render(map_, state, 0.6, state.stats)` 300 times and records `time.perf_counter()` deltas.
5. Prints `mean`, `median`, and `p95` in milliseconds with two decimals.

Use the public helpers from `trafficmap.anim`, `trafficmap.ui`, `trafficmap.projection`, and `statistics`. Do not start a terminal or capture packets.

- [ ] **Step 2: Run it and write the report**

Run `.venv/bin/python scripts/benchmark.py`. Create `docs/performance.md` with the exact command, the environment (Python version, terminal size used), the three measured numbers, and a one-paragraph interpretation. If any frame exceeds 100 ms p95, add a short note naming the likely hotspot and leave optimization for a separate task; do not optimize speculatively.

- [ ] **Step 3: Verify and commit**

Run `make lint && make test` (the new script is compiled by `make lint`; tests unaffected). Commit with `perf: add a frame-time benchmark for crowded maps`.

---

### Task 12: Final verification

**Files:** none (checks only)

- [ ] **Step 1: Lint**

Run `make lint` → exit 0.

- [ ] **Step 2: Tests**

Run `make test` → all pass (expected `550 passed, 1 skipped`: 549 existing + the low-traffic test; a skipped OS check may vary).

- [ ] **Step 3: Snapshot smoke**

Run `.venv/bin/python -m trafficmap --mock tests/fixtures/mock.jsonl --snapshot /tmp/tmap_final.txt --frames 2 --anchor '52.37,4.90' --ascii` → exit 0, `grep -o -- '-' /tmp/tmap_final.txt | wc -l` ≥ 2.

- [ ] **Step 4: Structure check**

Run `wc -l src/trafficmap/ui.py src/trafficmap/ui_*.py` and confirm `ui.py` is under 1000 lines.

- [ ] **Step 5: Report**

Print `git log --oneline 9d495da..HEAD` and `git status --short --branch`; working tree must be clean.
