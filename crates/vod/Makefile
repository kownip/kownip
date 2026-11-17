.PHONY: rust-build rust-check

HERE := $(abspath $(dir $(lastword $(MAKEFILE_LIST))))
RUST_TEST_CORPUS := $(HERE)/tests/corpus/files

rust-build:
	cargo build --locked --release -p vod-cli

# Keep the pinned corpus and Go oracle explicit prerequisites of this local
# parity-oriented Rust gate. Nothing in this target generates fixture bytes.
rust-check:
	@command -v go >/dev/null || { echo "rust-check requires Go for the compatibility oracle" >&2; exit 1; }
	@make -C tests corpus-verify
	VOD_REQUIRE_GO_ORACLE=1 VOD_TEST_CORPUS="$(RUST_TEST_CORPUS)" cargo fmt --all -- --check
	VOD_REQUIRE_GO_ORACLE=1 VOD_TEST_CORPUS="$(RUST_TEST_CORPUS)" cargo clippy --locked --workspace --all-targets -- -D warnings
	VOD_REQUIRE_GO_ORACLE=1 VOD_TEST_CORPUS="$(RUST_TEST_CORPUS)" cargo test --locked --workspace
