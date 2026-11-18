#!/usr/bin/env python3
"""Compare the headless dump of the Rust port with the Python oracle.

Both programs are started on the same mock recording, left running for a
short while and stopped with SIGTERM.  The ``t`` field of a record is a
monotonic timestamp and is deliberately ignored: everything else must
match, with a small tolerance for floating-point coordinates.
"""

from __future__ import annotations

import argparse
import json
import math
import os
import signal
import subprocess
import sys
import time
from pathlib import Path
from typing import Any

ROOT = Path(__file__).resolve().parents[1]
MOCK = ROOT / "tests" / "fixtures" / "mock.jsonl"
PYTHON_DUMP = ROOT / ".venv" / "bin" / "tmap"
RUST_DUMP = ROOT / "rust" / "target" / "debug" / "tmap-dump"
TOLERANCE = 1e-9


def _run(command: list[str], output: Path, seconds: float) -> None:
    """Start a dump, let it write, then stop it like systemd would."""
    process = subprocess.Popen(
        command + ["--dump", str(output)],
        cwd=ROOT,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
    )
    time.sleep(seconds)
    process.send_signal(signal.SIGTERM)
    try:
        _, stderr = process.communicate(timeout=5)
    except subprocess.TimeoutExpired:
        process.kill()
        _, stderr = process.communicate()
    if process.returncode not in (0, -signal.SIGTERM):
        raise SystemExit(
            f"{command[0]} exited with {process.returncode}: "
            f"{stderr.decode(errors='replace')}"
        )


def _read(path: Path) -> list[dict[str, Any]]:
    """Read the JSONL records, dropping the time field."""
    records = []
    with path.open(encoding="utf-8") as handle:
        for line in handle:
            line = line.strip()
            if not line:
                continue
            record = json.loads(line)
            record.pop("t", None)
            records.append(record)
    return records


def _equal(a: Any, b: Any) -> bool:
    """Compare two JSON values, tolerating tiny float differences."""
    if isinstance(a, float) or isinstance(b, float):
        if a is None or b is None:
            return a == b
        return math.isclose(float(a), float(b), rel_tol=0.0, abs_tol=TOLERANCE)
    if isinstance(a, dict) and isinstance(b, dict):
        return a.keys() == b.keys() and all(_equal(a[k], b[k]) for k in a)
    if isinstance(a, list) and isinstance(b, list):
        return len(a) == len(b) and all(_equal(x, y) for x, y in zip(a, b))
    return a == b


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--seconds", type=float, default=1.5)
    parser.add_argument("--mock", type=Path, default=MOCK, help="recording to replay")
    args = parser.parse_args()

    for program in (PYTHON_DUMP, RUST_DUMP):
        if not program.exists():
            raise SystemExit(f"missing program: {program}")
    if not args.mock.exists():
        raise SystemExit(f"missing fixture: {args.mock}")

    common = ["--mock", str(args.mock), "--capture", "ss", "--poll-ms", "50", "--no-anchor"]
    outputs = [Path(os.environ.get("TMPDIR", "/tmp")) / f"tmap-parity-{name}.jsonl" for name in ("python", "rust")]
    _run([str(PYTHON_DUMP), *common], outputs[0], args.seconds)
    _run([str(RUST_DUMP), *common], outputs[1], args.seconds)

    expected, actual = _read(outputs[0]), _read(outputs[1])
    if not expected:
        raise SystemExit("the Python oracle wrote no records")
    if len(expected) != len(actual):
        print(f"record count differs: python={len(expected)} rust={len(actual)}")
        return 1
    for index, (want, got) in enumerate(zip(expected, actual)):
        if not _equal(want, got):
            print(f"record {index} differs:\n  python: {want}\n  rust:   {got}")
            return 1
    print(f"parity ok: {len(actual)} records match")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
