"""Black-box recorded-response parity harness for moss.

Run the same ordered request scenario against two moss binaries and compare
the answers: status, an allowlist of headers and the body, with values that
differ by nature (random ids, tokens, cursors, timestamps) normalised.
"""

__all__ = ["__version__"]

__version__ = "0.1.0"
