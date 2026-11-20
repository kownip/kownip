# Builds the ACTUAL reference implementation the Go port must match:
# nginx + nginx-vod-module (Kaltura), serving the same corpus files.
#
# Why this exists: ffmpeg is a convenient second oracle, but it is not the
# thing we are porting. Tolerances tuned against ffmpeg can quietly encode
# ffmpeg's quirks. This container produces the real URL grammar
# (index.m3u8 / seg-1-v1-a1.ts / manifest.mpd / init.mp4 / fragment-...),
# which is what our router has to reproduce byte-for-byte.
#
# Build (from the repository root):
#   docker build -f tests/reference/Dockerfile -t vod-reference .
#
# Run:
#   docker run --rm -p 8001:8001 vod-reference
#
# Verify against it:
#   tests/run_checks.sh http://127.0.0.1:8001/local/hls/content/avc_aac.mp4

FROM debian:bookworm-slim AS build

ARG NGINX_VERSION=1.26.2

# Matroska INPUT is commented out of the shipped module:
#   ngx_http_vod_module.c:253  ->  // XXXXX add &mkv_format,
# Passing ENABLE_MKV=1 uncomments it, giving us a reference that can actually
# read .mkv - which is the only way to get an oracle for our own MKV reader.
# The patch is applied here, at build time, so the vendored source stays
# pristine; the image tag says which behaviour it has.
ARG ENABLE_MKV=0

RUN apt-get update && apt-get install -y --no-install-recommends \
        build-essential \
        ca-certificates \
        curl \
        libpcre3-dev \
        libssl-dev \
        zlib1g-dev \
    && rm -rf /var/lib/apt/lists/*

# nginx itself
WORKDIR /build
RUN curl -fsSL "https://nginx.org/download/nginx-${NGINX_VERSION}.tar.gz" -o nginx.tar.gz \
    && tar xzf nginx.tar.gz

# the module we are porting
COPY reference/nginx-vod-module /build/nginx-vod-module

RUN set -eux; \
    if [ "$ENABLE_MKV" = "1" ]; then \
        sed -i 's|^\(\s*\)//\s*XXXXX add &mkv_format,|\1\&mkv_format,|' \
            /build/nginx-vod-module/ngx_http_vod_module.c; \
        grep -qE '^[[:space:]]*&mkv_format,[[:space:]]*$' /build/nginx-vod-module/ngx_http_vod_module.c \
            || { echo "ERROR: mkv_format patch did not apply - upstream line changed?" >&2; exit 1; }; \
        ! grep -q 'XXXXX add &mkv_format' /build/nginx-vod-module/ngx_http_vod_module.c \
            || { echo "ERROR: the commented line survived the patch" >&2; exit 1; }; \
        echo "MKV input ENABLED (media_formats[] patched)"; \
    else \
        grep -q 'XXXXX add &mkv_format' /build/nginx-vod-module/ngx_http_vod_module.c \
            || { echo "ERROR: expected the mkv line to be commented out" >&2; exit 1; }; \
        echo "MKV input disabled (faithful to upstream)"; \
    fi

RUN cd "nginx-${NGINX_VERSION}" \
    && ./configure \
        --prefix=/usr/local/nginx \
        --sbin-path=/usr/local/sbin/nginx \
        --conf-path=/usr/local/nginx/conf/nginx.conf \
        --with-debug \
        --with-threads \
        --with-http_ssl_module \
        --with-http_stub_status_module \
        --with-file-aio \
        --add-module=/build/nginx-vod-module \
    && make -j"$(nproc)" \
    && make install

FROM debian:bookworm-slim

RUN apt-get update && apt-get install -y --no-install-recommends \
        libpcre3 \
        zlib1g \
        ca-certificates \
    && rm -rf /var/lib/apt/lists/*

COPY --from=build /usr/local/nginx /usr/local/nginx
COPY --from=build /usr/local/sbin/nginx /usr/local/sbin/nginx

# corpus served as the VOD source material
COPY tests/corpus/files /web/content

COPY tests/reference/nginx.conf /usr/local/nginx/conf/nginx.conf
# IGNORE_EDIT_LIST=0 builds the second reference configuration, the one that
# honours MP4 edit lists (nginx-vod-module's own default). The default, 1, is
# the committed nginx.conf untouched.
ARG IGNORE_EDIT_LIST=1
RUN if [ "$IGNORE_EDIT_LIST" = "0" ]; then \
        sed -i 's/^\(\s*\)vod_ignore_edit_list on;/\1vod_ignore_edit_list off;/' /usr/local/nginx/conf/nginx.conf \
        && grep -q 'vod_ignore_edit_list off;' /usr/local/nginx/conf/nginx.conf; \
    fi
COPY tests/reference/docker-entrypoint.sh /docker-entrypoint.sh
RUN chmod +x /docker-entrypoint.sh

# Surface which variant this is, so a container listing is self-describing.
ARG ENABLE_MKV=0
ENV VOD_REFERENCE_MKV_ENABLED=$ENABLE_MKV

EXPOSE 8001
ENTRYPOINT ["/docker-entrypoint.sh"]