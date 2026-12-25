"""Where one Content-Disposition / Content-Type parameter ends and the next begins.

Regression tests for gatewaytofredom/pmultipart#1 (GHSA-2mhv-3mch-9wvq upstream).
"""

from __future__ import annotations

import io

import pytest
from hypothesis import given, settings
from hypothesis import strategies as st
from pmultipart import parse_form
from pmultipart.exceptions import FormParserError
from pmultipart.multipart import Field, File, parse_options_header

BS = "\\"


def _quote(value: str) -> str:
    """Encode a value as an RFC 9110 quoted-string."""
    return '"' + value.replace(BS, BS + BS).replace('"', BS + '"') + '"'


def _parse(disposition: str, payload: bytes = b"payload") -> tuple[list[Field], list[File]]:
    fields: list[Field] = []
    files: list[File] = []
    body = b"--B\r\nContent-Disposition: " + disposition.encode("latin-1") + b"\r\n\r\n" + payload + b"\r\n--B--\r\n"
    parse_form({"Content-Type": b"multipart/form-data; boundary=B"}, io.BytesIO(body), fields.append, files.append)
    return fields, files


# --- positive: well-formed headers give exactly the parameters that were sent ---


@pytest.mark.parametrize(
    ("header", "expected"),
    [
        ('form-data; name="a"; filename="b.txt"', {b"name": b"a", b"filename": b"b.txt"}),
        ("form-data; name=a; filename=b.txt", {b"name": b"a", b"filename": b"b.txt"}),
        ('form-data;name="a";filename="b.txt"', {b"name": b"a", b"filename": b"b.txt"}),
        ('form-data ;\t name = "a" ;\t', {b"name": b"a", b"": b""}),
        ('form-data; NAME="A"', {b"name": b"A"}),
        ('form-data; name=""', {b"name": b""}),
        ('form-data; name="a;b=c"', {b"name": b"a;b=c"}),
        (r'form-data; name="say \"hi\""', {b"name": b'say "hi"'}),
        (r'form-data; name="a\\b"', {b"name": rb"a\b"}),
        (r'form-data; name="end\\"; filename="f"', {b"name": b"end\\", b"filename": b"f"}),
        (r'form-data; name="two\\\\"; filename="f"', {b"name": b"two\\\\", b"filename": b"f"}),
        (r'form-data; name="q\\\""; filename="f"', {b"name": b'q\\"', b"filename": b"f"}),
        (r'form-data; name="a\";b"; filename="f"', {b"name": b'a";b', b"filename": b"f"}),
        (r'form-data; name="a"; filename="C:\fakepath\t.txt"', {b"name": b"a", b"filename": b"t.txt"}),
        ('form-data; name="caf\xe9"', {b"name": b"caf\xe9"}),
    ],
)
def test_wellformed_header(header: str, expected: dict[bytes, bytes]) -> None:
    assert parse_options_header(header) == (b"form-data", expected)
    assert parse_options_header(header.encode("latin-1")) == (b"form-data", expected)


def test_boundary_after_a_value_ending_in_a_backslash() -> None:
    header = r'multipart/form-data; charset="x\\"; boundary=abc'
    assert parse_options_header(header) == (b"multipart/form-data", {b"charset": b"x\\", b"boundary": b"abc"})


# --- negative: text inside a quoted value never becomes a parameter of its own ---


@pytest.mark.parametrize(
    "header",
    [
        r'form-data; name="safe\\"; filename="x;name=role;z"',
        r'form-data; name="safe\\\\"; filename="x;name=role;z"',
        r'form-data; name="safe"; filename="x\\;name=role;z"',
        r'form-data; name="safe"; filename="x\";name=role;z"',
        r'form-data; name="safe"; filename="x\\\";name=role;z"',
        'form-data; name="safe"; filename="x;name=role;z"',
        'form-data; name="safe"; filename="unterminated;name=role',
    ],
)
def test_quoted_text_cannot_override_name(header: str) -> None:
    _, params = parse_options_header(header)
    assert params[b"name"].startswith(b"safe")
    assert set(params) == {b"name", b"filename"}


def test_filed_reproduction_stays_a_file_part() -> None:
    fields, files = _parse(r'form-data; name="safe\\"; filename="x;name=role;z"')
    assert fields == []
    assert [(f.field_name, f.file_name) for f in files] == [(b"safe\\", b"x;name=role;z")]


def test_name_hidden_inside_filename_does_not_satisfy_the_name_requirement() -> None:
    with pytest.raises(FormParserError):
        _parse(r'form-data; filename="a\\"; x="; name=role"')


@pytest.mark.parametrize("key", ["name*", "name*0", "filename*"])
def test_extended_parameters_are_ignored(key: str) -> None:
    _, params = parse_options_header(f"form-data; name=\"a\"; {key}=utf-8''role")
    assert params == {b"name": b"a"}


# --- properties ---

# Latin-1 minus CR, LF and NUL, weighted towards the characters that drive the splitter.
_HOSTILE = st.sampled_from([BS, '"', ";", "=", " ", "\t", "*", ":", "a", "n", "\xe9"])
_VALUE = st.text(
    alphabet=st.one_of(_HOSTILE, st.characters(min_codepoint=1, max_codepoint=255, blacklist_characters="\r\n")),
    max_size=24,
)


@given(name=_VALUE, filename=_VALUE)
@settings(max_examples=1500, deadline=None)
def test_any_quoted_value_round_trips(name: str, filename: str) -> None:
    # Full Windows paths are deliberately shortened to their last component (IE6 workaround).
    if filename[1:3] == ":" + BS or filename[:2] == BS + BS:
        return
    header = f"form-data; name={_quote(name)}; filename={_quote(filename)}"
    assert parse_options_header(header) == (
        b"form-data",
        {b"name": name.encode("latin-1"), b"filename": filename.encode("latin-1")},
    )


@given(header=st.lists(st.sampled_from([BS, '"', ";", "=", " ", "a", "name", "filename", "*"]), max_size=30))
@settings(max_examples=3000, deadline=None)
def test_matches_python_multipart_on_hostile_input(header: list[str]) -> None:
    reference = pytest.importorskip("python_multipart")
    version = tuple(int(part) for part in reference.__version__.split(".")[:3])
    if version < (0, 0, 35):
        pytest.skip("python-multipart below 0.0.35 has the same quoting bug")
    raw = "form-data; " + "".join(header)
    assert parse_options_header(raw) == reference.multipart.parse_options_header(raw)
