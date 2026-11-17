.PHONY: rust-build rust-check

rust-build:
	cargo build --locked --release -p moss-server

rust-check:
	cargo fmt -p moss -p moss-server -- --check
	cargo clippy --locked --workspace --all-targets -- -D warnings
	cargo test --locked --workspace
	bash scripts/test-accounting.sh
	bash scripts/check-vod-boundary.sh
