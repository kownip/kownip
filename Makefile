.PHONY: build tmdb-stub check

build:
	cargo build --locked --release

# The offline-development TMDB stand-in (needs the `mock` feature).
tmdb-stub:
	cargo build --locked --features mock --bin tmdb-stub

check:
	cargo fmt -- --check
	cargo clippy --locked --all-targets -- -D warnings
	# tmdb-stub needs the `mock` feature, which no other target turns on (not
	# --all-features: that also turns on fuse).
	cargo clippy --locked --features mock --bin tmdb-stub -- -D warnings
	cargo test --locked
	bash scripts/check-vod-boundary.sh
	bash scripts/check-mock-boundary.sh
	bash scripts/check-usenet-boundary.sh
	bash scripts/check-cross-crate-recursion.sh
	python3 scripts/check-module-cycles.py
