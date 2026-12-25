"""A part with headers and no body ends where the next delimiter begins.

Regression tests for gatewaytofredom/pmultipart#3.
"""

from __future__ import annotations

from typing import Any

import pmultipart.multipart as pm
import pytest
from hypothesis import given, settings
from hypothesis import strategies as st
from pmultipart.exceptions import MultipartParseError

EMPTY_A = b'--b\r\nContent-Disposition: form-data; name="a"\r\n\r\n'
PART_ROLE = b'--b\r\nContent-Disposition: form-data; name="role"\r\n\r\nadmin\r\n--b--\r\n'


def _parse(chunks: list[bytes], boundary: bytes = b"b", module: Any = pm) -> tuple[list[Any], str | None]:
    """Return the parts as (header value, data) pairs, plus the name of any error."""
    parts: list[list[bytes]] = []
    events: list[Any] = []
    parser = module.MultipartParser(
        boundary,
        {
            "on_part_begin": lambda: parts.append([b"", b""]),
            "on_header_value": lambda d, s, e: parts[-1].__setitem__(0, parts[-1][0] + bytes(d[s:e])),
            "on_part_data": lambda d, s, e: parts[-1].__setitem__(1, parts[-1][1] + bytes(d[s:e])),
            "on_part_end": lambda: events.append("part_end"),
            "on_end": lambda: events.append("end"),
        },
    )
    error = None
    try:
        for chunk in chunks:
            parser.write(chunk)
        parser.finalize()
    except Exception as exc:
        error = type(exc).__name__
    return [*(tuple(p) for p in parts), *events], error


def _values(body: bytes) -> list[tuple[bytes | None, bytes | None]]:
    fields: list[tuple[bytes | None, bytes | None]] = []
    parser = pm.FormParser("multipart/form-data", lambda f: fields.append((f.field_name, f.value)), None, boundary=b"b")
    parser.write(body)
    parser.finalize()
    return fields


# --- positive: the empty part is delivered, and so is the one after it ---


@pytest.mark.parametrize(
    ("body", "expected"),
    [
        (EMPTY_A + PART_ROLE, [(b"a", b""), (b"role", b"admin")]),
        (EMPTY_A + EMPTY_A + PART_ROLE, [(b"a", b""), (b"a", b""), (b"role", b"admin")]),
        (EMPTY_A + b"--b--\r\n", [(b"a", b"")]),
        (EMPTY_A + b"\r\n--b--\r\n", [(b"a", b"")]),  # the usual form, with its own CRLF
        (EMPTY_A + b"--b \t\r\n" + PART_ROLE[5:], [(b"a", b""), (b"role", b"admin")]),
    ],
)
def test_empty_part(body: bytes, expected: list[tuple[bytes, bytes]]) -> None:
    assert _values(body) == expected


# --- negative: data that only looks like the start of a delimiter stays data ---


@pytest.mark.parametrize(
    "data",
    [
        b"-",
        b"--",
        b"--x",
        b"--bx",
        b"--b-x",
        b"--b\rx",
        b"-b",
        b"--B",
        b"---b",
        b"x--b",
        b"- --b",
    ],
)
def test_lookalike_stays_in_the_value(data: bytes) -> None:
    body = EMPTY_A + data + b"\r\n--b--\r\n"
    assert _values(body) == [(b"a", data)]
    for cut in range(len(body)):
        parts, error = _parse([body[:cut], body[cut:]])
        assert (parts[0][1], error) == (data, None), cut


@pytest.mark.parametrize("tail", [b"--b \tx", b"--b \r\r"])
def test_bad_padding_after_an_empty_part_is_rejected(tail: bytes) -> None:
    with pytest.raises(MultipartParseError):
        _values(EMPTY_A + tail)


@pytest.mark.parametrize("cut", range(1, len(EMPTY_A + PART_ROLE)))
def test_every_split_point_gives_the_same_parts(cut: int) -> None:
    body = EMPTY_A + PART_ROLE
    assert _parse([body[:cut], body[cut:]]) == _parse([body])


def test_one_byte_at_a_time() -> None:
    body = EMPTY_A + EMPTY_A + PART_ROLE
    assert _parse([bytes([c]) for c in body]) == _parse([body])


# --- properties ---

_PIECE = st.sampled_from([b"\r", b"\n", b"-", b"--", b"b", b"--b", b" ", b"x", b"\r\n", b"\r\n--b"])


@given(
    data=st.lists(_PIECE, max_size=10).map(b"".join), cuts=st.lists(st.integers(min_value=0, max_value=200), max_size=8)
)
@settings(max_examples=3000, deadline=None)
def test_matches_python_multipart_after_the_headers(data: bytes, cuts: list[int]) -> None:
    reference = pytest.importorskip("python_multipart")
    if tuple(int(part) for part in reference.__version__.split(".")[:3]) < (0, 0, 37):
        pytest.skip("python-multipart below 0.0.37 has the same bug")
    body = EMPTY_A + data + b"\r\n--b--\r\n"
    points = sorted({0, len(body), *(c % len(body) for c in cuts)})
    chunks = [body[a:b] for a, b in zip(points, points[1:])]
    got_parts, got_error = _parse(chunks)
    want_parts, want_error = _parse(chunks, module=reference.multipart)
    assert (got_parts, got_error) == (want_parts, want_error)
