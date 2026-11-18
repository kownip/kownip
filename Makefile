.PHONY: build check

build:
	cargo build --locked --release

check:
	cargo fmt -- --check
	cargo clippy --locked --all-targets -- -D warnings
	cargo test --locked
	bash scripts/check-vod-boundary.sh
