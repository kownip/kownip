"""
Tiny HTTP client for the verifier: urllib only, no third-party deps.

Supports the two things the tests actually need:
  * range requests (the fMP4 checks only need the head of a fragment)
  * cookie propagation, because the reference server sets cookies and the
    mapped/remote modes forward them between the client and the upstream
"""

import gzip
import time
import urllib.error
import urllib.request


class Response:
    def __init__(self, status, headers, body, url):
        self.status = status
        self.headers = headers
        self.body = body
        self.url = url

    def header(self, name, default=None):
        return self.headers.get(name, default)


def _normalise(resp, body, url):
    """urllib gives real HTTPResponse objects for http(s) but a plain addinfourl
    for file:// - normalise both into Response."""
    status = getattr(resp, "status", None) or getattr(resp, "code", None) or 200
    headers = {}
    raw_headers = getattr(resp, "headers", None)
    if raw_headers is not None:
        try:
            headers = dict(raw_headers.items())
        except AttributeError:
            headers = {}
    return Response(status, headers, body, url)


class Client:
    def __init__(self, timeout=20, retries=3, cookies=None, user_agent="vod-test-verifier/1.0"):
        self.timeout = timeout
        self.retries = retries
        self.cookies = dict(cookies or {})
        self.user_agent = user_agent

    def get(self, url, byte_range=None, method="GET"):
        last_error = None
        for attempt in range(self.retries):
            req = urllib.request.Request(url, method=method)
            req.add_header("User-Agent", self.user_agent)
            if self.cookies:
                req.add_header("Cookie", "; ".join(
                    "%s=%s" % (k, v) for k, v in self.cookies.items()))
            if byte_range:
                if isinstance(byte_range, tuple):
                    rng = "bytes=%d-%d" % byte_range
                else:
                    rng = "bytes=%d-" % byte_range
                req.add_header("Range", rng)
            try:
                with urllib.request.urlopen(req, timeout=self.timeout) as resp:
                    body = resp.read()
                    if resp.headers.get("Content-Encoding") == "gzip":
                        body = gzip.decompress(body)
                    for header, value in resp.headers.items():
                        if header.lower() == "set-cookie" and "=" in value:
                            k, v = value.split("=", 1)
                            self.cookies[k.strip()] = v.strip()
                    return _normalise(resp, body, resp.url)

            except urllib.error.HTTPError as e:
                body = e.read()
                return Response(e.code, dict(e.headers.items()), body, url)
            except Exception as e:  # noqa: BLE001 - network flakiness
                last_error = e
                time.sleep(0.2 * (attempt + 1))
        raise last_error

    def head(self, url):
        return self.get(url, method="HEAD")