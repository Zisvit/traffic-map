BIN := rust/target/release/tmap
DUMP := rust/target/release/tmap-dump

build:
	cd rust && cargo build --release --workspace

test:
	cd rust && cargo test --workspace

lint:
	cd rust && cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings

check: lint test

assets:
	bash scripts/fetch_assets.sh

run: build
	$(BIN)

snapshot: build
	$(BIN) --mock rust/testdata/mock.jsonl --snapshot /tmp/tmap.txt --frames 30

parity:
	cd rust && cargo test -p tmap-dump -p tmap-tui --test parity

bench:
	cd rust && cargo run --release -p tmap-bench

# Aliases kept for the commands used during the port.
rust-build: build
rust-test: test
rust-parity: parity
rust-snapshot-parity: parity

install: build
	install -m 0755 $(BIN) /usr/local/bin/tmap
	install -m 0755 $(DUMP) /usr/local/bin/tmap-dump

.PHONY: build test lint check assets run snapshot parity bench rust-build rust-test rust-parity rust-snapshot-parity install
