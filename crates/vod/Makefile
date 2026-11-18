.PHONY: rust-build rust-check

HERE := $(abspath $(dir $(lastword $(MAKEFILE_LIST))))
RUST_TEST_CORPUS := $(HERE)/tests/corpus/files

rust-build:
	cargo build --locked --release

# The Rust gate. The pinned corpus is an explicit prerequisite; nothing in this
# target generates fixture bytes.
rust-check:
	@make -C tests corpus-verify
	VOD_TEST_CORPUS="$(RUST_TEST_CORPUS)" cargo fmt --all -- --check
	VOD_TEST_CORPUS="$(RUST_TEST_CORPUS)" cargo clippy --locked --all-targets -- -D warnings
	VOD_TEST_CORPUS="$(RUST_TEST_CORPUS)" cargo test --locked
