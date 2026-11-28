from __future__ import annotations

import io
import tempfile
from typing import Any

import pmultipart
import pytest
from pmultipart.decoders import Base64Decoder, QuotedPrintableDecoder
from pmultipart.exceptions import (
    DecodeError,
    FormParserError,
    MultipartParseError,
    QuerystringParseError,
)
from pmultipart.multipart import (
    DEFAULT_MAX_HEADER_COUNT,
    DEFAULT_MAX_HEADER_SIZE,
    MAX_BOUNDARY_LENGTH,
    BaseParser,
    Field,
    File,
    FormParser,
    MultipartParser,
    OctetStreamParser,
    QuerystringParser,
    create_form_parser,
    parse_form,
    parse_options_header,
)


def test_boundary_length_limit() -> None:
    MultipartParser(b"a" * MAX_BOUNDARY_LENGTH)
    with pytest.raises(FormParserError):
        MultipartParser(b"a" * (MAX_BOUNDARY_LENGTH + 1))


def test_bad_start_boundary_offset() -> None:
    p = MultipartParser(b"abc")
    with pytest.raises(MultipartParseError) as exc_info:
        p.write(b"--abd\r\n")
    assert exc_info.value.offset == 4


def test_header_count_and_size_limits() -> None:
    p = MultipartParser(b"b", max_header_count=2)
    p.write(b"--b\r\nH1: v1\r\nH2: v2\r\n")
    with pytest.raises(MultipartParseError) as exc_info:
        p.write(b"H3: v3\r\n")
    assert exc_info.value.offset == 0

    p2 = MultipartParser(b"b", max_header_size=10)
    with pytest.raises(MultipartParseError):
        p2.write(b"--b\r\nHeaderName: val\r\n")

    assert DEFAULT_MAX_HEADER_COUNT == 8
    assert DEFAULT_MAX_HEADER_SIZE == 4224


def test_invalid_header_token_chars_and_zero_length() -> None:
    for bad in (b" ", b"\x00", b"\n", b"\x1f", b"(", b"/"):
        p = MultipartParser(b"b")
        with pytest.raises(MultipartParseError) as exc_info:
            p.write(b"--b\r\nBad" + bad + b"Header: v\r\n")
        assert exc_info.value.offset == 8

    p0 = MultipartParser(b"b")
    with pytest.raises(MultipartParseError) as exc_info:
        p0.write(b"--b\r\n: val\r\n")
    assert exc_info.value.offset == 5


def test_single_byte_chunks_and_lookbehind_recovery() -> None:
    boundary = b"bound123"
    # Part data contains partial boundary prefix "\r\n--bound12" followed by "X" (not "3")
    body = b'--bound123\r\nContent-Disposition: form-data; name="a"\r\n\r\nhello\r\n--bound12Xworld\r\n--bound123--\r\n'
    chunks_data: list[bytes] = []
    ended = False

    def on_part_data(d: bytes, s: int, e: int) -> None:
        chunks_data.append(bytes(d[s:e]))

    def on_end() -> None:
        nonlocal ended
        ended = True

    p = MultipartParser(boundary, {"on_part_data": on_part_data, "on_end": on_end})
    for idx in range(len(body)):
        p.write(body[idx : idx + 1])
    p.finalize()
    assert ended
    assert b"".join(chunks_data) == b"hello\r\n--bound12Xworld"


def test_boundary_padding() -> None:
    parts: list[bytes] = []
    p = MultipartParser(b"b", {"on_part_data": lambda d, s, e: parts.append(bytes(d[s:e]))})
    p.write(b"--b\r\nH: v\r\n\r\npart1\r\n--b  \t \r\nH: v\r\n\r\npart2\r\n--b--\r\n")
    assert b"".join(parts) == b"part1part2"

    p_bad = MultipartParser(b"b")
    with pytest.raises(MultipartParseError):
        p_bad.write(b"--b\r\nH: v\r\n\r\npart1\r\n--b  X\r\n")


def test_querystring_semicolon_and_strict() -> None:
    fields: list[tuple[bytes, bytes | None]] = []
    name_buf: list[bytes] = []
    val_buf: list[bytes] = []
    has_val = False

    def on_name(d: bytes, s: int, e: int) -> None:
        name_buf.append(bytes(d[s:e]))

    def on_data(d: bytes, s: int, e: int) -> None:
        nonlocal has_val
        has_val = True
        val_buf.append(bytes(d[s:e]))

    def on_end_field() -> None:
        nonlocal has_val
        fields.append((b"".join(name_buf), b"".join(val_buf) if has_val else None))
        name_buf.clear()
        val_buf.clear()
        has_val = False

    qp = QuerystringParser({"on_field_name": on_name, "on_field_data": on_data, "on_field_end": on_end_field})
    qp.write(b"&a=1;2&bare&b=&")
    qp.finalize()
    assert fields == [(b"a", b"1;2"), (b"bare", None), (b"b", None)]

    qp_strict = QuerystringParser(strict_parsing=True)
    with pytest.raises(QuerystringParseError) as exc_info:
        qp_strict.write(b"bare&a=1")
    assert exc_info.value.offset == 0


def test_max_size_and_types() -> None:
    for bad_size in (0, -1, -0.5, float("nan")):
        with pytest.raises(ValueError):
            MultipartParser(b"b", max_size=bad_size)
        with pytest.raises(ValueError):
            QuerystringParser(max_size=bad_size)
        with pytest.raises(ValueError):
            OctetStreamParser(max_size=bad_size)

    p = MultipartParser(b"b")
    assert isinstance(p, BaseParser)
    with pytest.raises(TypeError):
        p.write("not bytes")  # type: ignore[arg-type]

    # bytearray input accepted
    ba = bytearray(b"--b\r\nH: v\r\n\r\nhi\r\n--b--\r\n")
    assert p.write(ba) == len(ba)

    # state enum identity & writable max_size
    from pmultipart.multipart import MultipartState, QuerystringState

    assert p.state is MultipartState.END
    p.max_size = 100
    assert p.max_size == 100
    qp = QuerystringParser()
    assert qp.state is QuerystringState.BEFORE_FIELD
    qp.max_size = 50
    assert qp.max_size == 50
    osp = OctetStreamParser()
    osp.max_size = 25
    assert osp.max_size == 25


def test_parse_options_header_edge_cases() -> None:
    assert parse_options_header(None) == (b"", {})
    assert parse_options_header("") == (b"", {})
    assert parse_options_header("TEXT/PLAIN; charset=UTF-8") == (b"text/plain", {b"charset": b"UTF-8"})
    assert parse_options_header(b'form-data; name="a;b"; filename="C:\\fakepath\\test.txt"; filename*=utf-8\'\'x') == (
        b"form-data",
        {b"name": b"a;b", b"filename": b"test.txt"},
    )
    # NBSP is not trimmed (only space and tab)
    assert parse_options_header("text/plain\xa0") == (b"text/plain\xa0", {})


def test_decoders_errors_and_splits() -> None:
    out = io.BytesIO()
    b64 = Base64Decoder(out)
    b64.write(b"Zm9v")
    b64.write(b"Ym")
    b64.write(b"Fy")
    b64.finalize()
    assert out.getvalue() == b"foobar"

    b64_err = Base64Decoder(io.BytesIO())
    b64_err.write(b"Zm9")
    with pytest.raises(DecodeError):
        b64_err.finalize()

    out2 = io.BytesIO()
    qp = QuotedPrintableDecoder(out2)
    qp.write(b"hello=")
    qp.write(b"\r\nworld=21")
    qp.finalize()
    assert out2.getvalue() == b"helloworld!"


def test_form_parser_and_parse_form() -> None:
    fields: list[Field] = []
    files: list[File] = []

    body = (
        b"--myb\r\n"
        b'Content-Disposition: form-data; name="user"\r\n\r\n'
        b"alice\r\n"
        b"--myb\r\n"
        b'Content-Disposition: form-data; name="upload"; filename="hello.txt"\r\n'
        b"Content-Type: text/plain\r\n\r\n"
        b"file-content\r\n"
        b"--myb--\r\n"
    )
    headers: dict[str, Any] = {
        "Content-Type": "multipart/form-data; boundary=myb",
        "Content-Length": str(len(body)),
    }
    parse_form(headers, io.BytesIO(body), fields.append, files.append, chunk_size=7)

    assert len(fields) == 1
    assert fields[0].field_name == b"user"
    assert fields[0].value == b"alice"
    assert len(files) == 1
    assert files[0].file_name == b"hello.txt"
    assert files[0].field_name == b"upload"
    files[0].file_object.seek(0)
    assert files[0].file_object.read() == b"file-content"

    # Disk flush test
    with tempfile.TemporaryDirectory() as tmpdir:
        f = File(b"big.bin", b"up", config={"UPLOAD_DIR": tmpdir, "MAX_MEMORY_FILE_SIZE": 4})
        f.write(b"123456")
        assert not f.in_memory
        f.finalize()
        f.close()

    # Top-level exports
    assert pmultipart.__version__ == "0.0.34"
    fp = create_form_parser({"Content-Type": b"application/x-www-form-urlencoded"}, fields.append, files.append)
    assert isinstance(fp, FormParser)
    fp.write(b"k=v")
    fp.finalize()
    assert fields[-1] == Field.from_value(b"k", b"v")
