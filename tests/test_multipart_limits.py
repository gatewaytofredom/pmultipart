"""MAX_FIELDS and MAX_FIELD_SIZE apply to the non-file parts of multipart forms.

Regression tests for gatewaytofredom/pmultipart#5.
"""

from __future__ import annotations

from typing import Any

import pytest
from pmultipart.exceptions import FormParserError
from pmultipart.multipart import FormParser


def _part(name: bytes, value: bytes, filename: bytes | None = None, extra: bytes = b"") -> bytes:
    disposition = b'form-data; name="' + name + b'"'
    if filename is not None:
        disposition += b'; filename="' + filename + b'"'
    return b"--b\r\nContent-Disposition: " + disposition + b"\r\n" + extra + b"\r\n" + value + b"\r\n"


def _parse(parts: list[bytes], config: dict[str, Any], step: int = 0) -> tuple[list[bytes], list[int]]:
    body = b"".join(parts) + b"--b--\r\n"
    fields: list[bytes] = []
    files: list[int] = []
    parser = FormParser(
        "multipart/form-data",
        lambda f: fields.append(f.value or b""),
        lambda f: files.append(f.size),
        boundary=b"b",
        config=config,
    )
    step = step or len(body)
    for i in range(0, len(body), step):
        parser.write(body[i : i + step])
    parser.finalize()
    return fields, files


# --- positive: at the limit, and everything a limit does not cover ---


@pytest.mark.parametrize("step", [0, 1, 7])
def test_exactly_at_both_limits(step: int) -> None:
    config = {"MAX_FIELDS": 2, "MAX_FIELD_SIZE": 5}
    assert _parse([_part(b"a", b"1234"), _part(b"b", b"5678")], config, step) == ([b"1234", b"5678"], [])


def test_files_are_not_counted_or_size_limited() -> None:
    parts = [_part(b"f", b"x" * 100, filename=b"f.bin"), _part(b"a", b"1"), _part(b"g", b"y" * 100, filename=b"g")]
    assert _parse(parts, {"MAX_FIELDS": 1, "MAX_FIELD_SIZE": 2}) == ([b"1"], [100, 100])


def test_no_limits_by_default() -> None:
    fields, _ = _parse([_part(b"a", b"x" * 100_000)] * 50, {})
    assert len(fields) == 50


# --- negative ---


@pytest.mark.parametrize("step", [0, 1])
@pytest.mark.parametrize(
    ("parts", "config"),
    [
        ([_part(b"a", b"1"), _part(b"b", b"2")], {"MAX_FIELDS": 1}),
        ([_part(b"a", b"1")], {"MAX_FIELDS": 0}),
        ([_part(b"a", b"12345")], {"MAX_FIELD_SIZE": 5}),  # name and value count together
        ([_part(b"longname", b"")], {"MAX_FIELD_SIZE": 5}),
        # The encoded size is what is limited.
        ([_part(b"a", b"MTIzNA==", extra=b"Content-Transfer-Encoding: base64\r\n")], {"MAX_FIELD_SIZE": 6}),
    ],
)
def test_over_a_limit_is_rejected(parts: list[bytes], config: dict[str, Any], step: int) -> None:
    with pytest.raises(FormParserError):
        _parse(parts, config, step)


@pytest.mark.parametrize("key", ["MAX_FIELDS", "MAX_FIELD_SIZE"])
@pytest.mark.parametrize("bad", [-1, float("nan"), "10", None])
def test_invalid_limit_is_refused_up_front(key: str, bad: Any) -> None:
    with pytest.raises(ValueError):
        _parse([], {key: bad})
