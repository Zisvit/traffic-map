# Rust Port Phase 1 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Port the deterministic core, GeoIP resolution, collectors' parsers and the headless dump of `tmap` to Rust, keeping the Python implementation as the behavioral oracle.

**Architecture:** A Cargo workspace `rust/` with four crates for phase 1: `tmap-core` (pure logic, no I/O), `tmap-geo` (MMDB resolver), `tmap-io` (collector parsers), `tmap-dump` (headless JSONL binary). Each crate is independently testable; parity against Python is enforced by golden fixtures.

**Tech Stack:** Rust 1.85, Cargo workspace, serde/serde_json, maxminddb, clap 4, thiserror, libc (SIGTERM).

---

### Task 1: Workspace and shared types

**Files:**
- Create: `rust/Cargo.toml`
- Create: `rust/tmap-core/Cargo.toml`
- Create: `rust/tmap-core/src/lib.rs`
- Create: `rust/tmap-core/src/types.rs`

- [ ] Create the workspace manifest with members `tmap-core`, `tmap-geo`, `tmap-io`, `tmap-dump` and a shared `[workspace.package]` (edition 2021, version 0.1.0).
- [ ] Define in `types.rs` the ported data model with serde derives where the Python dataclasses are serialized: `Geo`, `Flow`, `Stats`, `SocketRow`, `Viewport`, `Burst`, `Packet`, `Place`, `Label`, `Config` and the event enum `FlowEvent { Opened, Updated, Renamed, Closed }` with payload structs matching `flows.py` fields exactly.
- [ ] Re-export all public types from `lib.rs`; add unit tests for serde round-trip of `Geo` and `FlowEvent`.
- [ ] Verify with `cd rust && cargo test -p tmap-core`, commit as `feat(core): add workspace and shared types`.

### Task 2: Projection and great-circle math

**Files:**
- Create: `rust/tmap-core/src/projection.rs`
- Test: inline `#[cfg(test)]` module

- [ ] Port `Viewport`, `project`, `unproject`, `great_circle` and helpers from `src/trafficmap/projection.py` (277 lines). Preserve the antipodal-path handling and all argument validation as `Result`/`Option` rather than panics.
- [ ] Port the Python unit tests for projection into Rust tests, using tolerance `1e-9` for coordinates.
- [ ] Verify `cargo test -p tmap-core projection`, commit as `feat(core): port projection and great-circle math`.

### Task 3: Braille canvas and world map rasterization

**Files:**
- Create: `rust/tmap-core/src/braille.rs`
- Create: `rust/tmap-core/src/worldmap.rs`

- [ ] Port `Canvas` from `braille.py`: dot grid, max-style cell rule, ASCII mode, text output.
- [ ] Port `load_geojson`, `rasterize`, `coastline`, `border_cells`, `load_land` and the on-disk cache from `worldmap.py`. GeoJSON is parsed with `serde_json`.
- [ ] Add tests on `tests/fixtures/land_sample.geojson` and on synthetic masks.
- [ ] Verify `cargo test -p tmap-core braille -p tmap-core worldmap`, commit as `feat(core): port braille canvas and world map rasterization`.

### Task 4: Flow table and animator

**Files:**
- Create: `rust/tmap-core/src/flows.rs`
- Create: `rust/tmap-core/src/anim.rs`

- [ ] Port `FlowTable` from `flows.py`: `update`, `flows`, `stats`, smoothing, dominant port, totals, snapshot; preserve event ordering and the "failed poll changes nothing" contract.
- [ ] Port `Comet`, `Peer`, `Pulse`, `Animator` from `anim.py`: `spawn`, `handle_event`, `prune`, `expired`, pulse spawning.
- [ ] Port the relevant Python tests for flows and animation, including a 200-comet scene check.
- [ ] Verify `cargo test -p tmap-core flows -p tmap-core anim`, commit as `feat(core): port flow table and animator`.

### Task 5: Places and config types

**Files:**
- Create: `rust/tmap-core/src/places.rs`
- Create: `rust/tmap-core/src/config.rs`

- [ ] Port `load_countries`, `load_cities`, `layout_labels`, visibility/min-zoom rules and label placement from `places.py`.
- [ ] Port the `Config` dataclass field set and defaults from `config.py`; CLI/env/TOML loading stays in `tmap-dump` (Task 8).
- [ ] Verify `cargo test -p tmap-core`, commit as `feat(core): port places and config types`.

### Task 6: GeoIP resolver

**Files:**
- Create: `rust/tmap-geo/Cargo.toml`
- Create: `rust/tmap-geo/src/lib.rs`

- [ ] Port `is_local`, address normalization/spread and `GeoResolver` from `geo.py` using the `maxminddb` crate; port `asn_coords.py` anycast/nearest-place helpers.
- [ ] Keep public-IP lookup behind a `Result` that degrades gracefully when offline.
- [ ] Add tests that use only the existing local MMDB assets and pure helper functions (no network).
- [ ] Verify `cargo test -p tmap-geo`, commit as `feat(geo): port GeoIP resolver`.

### Task 7: Collector parsers

**Files:**
- Create: `rust/tmap-io/Cargo.toml`
- Create: `rust/tmap-io/src/ss.rs`
- Create: `rust/tmap-io/src/mock.rs`
- Create: `rust/tmap-io/src/pcap.rs`
- Create: `rust/tmap-io/src/lib.rs`

- [ ] Port `parse_sockets` and `_build`/`_split_addr`/`_read_process`/`_read_counters` from `collector_ss.py`.
- [ ] Port mock JSONL decoding from `collector_mock.py` and tshark line parsing from `collector_pcap.py`.
- [ ] Use the Python fixtures (`tests/fixtures/ss_tinup.txt`, `mock.jsonl`) as Rust test inputs and assert the same decoded rows.
- [ ] Verify `cargo test -p tmap-io`, commit as `feat(io): port collector parsers`.

### Task 8: Headless dump binary

**Files:**
- Create: `rust/tmap-dump/Cargo.toml`
- Create: `rust/tmap-dump/src/main.rs`
- Create: `rust/tmap-dump/src/cli.rs`
- Modify: `Makefile`

- [ ] Port CLI options (`--dump`, `--mock`, `--capture`, `--poll-ms`, `--city-db`, `--asn-db`, `--cache-dir`, `--anchor`, `--no-anchor`, `--verbose`) with clap; exit code 0/2 contract identical to Python.
- [ ] Port `dump_events`/`_records` and the polling loop with SIGTERM handling via `libc::signal`; write logs only to stderr.
- [ ] Add `rust-test` and `rust-parity` targets to `Makefile` without breaking existing targets.
- [ ] Verify `cargo test -p tmap-dump` and a real `SIGTERM` launch; commit as `feat(dump): add Rust headless dump binary`.

### Task 9: Parity harness and phase acceptance

**Files:**
- Create: `scripts/parity.py`
- Modify: `README.md`

- [ ] Generate golden outputs from Python: dump JSONL for `tests/fixtures/mock.jsonl` and a 200-comet scene snapshot.
- [ ] `scripts/parity.py` runs both implementations and compares: exact equality for all fields except floats, which use `1e-9` tolerance.
- [ ] Document the Rust workspace and the parity command in `README.md`.
- [ ] Run full acceptance: `make check`, `make rust-test`, `make rust-parity`; commit as `test: add Rust/Python parity harness`.

---

## Self-review

- Spec coverage: all five phase-1 criteria are met by Tasks 1–4, 6–9; SIGTERM and stderr by Task 8; parity by Task 9.
- Placeholder scan: no TBD/TODO; every task names exact files and verification commands.
- Type consistency: `Geo`, `Flow`, `FlowEvent`, `SocketRow`, `Viewport`, `Config` are defined once in Task 1 and reused by later tasks.
