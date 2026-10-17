"""
httputil.py - tiny shared HTTP layer for the http_semantics suite.

Both record.py and verify_http.py use this, so the two can never disagree on
how a request is sent or which headers are compared. urllib is deliberately
NOT used: http.client sends the request path byte-for-byte (urllib would also
work, but http.client makes "no redirect following, no path normalisation"
explicit, which the directory-traversal case depends on).

Stdlib only.
"""

import http.client
import urllib.parse

# The normalised header subset compared by the suite. Keys are lowercase;
# values are the exact header value, or None when the server did not send it.
# Absence is significant (e.g. a 304 must not carry Content-Type).
RECORDED_HEADERS = (
    "content-type",
    "content-length",
    "accept-ranges",
    "content-range",
    "last-modified",
    "etag",
    "cache-control",
    "expires",
    "access-control-allow-origin",
)

# Content-Types treated as text for origin normalisation (manifest bodies
# embed absolute URLs containing the server origin; see record.py).
TEXTUAL_MARKERS = ("mpegurl", "dash+xml", "text/")


def origin_of(base):
    """scheme://host[:port] of a base URL, no trailing slash."""
    p = urllib.parse.urlsplit(base)
    netloc = p.hostname or ""
    if p.port:
        netloc += ":%d" % p.port
    return "%s://%s" % (p.scheme or "http", netloc)


def is_textual(content_type):
    ct = (content_type or "").lower()
    return any(m in ct for m in TEXTUAL_MARKERS)


def raw_request(base, path, method="GET", headers=None, timeout=20):
    """Send one request, follow nothing, normalise nothing.

    Returns (status:int, headers:dict[lower-name -> value], body:bytes).
    Raises ConnectionError / TimeoutError (as OSError subclasses) when the
    server cannot be reached, so callers can report it as an operational
    failure rather than a mismatch.
    """
    p = urllib.parse.urlsplit(base)
    host = p.hostname
    port = p.port or (443 if p.scheme == "https" else 80)
    conn_cls = (http.client.HTTPSConnection if p.scheme == "https"
                else http.client.HTTPConnection)
    conn = conn_cls(host, port, timeout=timeout)
    try:
        # path is sent verbatim: dot-segments are NOT resolved (the
        # traversal case relies on this) and nothing is percent-decoded.
        conn.request(method, path, headers=headers or {})
        resp = conn.getresponse()
        status = resp.status
        hdrs = {}
        for k, v in resp.getheaders():
            hdrs[k.lower()] = v
        body = resp.read()
    finally:
        conn.close()
    return status, hdrs, body


def normalise_headers(raw):
    """Project raw response headers onto RECORDED_HEADERS (None if absent)."""
    return {name: raw.get(name) for name in RECORDED_HEADERS}
