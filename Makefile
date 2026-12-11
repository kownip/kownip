.PHONY: build tmdb-stub check check-quick infinidysk-check vod-corpus vod-check

# vod's test media is not in git. Its tests skip or fail without this variable.
VOD_CORPUS := $(CURDIR)/crates/vod/tests/corpus/files

TARGET := $(or $(CARGO_TARGET_DIR),$(CURDIR)/target)

# The black-box vod suite, its own repository beside this one.
VOD_TEST ?= $(CURDIR)/../vod-test

# Makes a cargo build lint our code too, in the same pass.
LINT := RUSTC_WORKSPACE_WRAPPER="$(CURDIR)/scripts/lint-rustc.sh" CLIPPY_ARGS=-D__CLIPPY_HACKERY__warnings__CLIPPY_HACKERY__

build:
	cargo build --locked --release

# The offline-development TMDB stand-in (needs the `mock` feature).
tmdb-stub:
	cargo build --locked --features mock --bin tmdb-stub

# Copies vod's pinned test media from ~/.cache/kownip-vod.
vod-corpus:
	$(MAKE) -C crates/vod/tests corpus-restore editlist-restore

check: vod-corpus
	cargo fmt -- --check
	# Lints and builds everything once (scripts/lint-rustc.sh). `mock` is for
	# tmdb-stub (not --all-features: that also turns on fuse).
	$(LINT) cargo test --locked --features mock --all-targets --no-run
	VOD_TEST_CORPUS="$(VOD_CORPUS)" $(LINT) cargo test --locked --features mock --tests
	$(MAKE) infinidysk-check
	bash scripts/check-vod-boundary.sh
	bash scripts/check-mock-boundary.sh
	bash scripts/check-usenet-boundary.sh
	bash scripts/check-cross-crate-recursion.sh

# Our InfiniDysk fork, a workspace of its own (infinidysk/KOWNIP.md). Skipped when nothing in it changed since it last
# passed here. FORCE=1 runs it anyway.
infinidysk-check:
	@bash scripts/infinidysk-check.sh "$(TARGET)"

# The check while you work: only the packages with changes, and the ones that depend on them. `check` is still the gate.
# BASE=<commit> compares with another commit than main.
check-quick:
	@python3 scripts/check-quick.py

# The heavy vod gate: run it for a change under crates/vod, besides `check`.
# With VOD_TEST_POSTGRES_DSN set, vod's database tests also run on Postgres.
vod-check: vod-corpus
	@test -d "$(VOD_TEST)" || { echo "vod-check: no vod-test checkout at $(VOD_TEST); pass VOD_TEST=<path>"; exit 2; }
	$(MAKE) -C crates/vod test-server
	$(MAKE) -C crates/vod/tests check-oracle check-verifier
	VOD_TEST_SERVER="$(TARGET)/release/vod-test-server" \
		bash crates/vod/tests/with_server.sh $(MAKE) -C crates/vod/tests check-server
	cd "$(VOD_TEST)" && uv run pytest regression \
		--vod-src "$(CURDIR)/crates/vod" --vod-bin "$(TARGET)/release/vod-test-server"
	VOD_TEST_CORPUS="$(VOD_CORPUS)" cargo test -p vod --locked --lib -- database:: indexstore
