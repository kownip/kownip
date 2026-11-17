"""A very small HTTP client with no redirects and no cookie handling.

The harness wants the wire answer as it is: http.client is used directly so a
301 is recorded as a 301, repeated Set-Cookie headers stay separate, and an
SSE response can be read partially and dropped.
"""

from __future__ import annotations

import http.client
import socket
from dataclasses import dataclass, field


@dataclass
class Response:
    status: int
    headers: list[tuple[str, str]]
    body: bytes
    streamed: bool = False
    truncated: bool = False

    def header(self, name: str) -> str | None:
        for key, value in self.headers:
            if key.lower() == name.lower():
                return value
        return None

    def header_all(self, name: str) -> list[str]:
        return [v for k, v in self.headers if k.lower() == name.lower()]


class Client:
    def __init__(self, host: str, port: int, timeout: float = 30.0) -> None:
        self.host = host
        self.port = port
        self.timeout = timeout

    def request(
        self,
        method: str,
        path: str,
        headers: dict[str, str] | None = None,
        body: bytes | None = None,
    ) -> Response:
        conn = http.client.HTTPConnection(self.host, self.port, timeout=self.timeout)
        try:
            conn.request(method, path, body=body, headers=headers or {})
            resp = conn.getresponse()
            data = resp.read()
            return Response(resp.status, resp.getheaders(), data)
        finally:
            conn.close()

    def stream(
        self,
        method: str,
        path: str,
        headers: dict[str, str] | None = None,
        body: bytes | None = None,
        events: int = 1,
        until_close: bool = False,
        timeout: float = 6.0,
    ) -> Response:
        """Read an SSE response partially: N event blocks, or until it ends.

        Whatever has arrived when the timeout hits is kept; the connection is
        then dropped, which is exactly what a client that navigates away does.
        """
        conn = http.client.HTTPConnection(self.host, self.port, timeout=timeout)
        chunks: list[bytes] = []
        truncated = False
        status = 0
        raw_headers: list[tuple[str, str]] = []
        try:
            conn.request(method, path, body=body, headers=headers or {})
            resp = conn.getresponse()
            status = resp.status
            raw_headers = resp.getheaders()
            buf = b""
            while True:
                if not until_close and buf.count(b"\n\n") >= events and events > 0:
                    break
                try:
                    data = resp.read1(8192)
                except (socket.timeout, TimeoutError):
                    truncated = True
                    break
                if not data:
                    break
                chunks.append(data)
                buf += data
        finally:
            conn.close()
        return Response(
            status=status,
            headers=raw_headers,
            body=b"".join(chunks),
            streamed=True,
            truncated=truncated,
        )
