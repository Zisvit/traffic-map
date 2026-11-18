# Rust Port Phase 2 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Replace the curses UI with a Rust `tmap-tui` crate: live map on ratatui, byte-identical `--snapshot`, a compatible CLI, and systemd units pointing at the Rust binaries.

**Architecture:** A new crate in the existing `rust/` workspace. Pure model/render modules (`state`, `mapview`, `render`, `panels`) are shared by two front ends: `snapshot.rs` (headless, deterministic) and `app.rs` (ratatui + crossterm). Python remains the snapshot oracle until acceptance.

**Tech Stack:** Rust 1.85, ratatui 0.30, crossterm 0.28, clap 4, serde_json; existing `tmap-core`, `tmap-geo`, `tmap-io`.

---

### Task 1: Crate skeleton and interfaces

**Files:**
- Modify: `rust/Cargo.toml`
- Create: `rust/tmap-tui/Cargo.toml`, `rust/tmap-tui/src/{lib,state,mapview,render,panels,input,app,snapshot,cli,main}.rs`

- [ ] Add `tmap-tui` to workspace members and declare dependencies.
- [ ] Define the public structs and function signatures listed in the design spec: `State`, `MapView`, `Frame`, `render`, `spawn_pulses`, `status_lines`, formatters, `run`, `snapshot`, CLI parser. Keep method bodies as `todo!()` for now.
- [ ] Verify `cd rust && cargo check -p tmap-tui` succeeds with the stubs.
- [ ] Commit as `feat(tui): add crate skeleton and interfaces`.

### Task 2: State and map model

**Files:** `rust/tmap-tui/src/state.rs`, `rust/tmap-tui/src/mapview.rs`

- [ ] Port `_State` from `ui.py` and `_Map` from `ui_map.py`: zoom presets, viewport clamping, coastline/border caches, filtering, directions, error text, anchor handling.
- [ ] Add unit tests derived from `tests/test_ui_viewport.py` and `tests/test_ui_map.py`.
- [ ] Verify `cargo test -p tmap-tui state`, `cargo test -p tmap-tui mapview`; commit as `feat(tui): port state and map model`.

### Task 3: Frame rendering and panels

**Files:** `rust/tmap-tui/src/render.rs`, `rust/tmap-tui/src/panels.rs`

- [ ] Port `_Frame`, `_render`, all overlays, `_in_cells`, `_text_rows`, `_colour_of` and `spawn_pulses`.
- [ ] Port `ui_panels.py`: rate/zoom/coords/packet formatters, status bar, top/help panels, segment join/cut.
- [ ] Add unit tests derived from `tests/test_ui_snapshot.py` and `tests/test_ui_map.py`.
- [ ] Verify `cargo test -p tmap-tui render`, `cargo test -p tmap-tui panels`; commit as `feat(tui): port frame rendering and panels`.

### Task 4: Headless snapshot and CLI

**Files:** `rust/tmap-tui/src/snapshot.rs`, `rust/tmap-tui/src/cli.rs`, `rust/tmap-tui/src/main.rs`

- [ ] Port the snapshot frame loop from `ui.py`: mock clock, FlowTable, animator, pulses, prune, render, write last frame.
- [ ] Implement the Python-compatible CLI (including `--version`, `--verbose`, `--frames`, `--ascii`) with clap; exit 0/2; logs to stderr only.
- [ ] Verify `cargo test -p tmap-tui` and a real snapshot run; commit as `feat(tui): add headless snapshot and CLI`.

### Task 5: Live TUI and input

**Files:** `rust/tmap-tui/src/app.rs`, `rust/tmap-tui/src/input.rs`

- [ ] Port `ui_input.py` key handling (quit, pause, zoom, pan, filter, help) and the collector loop from `ui.py`.
- [ ] Implement the ratatui draw loop: map lines, styled segments, overlays, status bar; alternate screen and raw mode via crossterm.
- [ ] Add tests for key handling and frame conversion; verify a non-interactive smoke test.
- [ ] Verify `cargo test -p tmap-tui`; commit as `feat(tui): add live ratatui application`.

### Task 6: Snapshot parity, systemd units, docs

**Files:** `scripts/parity_snapshot.py`, `trafficmap.service`, `trafficmap-dump.service`, `Makefile`, `README.md`

- [ ] Extend parity harness to compare Python and Rust snapshot text for `mock.jsonl` and `low_traffic.jsonl` at 30 frames.
- [ ] Point both systemd units at the Rust release binaries; keep the TTY caveat and document that `cargo build --release` is required on the host.
- [ ] Add `make rust-snapshot-parity`; update README.
- [ ] Run full acceptance: `make check`, `make rust-test`, `make rust-parity`, `make rust-snapshot-parity`; commit as `test: add snapshot parity and switch units to Rust`.

---

## Self-review

- Spec coverage: Tasks 2–5 cover the model/render/front ends, Task 6 covers all four acceptance criteria.
- Placeholder scan: no TBD/TODO; each task has files, verification and a commit message.
- Type consistency: `State`, `MapView`, `Frame` are defined in Task 1 and reused unchanged.
