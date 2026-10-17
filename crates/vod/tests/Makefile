# Test harness for the Go VOD server.
#
#   make corpus        build the media corpus (awkward remuxing edge cases)
#   make oracle        generate ffmpeg reference outputs from the corpus
#   make check-oracle  verify ffmpeg's output   <- proves the VERIFIER works
#   make reference     build the faithful nginx-vod-module image (no MKV input)
#   make reference-mkv build the same image with MKV input ENABLED (oracle for .mkv)
#   make check-reference      run the verifier against the running faithful reference
#   make check-reference-mkv  run it against the MKV-enabled reference
#   make check-url URL=http://host/path/index.m3u8   verify any server (incl. ours)
#   make dump FILE=... print the box/tree structure of an MP4
#   make capture-goldens      re-record manifest goldens (refuses if the reference is stale)
#   make check-grammar        assert the URL filename grammar on the reference
#   make check-goldens        compare the reference against its recorded goldens
#   make record-http / check-http / check-http-mkv   HTTP-semantics suite (H3)
#   make check-differential-a two reference builds must be byte-identical on .mp4 (H4)
#   make selftest             prove the verifier detects injected faults
#   make clean

SHELL      := /bin/bash
HERE       := $(shell cd $(dir $(lastword $(MAKEFILE_LIST))) && pwd)
CORPUS     := $(HERE)/corpus/files
ORACLE     := $(HERE)/oracle/ffmpeg
PORT       ?= 18080
REF_PORT   ?= 8001
REF_MKV_PORT ?= 8002
PYTHON     ?= python3

MEDIA := avc_aac avc_aac_faststart avc_aac_allkey avc_aac_negcts avc_aac_vfr \
         avc_aac_2audio hevc_aac avc_ac3 vp9_opus avc_flac tiny_3s

.PHONY: help corpus oracle serve stop-serve check-oracle check-url dump clean \
        reference reference-mkv check-reference check-reference-mkv \
        capture-goldens check-grammar check-goldens selftest \
        check-differential-a check-differential-ref-vs-ffmpeg \
        record-http check-http check-http-mkv \
        reference reference-mkv check-reference check-reference-mkv

help:
	@sed -n '3,16p' $(lastword $(MAKEFILE_LIST)) | sed 's/^# //'

corpus:
	@bash $(HERE)/corpus/make_corpus.sh $(CORPUS)

oracle:
	@bash $(HERE)/corpus/make_oracle.sh $(CORPUS) $(ORACLE)

# Static file server for the oracle outputs. Only used by check-oracle.
serve:
	@cd $(ORACLE) && $(PYTHON) -m http.server $(PORT) --bind 127.0.0.1 >/dev/null 2>&1 & \
	 echo $$! > /tmp/vod-oracle-server.pid
	@sleep 1
	@echo "serving $(ORACLE) on http://127.0.0.1:$(PORT)"

stop-serve:
	@[ -f /tmp/vod-oracle-server.pid ] && kill `cat /tmp/vod-oracle-server.pid` 2>/dev/null; \
	 rm -f /tmp/vod-oracle-server.pid

# The important one: our verifier, our ffmpeg oracle. Any failure here means the
# verifier (or ffmpeg) is broken, not the server under test.
check-oracle: oracle
	@# the oracle is only meaningful if it was generated from the current corpus
	@stale=$$(find $(CORPUS) -newer $(ORACLE) -name '*.mp4' -o -newer $(ORACLE) -name '*.mkv' 2>/dev/null | head -3); \
	 if [ -n "$$stale" ]; then echo "note: oracle regenerated from the current corpus"; fi
	@bash $(HERE)/run_checks.sh http://127.0.0.1:$(PORT)

# Capture the manifest/init goldens. Refuses to run if the reference's metadata
# cache may be older than the corpus (it caches by path with no mtime check).
capture-goldens:
	@python3 $(HERE)/tools/check_freshness.py --quiet || \
	 (echo "refusing to capture: restart the reference container first"; exit 2)
	@bash $(HERE)/capture_goldens.sh

# Byte-differential runner (harness gap H4). The positive control compares the
# two reference containers on .mp4 inputs (they differ only by ENABLE_MKV), so
# every artifact must be identical - a self-test that needs no Go server.
check-differential-a:
	@bash $(HERE)/differential/run.sh positive

# Reference vs the ffmpeg oracle: expected to REPORT differences (different
# implementations). Run it to characterise how the two differ, and later against
# the Go server with --a reference --b go.
check-differential-ref-vs-ffmpeg:
	@python3 $(HERE)/differential/compare_servers.py \
		--a http://127.0.0.1:$(REF_PORT) --b http://127.0.0.1:$(PORT) \
		--url-template-b '{base}/{file}/{proto_path}/{manifest}' \
		--proto-path-b 'hls=ts hlsfmp4=fmp4 dash=dash' \
		--fixtures 'avc_aac.mp4,hevc_aac.mp4' --protocols 'hls,hlsfmp4,dash' || true

# H3: HTTP semantics. Goldens recorded from the reference; the same suite gates
# any server via --base (the Go server once T8 lands). Includes Range-as-slice
# checks, HEAD, conditional requests, 404/400/405/416 and traversal refusal.
record-http:
	@python3 $(HERE)/http_semantics/record.py --base http://127.0.0.1:$(REF_PORT)

check-http:
	@python3 $(HERE)/http_semantics/verify_http.py --base http://127.0.0.1:$(REF_PORT)

check-http-mkv:
	@python3 $(HERE)/http_semantics/verify_http.py --base http://127.0.0.1:$(REF_MKV_PORT)

check-grammar:
	@python3 $(HERE)/verifier/verify_grammar.py "http://127.0.0.1:$(REF_PORT)/local/hls/content/avc_aac.mp4/index.m3u8"

check-goldens:
	@python3 $(HERE)/tools/check_freshness.py --quiet || \
	 (echo "restart the reference container first"; exit 2)
	@python3 $(HERE)/verifier/verify_goldens.py http://127.0.0.1:$(REF_PORT) $(HERE)/goldens/reference

selftest:
	@bash $(HERE)/selftest/run.sh

check-url:
	@test -n "$(URL)" || (echo "usage: make check-url URL=http://host/index.m3u8"; exit 2)
	@bash $(HERE)/run_checks.sh $(URL_BASE) $(URL)

# ---------------------------------------------------------------------------
# The two reference variants.
#
#   reference      faithful to upstream: Matroska input DISABLED
#   reference-mkv  same code with media_formats[] uncommented, so .mkv sources
#                  are read. This is the oracle for our own MKV reader.
#
# Build the corpus first (the image bakes it in at build time).
# ---------------------------------------------------------------------------
reference: corpus
	docker build -f $(HERE)/reference/Dockerfile -t vod-reference $(HERE)/..
	@echo "run:  docker run -d --name vod-ref -p $(REF_PORT):8001 vod-reference"

reference-mkv: corpus
	docker build -f $(HERE)/reference/Dockerfile --build-arg ENABLE_MKV=1 \
		-t vod-reference-mkv $(HERE)/..
	@echo "run:  docker run -d --name vod-ref-mkv -p $(REF_MKV_PORT):8001 vod-reference-mkv"

check-reference:
	BASE=http://127.0.0.1:$(REF_PORT) bash $(HERE)/run_reference.sh

check-reference-mkv:
	REFERENCE_MKV=1 KNOWN_REFERENCE_DEFECTS=1 BASE=http://127.0.0.1:$(REF_MKV_PORT) \
		bash $(HERE)/run_reference.sh

dump:
	@$(PYTHON) $(HERE)/tools/mp4dump.py $(FILE)

clean:
	rm -rf $(ORACLE) $(HERE)/reports