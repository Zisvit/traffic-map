# Comet Gradient Restoration Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Make comets spawn at ordinary traffic rates and give them a visible green gradient tail again.

**Architecture:** The change is limited to three constants in `trafficmap.anim` and their tests. `MIN_SPAWN_RATE` falls from 32 KiB/s to 4 KiB/s; `TRAIL_LENGTH` is derived from `PATH_SAMPLES` (160 / 4 = 40 points) so the tail covers a quarter of the great circle. The renderer, the flow events, the colours and the geolocation stay untouched.

**Tech Stack:** Python 3.11+, pytest, existing `trafficmap.anim` / `trafficmap.ui` helpers.

---

### Task 1: Lower the comet spawn threshold

**Files:**
- Modify: `src/trafficmap/anim.py:138-143` (constant and its comment)
- Test: `tests/test_anim.py:229-270` (rate threshold tests)

- [ ] **Step 1: Write the failing test**

Add after `test_an_update_below_the_rate_threshold_does_not_spawn` in `tests/test_anim.py`:

```python
def test_an_update_at_five_kibibytes_spawns():
    """An ordinary flow is worth a comet now."""
    a = Animator()
    a.anchor = ANCHOR
    a.handle_event(
        Updated(flow=flow(tx_rate=5 * 1024, rx_rate=0.0), dtx=5 * 1024, drx=0),
        now=0.0,
    )
    assert len(a.comets) == 1
```

Replace the old threshold assertion with:

```python
def test_the_rate_threshold_is_four_kibibytes():
    assert MIN_SPAWN_RATE == 4 * 1024
```

- [ ] **Step 2: Run the tests to see them fail**

Run: `.venv/bin/pytest tests/test_anim.py -k "five_kibibytes or threshold_is_four" -v`
Expected: FAIL — `assert len(a.comets) == 1` gives 0, and `MIN_SPAWN_RATE` is still `32 * 1024`.

- [ ] **Step 3: Change the constant**

In `src/trafficmap/anim.py` replace:

```python
#: Rate a flow must exceed before a comet is spawned for it, in bytes
#: per second: 32 KiB/s.
MIN_SPAWN_RATE = 32 * 1024
```

with:

```python
#: Rate a flow must exceed before a comet is spawned for it, in bytes
#: per second: 4 KiB/s.  An ordinary connection is worth a comet; the
#: cooldown and the limit on live comets keep the map calm.
MIN_SPAWN_RATE = 4 * 1024
```

- [ ] **Step 4: Run the tests to see them pass**

Run: `.venv/bin/pytest tests/test_anim.py -v`
Expected: PASS (all tests in the file).

- [ ] **Step 5: Commit**

```bash
git add src/trafficmap/anim.py tests/test_anim.py
git commit -m "fix(anim): spawn comets at four kibibytes per second"
```

---

### Task 2: Lengthen the tail to a quarter of the route

**Files:**
- Modify: `src/trafficmap/anim.py:158-178` (move `PATH_SAMPLES` above `TRAIL_LENGTH`, derive the tail)
- Test: `tests/test_anim.py:132-143, 417-420` (trail growth and default length)
- Test: `tests/test_ui_map.py:867-885` (visible gradient on the canvas)

- [ ] **Step 1: Write the failing tests**

In `tests/test_anim.py` add `PATH_SAMPLES` to the import list from `trafficmap.anim`, then replace `test_the_trail_grows_with_time` and `test_the_default_limit_is_two_hundred_comets` with:

```python
def test_the_trail_grows_with_time():
    c = Comet(great_circle((0, 0), (0, 90), 20), born=0.0, ttl=1.0)
    assert len(c.trail(0.0, length=12)) == 1
    assert len(c.trail(0.5, length=12)) == 10
    assert len(c.trail(1.0, length=12)) == 12


def test_the_default_trail_is_a_quarter_of_the_path():
    c = Comet(great_circle((0, 0), (0, 90), PATH_SAMPLES), born=0.0, ttl=1.0)
    assert TRAIL_LENGTH == PATH_SAMPLES // 4
    assert len(c.trail(1.0)) == TRAIL_LENGTH == 40
```

In `tests/test_ui_map.py` add after `test_the_filter_hides_the_comets_of_the_other_processes`:

```python
def test_a_comet_has_a_visible_gradient_tail():
    """The tail covers a quarter of the route, not a single cell."""
    animator = Animator()
    animator.anchor = ANCHOR
    path = great_circle(
        (ANCHOR.lat, ANCHOR.lon),
        (FAR_PEER.lat, FAR_PEER.lon),
        animator.trail_length * 4,
    )
    animator.spawn("out", path, now=0.0)
    map_ = make_map(ANCHOR, 1)
    canvas = Canvas(map_.canvas.width, map_.canvas.height)
    animator.draw(canvas, map_.viewport(), 0.6)

    styles = styles_on(canvas)
    assert {
        STYLE_TRAIL_DIM,
        STYLE_TRAIL_MID,
        STYLE_TRAIL_BRIGHT,
        STYLE_COMET_HEAD,
    } <= styles
    trail_cells = sum(
        1
        for row in canvas.cell_styles()
        for style in row
        if style in (STYLE_TRAIL_DIM, STYLE_TRAIL_MID, STYLE_TRAIL_BRIGHT)
    )
    assert trail_cells >= 8
```

- [ ] **Step 2: Run the tests to see them fail**

Run: `.venv/bin/pytest tests/test_anim.py tests/test_ui_map.py -k "default_trail_is_a_quarter or visible_gradient_tail" -v`
Expected: FAIL — default trail is 12, not 40, and the canvas has fewer than 8 tail cells.

- [ ] **Step 3: Derive the tail from the path length**

In `src/trafficmap/anim.py` replace the block that starts with `#: Number of points of the tail of a comet.` and ends with `PATH_SAMPLES = 160` with:

```python
#: Number of samples of the great circle a comet flies along.
#:
#: The samples are the points the head of the comet walks through, so
#: there must be enough of them for the head to move about one dot per
#: frame: a coarse path makes the comet hop over the map instead of
#: sliding over it.
PATH_SAMPLES = 160

#: Number of points of the tail of a comet.  A quarter of the route is
#: long enough to read as a gradient on the world map; twelve points
#: out of 160 were only one or two cells.
TRAIL_LENGTH = PATH_SAMPLES // 4
```

- [ ] **Step 4: Run the tests to see them pass**

Run: `.venv/bin/pytest tests/test_anim.py tests/test_ui_map.py -v`
Expected: PASS (both files).

- [ ] **Step 5: Commit**

```bash
git add src/trafficmap/anim.py tests/test_anim.py tests/test_ui_map.py
git commit -m "fix(anim): draw a tail of forty points, a quarter of the route"
```

---

### Task 3: Update the documentation

**Files:**
- Modify: `docs/superpowers/specs/2026-10-21-traffic-map-design.md:338-345`
- Modify: `docs/superpowers/plans/2026-10-21-traffic-map.md:499-504`

- [ ] **Step 1: Update the design spec**

In `docs/superpowers/specs/2026-10-21-traffic-map-design.md` replace:

```markdown
- Спавн: `Opened` → 1 комета; `Updated` → комета, если `rate > 32 КБ/с`, не чаще
```

with:

```markdown
- Спавн: `Opened` → 1 комета; `Updated` → комета, если `rate > 4 КБ/с`, не чаще
```

In the same bullet list, after the `PATH_SAMPLES = 160` bullet, add:

```markdown
- Хвост: `TRAIL_LENGTH = PATH_SAMPLES // 4` = 40 точек, то есть четверть дуги:
  градиент из трёх оттенков виден на карте мира, а не только голова.
```

- [ ] **Step 2: Update the archived plan**

In `docs/superpowers/plans/2026-10-21-traffic-map.md` replace the occurrence of
`rate > 32 КБ/с` with `rate > 4 КБ/с` and `12 точек назад` with
`40 точек назад (четверть дуги)`.

- [ ] **Step 3: Verify the documentation**

Run: `grep -rn "32 КБ/с\|TRAIL_LENGTH == 12" docs README.md`
Expected: no output.

- [ ] **Step 4: Commit**

```bash
git add docs/superpowers/specs/2026-10-21-traffic-map-design.md docs/superpowers/plans/2026-10-21-traffic-map.md
git commit -m "docs: describe the four-kibibyte threshold and long comet tail"
```

---

### Task 4: Full verification

**Files:** none (checks only)

- [ ] **Step 1: Lint and type sanity**

Run: `make lint`
Expected: `compileall` reports no syntax errors.

- [ ] **Step 2: Run the whole suite**

Run: `make test`
Expected: all tests pass (the previous baseline was `547 passed, 1 skipped`; the new tests add three).

- [ ] **Step 3: Check the rendered snapshot**

Run: `.venv/bin/python -m trafficmap --mock tests/fixtures/mock.jsonl --snapshot /tmp/tmap_after.txt --frames 2 --anchor '52.37,4.90' --ascii`
Expected: exit 0, and `grep -c -- '-' /tmp/tmap_after.txt` is greater than the old value of 1.
