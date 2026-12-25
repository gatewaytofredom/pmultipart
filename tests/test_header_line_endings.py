"""Part header lines end with CRLF; a lone LF is an error, not part of a value.

Regression tests for gatewaytofredom/pmultipart#4.
"""

from __future__ import annotations

import pytest
from pmultipart.exceptions import MultipartParseError
from pmultipart.multipart import MultipartParser


def _values(chunks: list[bytes]) -> bytes:
    value: list[bytes] = []
    parser = MultipartParser(b"b", {"on_header_value": lambda d, s, e: value.append(bytes(d[s:e]))})
    for chunk in chunks:
        parser.write(chunk)
    parser.finalize()
    return b"".join(value)


def _body(header: bytes, data: bytes = b"1") -> bytes:
    return b"--b\r\n" + header + b"\r\n\r\n" + data + b"\r\n--b--\r\n"


# --- positive ---


@pytest.mark.parametrize("value", [b"v", b"a b\tc", b'form-data; name="a"', b"\x00\x0b\x0c"])
def test_value_without_lf_is_accepted(value: bytes) -> None:
    assert _values([_body(b"H: " + value)]) == value


def test_lf_in_part_data_is_ordinary_data() -> None:
    assert _values([_body(b"H: v", data=b"one\ntwo\n")]) == b"v"


# --- negative ---


@pytest.mark.parametrize("header", [b"H: a\nX: y", b"H: \n", b"H: a\n", b"H:\nv", b"H: v\r\nI: a\nb"])
def test_bare_lf_is_rejected(header: bytes) -> None:
    body = _body(header)
    lf = body.index(b"\n", body.index(header))
    while body[lf - 1 : lf] == b"\r":
        lf = body.index(b"\n", lf + 1)
    with pytest.raises(MultipartParseError) as info:
        _values([body])
    assert info.value.offset == lf


@pytest.mark.parametrize("cut", range(1, 16))
def test_bare_lf_is_rejected_at_every_split_point(cut: int) -> None:
    body = _body(b"H: a\nX: y")
    with pytest.raises(MultipartParseError):
        _values([body[:cut], body[cut:]])
