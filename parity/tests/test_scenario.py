"""The scenario's value lookup, strict by default and lenient for a wait."""

from __future__ import annotations

import pytest

from moss_parity.scenario import ScenarioError, lookup

BODY = b'{"samples":[null,{"streams":5}],"one":{"two":1}}'


def test_lookup_reads_a_path() -> None:
    assert lookup(BODY, "one.two") == 1
    assert lookup(BODY, "samples[1].streams") == 5


def test_lookup_is_strict_on_a_null_node() -> None:
    # extract() and check: use this: a missing value is an error, not a None.
    with pytest.raises(ScenarioError):
        lookup(BODY, "samples[0].streams")


def test_lookup_is_null_safe_for_a_wait() -> None:
    # The sampler's first bucket is null until its first tick, so a wait polls
    # a path that resolves to null today and to a value later.
    assert lookup(BODY, "samples[0].streams", null_safe=True) is None
    assert lookup(BODY, "samples[1].streams", null_safe=True) == 5


def test_lookup_still_rejects_a_bad_path() -> None:
    with pytest.raises(ScenarioError):
        lookup(BODY, "one.nope")
    with pytest.raises(ScenarioError):
        lookup(BODY, "one .two")
