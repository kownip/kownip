#!/usr/bin/env bash
#
# Verified corpus cache for tests/corpus/files.sha256.
#
# ffmpeg does not reproduce the corpus bytes (muxer metadata, libvpx threading),
# so tests/corpus/files.sha256 - not make_corpus.sh - is the contract. This
# script moves those pinned bytes between a checkout and a local cache and
# verifies every hash on the way in and out.
#
#   corpus_cache.sh verify    check every pinned file in this checkout
#   corpus_cache.sh restore   copy missing/mismatched files from the cache
#   corpus_cache.sh cache     copy this checkout's verified files into the cache
#
# Environment:
#   VOD_CORPUS_CACHE   cache directory (default: ~/.cache/kownip-vod/corpus)
#
# The pins are repo-relative (tests/corpus/files/<name>) and verification runs
# from the repository root, so the same file works from any worktree.
set -u -o pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
PINS="$ROOT/tests/corpus/files.sha256"
CORPUS_DIR="$ROOT/tests/corpus/files"
CACHE="${VOD_CORPUS_CACHE:-$HOME/.cache/kownip-vod/corpus}"

if command -v shasum >/dev/null 2>&1; then
	sha256() { shasum -a 256 "$1" | awk '{print $1}'; }
elif command -v sha256sum >/dev/null 2>&1; then
	sha256() { sha256sum "$1" | awk '{print $1}'; }
else
	echo "corpus_cache: need shasum or sha256sum on PATH" >&2
	exit 2
fi

[ -f "$PINS" ] || { echo "corpus_cache: pins file not found: $PINS" >&2; exit 2; }

is_user_supplied() { [ "${1##*/}" = "bunny_qt.mov" ]; }

# One line per pinned file: "<sha256> <repo-relative path>".
# Returns 1 (and prints one line per problem) if anything is missing or wrong.
verify_corpus() {
	local want="" rel="" target have
	local total=0 problems=0 missing=0 mismatched=0 bunny_bad=0

	while read -r want rel || [ -n "${rel:-}" ]; do
		case "$want" in ''|'#'*) continue ;; esac
		[ -n "${rel:-}" ] || continue
		total=$((total + 1))
		target="$ROOT/$rel"
		if [ ! -f "$target" ]; then
			missing=$((missing + 1))
			printf 'MISSING   %s\n' "$rel"
			if is_user_supplied "$rel"; then
				bunny_bad=1
				printf '          %s is user-supplied: no script generates it.\n' "${rel##*/}"
				printf '          Put it in %s by hand.\n' "$CACHE/${rel##*/}"
			fi
		else
			have="$(sha256 "$target")"
			if [ "$have" != "$want" ]; then
				mismatched=$((mismatched + 1))
				printf 'MISMATCH  %s\n' "$rel"
				printf '          have %s\n' "$have"
				printf '          want %s\n' "$want"
				if is_user_supplied "$rel"; then
					bunny_bad=1
					printf '          %s is user-supplied: no script generates it.\n' "${rel##*/}"
					printf '          Put a correct copy in %s by hand.\n' "$CACHE/${rel##*/}"
				fi
			fi
		fi
	done < "$PINS"

	problems=$((missing + mismatched))
	if [ "$problems" -ne 0 ]; then
		echo
		echo "fix: make -C tests corpus-restore   (copies the pinned bytes from $CACHE)"
		if [ "$bunny_bad" -eq 1 ]; then
			echo "     bunny_qt.mov cannot be restored: it is user-supplied, so put it in the cache dir by hand."
		fi
		printf 'corpus-verify: FAILED - %d of %d pinned files do not match: %d missing, %d mismatched\n' \
			"$problems" "$total" "$missing" "$mismatched"
		return 1
	fi

	printf 'corpus-verify: OK - %d pinned files match\n' "$total"
	return 0
}

# Fill missing/mismatched slots from the cache, but only from a cached copy
# that itself matches the pin. Never copies an unverified byte.
restore_corpus() {
	local want="" rel="" base target cached have
	local needed=0 failures=0

	while read -r want rel || [ -n "${rel:-}" ]; do
		case "$want" in ''|'#'*) continue ;; esac
		[ -n "${rel:-}" ] || continue
		target="$ROOT/$rel"
		base="${rel##*/}"
		if [ -f "$target" ] && [ "$(sha256 "$target")" = "$want" ]; then
			continue
		fi
		needed=$((needed + 1))

		cached="$CACHE/$base"
		if [ ! -f "$cached" ]; then
			if is_user_supplied "$rel"; then
				echo "corpus-restore: $base is user-supplied (no script generates it)." >&2
				echo "                put it in $cached by hand, then re-run corpus-verify." >&2
			else
				echo "corpus-restore: $cached is absent; cannot restore $rel" >&2
			fi
			failures=$((failures + 1))
			continue
		fi

		have="$(sha256 "$cached")"
		if [ "$have" != "$want" ]; then
			echo "corpus-restore: REFUSED $rel - cached copy does not match the pin" >&2
			echo "                $cached" >&2
			echo "                have $have" >&2
			echo "                want $want" >&2
			failures=$((failures + 1))
			continue
		fi

		mkdir -p "$(dirname "$target")" || { failures=$((failures + 1)); continue; }
		if cp "$cached" "$target.tmp.$$" && mv "$target.tmp.$$" "$target"; then
			echo "RESTORED  $rel  <- $cached"
		else
			rm -f "$target.tmp.$$"
			echo "corpus-restore: could not write $target" >&2
			failures=$((failures + 1))
		fi
	done < "$PINS"

	if [ "$needed" -eq 0 ]; then
		echo "corpus-restore: nothing to restore"
		verify_corpus
		return
	fi

	if [ "$failures" -ne 0 ]; then
		echo >&2
		echo "corpus-restore: $failures of $needed file(s) could not be restored." >&2
		if [ ! -d "$CACHE" ]; then
			echo "                cache dir $CACHE does not exist." >&2
			echo "                fill it from a checkout whose corpus verifies:" >&2
			echo "                  make -C tests corpus-cache" >&2
			echo "                or point VOD_CORPUS_CACHE at an existing cache." >&2
		else
			echo "                fill the missing entries with: make -C tests corpus-cache" >&2
			echo "                (run in a checkout whose corpus verifies), or set VOD_CORPUS_CACHE." >&2
		fi
		echo >&2
	fi

	if verify_corpus; then
		[ "$failures" -eq 0 ] && echo "corpus-restore: done"
		return 0
	fi
	echo "corpus-restore: FAILED - the corpus still does not match the pins" >&2
	return 1
}

# Copy this checkout's pinned files into the cache. Refuses unless the checkout
# already verifies, so the cache can never be seeded with drift.
cache_corpus() {
	if ! verify_corpus; then
		echo "corpus-cache: refusing to cache a corpus that does not verify" >&2
		return 2
	fi

	if ! mkdir -p "$CACHE"; then
		echo "corpus-cache: cannot create $CACHE" >&2
		return 2
	fi

	local want="" rel="" base src dst have count=0 failures=0
	while read -r want rel || [ -n "${rel:-}" ]; do
		case "$want" in ''|'#'*) continue ;; esac
		[ -n "${rel:-}" ] || continue
		base="${rel##*/}"
		src="$ROOT/$rel"
		dst="$CACHE/$base"
		if ! cp "$src" "$dst.tmp.$$" || ! mv "$dst.tmp.$$" "$dst"; then
			rm -f "$dst.tmp.$$"
			echo "corpus-cache: could not copy $src to $dst" >&2
			failures=$((failures + 1))
			continue
		fi
		have="$(sha256 "$dst")"
		if [ "$have" != "$want" ]; then
			echo "corpus-cache: $dst does not match the pin after copying" >&2
			failures=$((failures + 1))
			continue
		fi
		count=$((count + 1))
	done < "$PINS"

	if [ "$failures" -ne 0 ]; then
		echo "corpus-cache: FAILED - $failures file(s) could not be cached" >&2
		return 1
	fi
	echo "corpus-cache: cached $count pinned files in $CACHE"
	return 0
}

usage() {
	echo "usage: corpus_cache.sh {verify|restore|cache}" >&2
	echo "  env: VOD_CORPUS_CACHE (default: ~/.cache/kownip-vod/corpus)" >&2
}

case "${1:-}" in
	verify)  verify_corpus ;;
	restore) restore_corpus ;;
	cache)   cache_corpus ;;
	*)       usage; exit 2 ;;
esac
