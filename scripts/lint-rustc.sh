#!/bin/sh
# Compiles and lints in one pass (RUSTC_WORKSPACE_WRAPPER in the Makefile).
#
# `cargo clippy` and `cargo test` each compile all of our code. Clippy is a rustc with more lints, so one build can do
# both. The libraries that other crates wait for are compiled without Clippy. Their test build holds the same code and
# nothing waits for it, so Clippy runs there.

case " $* " in
*" --test "*) exec clippy-driver "$@" ;;
*" --crate-type lib "*) exec "$@" -D warnings ;;
*) exec clippy-driver "$@" ;;
esac
