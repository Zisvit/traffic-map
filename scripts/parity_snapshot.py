#!/usr/bin/env python3
"""Compare the plain-text snapshot of the Rust port with the Python oracle."""

from __future__ import annotations

import argparse
import os
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
PYTHON = ROOT / ".venv" / "bin" / "tmap"
RUST = ROOT / "rust" / "target" / "debug" / "tmap"
FIXTURES = (ROOT / "tests" / "fixtures" / "mock.jsonl", ROOT / "tests" / "fixtures" / "low_traffic.jsonl")


def _snapshot(program: Path, fixture: Path, out: Path, frames: int) -> None:
    command = [
        str(program),
        "--snapshot", str(out),
        "--mock", str(fixture),
        "--frames", str(frames),
        "--no-anchor",
        "--capture", "ss",
    ]
    result = subprocess.run(command, cwd=ROOT, capture_output=True, timeout=120)
    if result.returncode != 0:
        raise SystemExit(
            f"{program} exited with {result.returncode}: "
            f"{result.stderr.decode(errors='replace')}"
        )


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--frames", type=int, default=30)
    parser.add_argument("--fixtures", nargs="*", type=Path, default=list(FIXTURES))
    args = parser.parse_args()

    for program in (PYTHON, RUST):
        if not program.exists():
            raise SystemExit(f"missing program: {program}")

    tmp = Path(os.environ.get("TMPDIR", "/tmp"))
    failures = 0
    for fixture in args.fixtures:
        outputs = []
        for name, program in (("python", PYTHON), ("rust", RUST)):
            out = tmp / f"tmap-snapshot-{name}.txt"
            _snapshot(program, fixture, out, args.frames)
            outputs.append(out)
        expected = outputs[0].read_text(encoding="utf-8")
        actual = outputs[1].read_text(encoding="utf-8")
        if expected == actual:
            print(f"snapshot parity ok: {fixture.name} ({len(actual.splitlines())} lines)")
        else:
            failures += 1
            print(f"snapshot parity FAILED: {fixture.name}")
            expected_lines = expected.splitlines()
            actual_lines = actual.splitlines()
            for index in range(max(len(expected_lines), len(actual_lines))):
                want = expected_lines[index] if index < len(expected_lines) else "<missing>"
                got = actual_lines[index] if index < len(actual_lines) else "<missing>"
                if want != got:
                    print(f"  line {index + 1}:\n    python: {want!r}\n    rust:   {got!r}")
                    break
    return 1 if failures else 0


if __name__ == "__main__":
    raise SystemExit(main())
