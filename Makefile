.PHONY: run build test clean

# Usage: make run ARGS="~/Downloads ~/Documents"
# Output defaults to duplicates.json (override with ARGS="--output /path/out.json ...")
ARGS ?=

run: build
	./target/release/duplicates $(ARGS)

build:
	cargo build --release

test:
	cargo test

clean:
	cargo clean
