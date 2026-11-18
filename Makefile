PY := .venv/bin/python
PIP := .venv/bin/pip

venv:
	python3 -m venv .venv
	$(PIP) install -U pip
	$(PIP) install -e '.[dev]'

assets:
	$(PY) scripts/fetch_assets.py

test:
	.venv/bin/pytest

lint:
	$(PY) -m compileall -q src scripts

check: lint test

run:
	$(PY) -m trafficmap

snapshot:
	$(PY) -m trafficmap --mock tests/fixtures/mock.jsonl --snapshot /tmp/tmap.txt --frames 30

rust-build:
	cd rust && cargo build --workspace

rust-test:
	cd rust && cargo test --workspace

rust-parity: rust-build
	$(PY) scripts/parity.py

rust-snapshot-parity: rust-build
	$(PY) scripts/parity_snapshot.py

.PHONY: venv assets test lint check run snapshot rust-build rust-test rust-parity rust-snapshot-parity
