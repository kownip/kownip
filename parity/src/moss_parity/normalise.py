"""Value normalisation.

Two runs of moss against the same scenario must produce the same *answers*,
but a handful of values differ by nature: random ids and tokens, cursors that
embed them, and timestamps. Everything else is compared byte for byte.

Rules, applied in this order to every body and header value:

1. A few literal substitutions for values that cannot exist on the other
   side: the run directory path, the tmdb stub's URL and the moss listen
   address (the runs use different ports).
2. UUIDs, then long lowercase hex strings, then long base64url tokens each
   become ``id#N``, numbered by first appearance across the whole run. This is
   deliberate: the same id keeps its number in every body, header and URL, so
   a cursor or signed link that embeds an id still compares.
3. RFC 3339 timestamps and HTTP dates become a placeholder, but only after
   the value has been parsed and checked against the run window (or the
   allowed future bound for expiry timestamps).

Both sides run through the same code with their own window, so a Rust server
that stamps a time in 1970 or in 2099 fails the run instead of being papered
over.
"""

from __future__ import annotations

import re
from datetime import datetime, timedelta, timezone
from hashlib import sha256

MAX_INLINE_TEXT = 131_072  # larger text bodies record a sha256 instead
FUTURE_LIMIT = timedelta(days=400)  # longest configured expiry (2160h) + slack
PAST_LIMIT = timedelta(days=365 * 40)

UUID_RE = re.compile(r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}")
HEX_RE = re.compile(r"(?<![0-9a-zA-Z])[0-9a-f]{24,}(?![0-9a-zA-Z])")
TOKEN_RE = re.compile(r"(?<![A-Za-z0-9_-])[A-Za-z0-9_-]{30,}(?![A-Za-z0-9_-])")
ISO_RE = re.compile(r"\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d+)?(?:Z|[+-]\d{2}:\d{2})")
HTTP_DATE_RE = re.compile(r"\b[A-Z][a-z]{2}, \d{2} [A-Z][a-z]{2} \d{4} \d{2}:\d{2}:\d{2} GMT")
NUMBER_RE = re.compile(r"-?(?:\d+(?:\.\d+)?|\.\d+)(?:[eE][+-]?\d+)?")

STRONG_ETAG = re.compile(r'"([0-9a-f]{64})"')
WEAK_ETAG = re.compile(r'W/"([0-9a-f]{64})"')


class NormaliseError(RuntimeError):
    pass


def parse_ts(raw: str) -> datetime:
    text = raw
    if text.endswith("Z"):
        text = text[:-1] + "+00:00"
    return datetime.fromisoformat(text).astimezone(timezone.utc)


def parse_http_date(raw: str) -> datetime:
    from email.utils import parsedate_to_datetime

    return parsedate_to_datetime(raw).astimezone(timezone.utc)


class Normaliser:
    def __init__(self, start: datetime, end: datetime, substitutions: list[tuple[str, str]] | None = None):
        self.start = start.astimezone(timezone.utc)
        self.end = end.astimezone(timezone.utc)
        self.ids: dict[str, str] = {}
        self.weak: dict[str, str] = {}
        self.substitutions = sorted(substitutions or [], key=lambda pair: -len(pair[0]))
        self.errors: list[str] = []

    # -- ids --------------------------------------------------------------

    def ident(self, raw: str) -> str:
        got = self.ids.get(raw)
        if got is None:
            got = f"id#{len(self.ids) + 1}"
            self.ids[raw] = got
        return got

    def by_length(self, raw: str) -> str:
        return self.ids.get(raw, "")

    # -- timestamps -------------------------------------------------------

    def _timestamp(self, raw: str, value: datetime) -> str:
        slack = timedelta(minutes=5)
        if self.start - slack <= value <= self.end + slack:
            return "<timestamp>"
        if self.end < value <= self.end + FUTURE_LIMIT:
            # Expiry timestamps are future-dated by a configured TTL. Recording
            # the delta in whole hours keeps a different TTL visible instead of
            # hiding it behind one placeholder.
            hours = round((value - self.end).total_seconds() / 3600)
            return f"<timestamp:future+{hours}h>"
        if self.start - PAST_LIMIT <= value < self.start:
            return "<timestamp:past>"
        raise NormaliseError(f"timestamp outside the run window and every allowed bound: {raw!r}")

    def timestamp(self, raw: str) -> str:
        return self._timestamp(raw, parse_ts(raw))

    def http_date(self, raw: str) -> str:
        return self._timestamp(raw, parse_http_date(raw))

    # -- text -------------------------------------------------------------

    def text(self, value: str) -> str:
        for raw, replacement in self.substitutions:
            if raw and raw in value:
                value = value.replace(raw, replacement)
        value = self._rewrite_ids(value)
        value = ISO_RE.sub(lambda m: self.timestamp(m.group(0)), value)
        value = HTTP_DATE_RE.sub(lambda m: self.http_date(m.group(0)), value)
        return value

    def _rewrite_ids(self, value: str) -> str:
        """Rewrite ids left to right, so id#N follows first appearance.

        UUIDs, long hex runs and long base64url tokens are found in one pass
        and numbered by position, not by rule: a URL holding a token and then
        a file id numbers the token first.
        """
        matches: list[tuple[int, int, str]] = []
        for priority, pattern in enumerate((UUID_RE, HEX_RE, TOKEN_RE)):
            for match in pattern.finditer(value):
                if priority == 2 and not self._is_token(match.group(0)):
                    continue
                matches.append((match.start(), -priority, match.group(0)))
        matches.sort()
        out: list[str] = []
        cursor = 0
        index = 0
        while index < len(matches):
            start, neg_priority, raw = matches[index]
            end = start + len(raw)
            if start < cursor:
                index += 1
                continue
            out.append(value[cursor:start])
            out.append(self.ident(raw))
            cursor = end
            index += 1
        out.append(value[cursor:])
        return "".join(out)

    @staticmethod
    def _is_token(raw: str) -> bool:
        # A long base64url run that is a plain word (no digit, '-' or '_') is
        # left alone: every real token, cursor or signed link has one.
        return any(ch.isdigit() or ch in "-_" for ch in raw)

    # -- headers ----------------------------------------------------------

    def etag(self, value: str, raw_body: bytes) -> str:
        strong = STRONG_ETAG.fullmatch(value)
        if strong:
            digest = sha256(raw_body).hexdigest()
            if strong.group(1) != digest:
                raise NormaliseError("strong ETag does not match sha256(body)")
            return '"sha256(body)"'
        weak = WEAK_ETAG.fullmatch(value)
        if weak:
            tag = self.weak.get(value)
            if tag is None:
                tag = f"weak#{len(self.weak) + 1}"
                self.weak[value] = tag
            return tag
        return self.text(value)


def is_text_body(content_type: str | None, body: bytes) -> bool:
    if content_type:
        base = content_type.split(";", 1)[0].strip().lower()
        if base.startswith("text/"):
            return True
        if base in {
            "application/json",
            "application/yaml",
            "application/x-yaml",
            "application/javascript",
            "application/vnd.apple.mpegurl",
            "application/xml",
            "image/svg+xml",
        } or base.endswith("+json"):
            return True
        if base.startswith("image/") or base.startswith("video/") or base.startswith("audio/"):
            return False
    try:
        decoded = body.decode("utf-8")
    except UnicodeDecodeError:
        return False
    return "\x00" not in decoded and all(
        ch == "\n" or ch == "\t" or ch == "\r" or 0x20 <= ord(ch) for ch in decoded
    )


def normalise_prometheus(text: str, norm: Normaliser) -> str:
    """Keep metric names, labels and types, drop the values.

    Values move with process state and timing (goroutines, RSS, histograms of
    request durations) and are not part of the API contract; the metric set,
    label keys and label values are. Metric names are left alone deliberately:
    they are long and look like ids to the generic rewriter, which would hide
    the very names being compared.
    """
    lines = []
    for line in text.splitlines():
        if not line or line.startswith("#"):
            lines.append(line)
            continue
        head, sep, _value = line.rpartition(" ")
        if not sep:
            lines.append(line)
            continue
        lines.append(head + " <num>")
    return "\n".join(lines) + ("\n" if text.endswith("\n") else "")


def normalise_key_numbers(text: str, keys: list[str]) -> str:
    """Replace the value of the named JSON keys with ``<num>``."""
    for key in keys:
        pattern = re.compile(
            r'("' + re.escape(key) + r'"\s*:\s*)(?:-?(?:\d+(?:\.\d+)?|\.\d+)(?:[eE][+-]?\d+)?)'
        )
        text = pattern.sub(r"\1<num>", text)
    return text


def normalise_all_numbers(text: str) -> str:
    """Replace every JSON number with ``<num>`` (outside strings)."""
    out: list[str] = []
    in_string = False
    escaped = False
    i = 0
    while i < len(text):
        ch = text[i]
        if in_string:
            out.append(ch)
            if escaped:
                escaped = False
            elif ch == "\\":
                escaped = True
            elif ch == '"':
                in_string = False
            i += 1
            continue
        if ch == '"':
            in_string = True
            out.append(ch)
            i += 1
            continue
        m = NUMBER_RE.match(text, i)
        if m and (i == 0 or text[i - 1] not in "0123456789abcdefghijklmnopqrstuvwxyz_.#"):
            out.append("<num>")
            i = m.end()
            continue
        out.append(ch)
        i += 1
    return "".join(out)
