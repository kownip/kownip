#!/bin/sh
# Fail fast if the corpus was not built, then run nginx in the foreground.
set -e

if [ ! -d /web/content ] || [ -z "$(ls -A /web/content 2>/dev/null)" ]; then
    echo "error: /web/content is empty - build the corpus first:" >&2
    echo "  tests/corpus/make_corpus.sh" >&2
    exit 2
fi

mkdir -p /usr/local/nginx/logs

nginx -t
echo "reference nginx-vod-module listening on :8001"
echo "corpus: $(ls /web/content | wc -l | tr -d ' ') files"
exec nginx -g 'daemon off;'