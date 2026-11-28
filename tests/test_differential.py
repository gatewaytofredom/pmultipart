from __future__ import annotations

import io
from typing import Any

import pmultipart.decoders as pm_decoders
import pmultipart.exceptions as pm_exc
import pmultipart.multipart as pm_mp
import python_multipart.decoders as ref_decoders
import python_multipart.exceptions as ref_exc
import python_multipart.multipart as ref_mp
from hypothesis import given, settings
from hypothesis import strategies as st


def _run_multipart(
    mod: Any, boundary: bytes, chunks: list[bytes]
) -> tuple[list[tuple[Any, ...]], type | None, int | None]:
    events: list[tuple[Any, ...]] = []
    cbs: dict[str, Any] = {
        "on_part_begin": lambda: events.append(("part_begin",)),
        "on_part_data": lambda d, s, e: events.append(("part_data", bytes(d[s:e]))),
        "on_part_end": lambda: events.append(("part_end",)),
        "on_header_begin": lambda: events.append(("header_begin",)),
        "on_header_field": lambda d, s, e: events.append(("header_field", bytes(d[s:e]))),
        "on_header_value": lambda d, s, e: events.append(("header_value", bytes(d[s:e]))),
        "on_header_end": lambda: events.append(("header_end",)),
        "on_headers_finished": lambda: events.append(("headers_finished",)),
        "on_end": lambda: events.append(("end",)),
    }
    parser = mod.MultipartParser(boundary, callbacks=cbs)
    try:
        for chunk in chunks:
            parser.write(chunk)
        parser.finalize()
    except Exception as exc:
        return events, type(exc).__name__, getattr(exc, "offset", None)
    return events, None, None


def _merge_data_events(events: list[tuple[Any, ...]]) -> list[tuple[Any, ...]]:
    merged: list[tuple[Any, ...]] = []
    for ev in events:
        if (
            merged
            and ev[0] in ("part_data", "header_field", "header_value", "field_name", "field_data")
            and merged[-1][0] == ev[0]
        ):
            merged[-1] = (ev[0], merged[-1][1] + ev[1])
        else:
            merged.append(ev)
    return merged


def _split_bytes(data: bytes, cuts: list[int]) -> list[bytes]:
    if not data:
        return [b""]
    pts = sorted({c % (len(data) + 1) for c in cuts})
    if 0 not in pts:
        pts.insert(0, 0)
    if len(data) not in pts:
        pts.append(len(data))
    return [data[pts[i] : pts[i + 1]] for i in range(len(pts) - 1)]


@given(
    boundary=st.from_regex(r"[A-Za-z0-9_]{4,24}", fullmatch=True).map(lambda s: s.encode("ascii")),
    parts=st.lists(
        st.tuples(
            st.from_regex(r"[a-z]{1,12}", fullmatch=True).map(lambda s: s.encode("ascii")),
            st.binary(min_size=0, max_size=256),
        ),
        min_size=1,
        max_size=4,
    ),
    cuts=st.lists(st.integers(min_value=0, max_value=2048), min_size=1, max_size=30),
)
@settings(max_examples=100, deadline=None)
def test_differential_multipart(boundary: bytes, parts: list[tuple[bytes, bytes]], cuts: list[int]) -> None:
    buf = bytearray()
    for name, body in parts:
        buf.extend(b"--" + boundary + b"\r\n")
        buf.extend(b'Content-Disposition: form-data; name="' + name + b'"\r\n')
        buf.extend(b"Content-Type: application/octet-stream\r\n\r\n")
        buf.extend(body + b"\r\n")
    buf.extend(b"--" + boundary + b"--\r\n")
    raw = bytes(buf)
    chunks = _split_bytes(raw, cuts)

    ref_ev, ref_err, ref_off = _run_multipart(ref_mp, boundary, chunks)
    pm_ev, pm_err, pm_off = _run_multipart(pm_mp, boundary, chunks)

    assert _merge_data_events(pm_ev) == _merge_data_events(ref_ev)
    assert pm_err == ref_err
    assert pm_off == ref_off


def _run_querystring(
    mod: Any, chunks: list[bytes], strict: bool
) -> tuple[list[tuple[Any, ...]], str | None, int | None]:
    events: list[tuple[Any, ...]] = []
    cbs: dict[str, Any] = {
        "on_field_start": lambda: events.append(("field_start",)),
        "on_field_name": lambda d, s, e: events.append(("field_name", bytes(d[s:e]))),
        "on_field_data": lambda d, s, e: events.append(("field_data", bytes(d[s:e]))),
        "on_field_end": lambda: events.append(("field_end",)),
        "on_end": lambda: events.append(("end",)),
    }
    parser = mod.QuerystringParser(callbacks=cbs, strict_parsing=strict)
    try:
        for chunk in chunks:
            parser.write(chunk)
        parser.finalize()
    except Exception as exc:
        return events, type(exc).__name__, getattr(exc, "offset", None)
    return events, None, None


@given(
    raw=st.binary(min_size=0, max_size=128),
    cuts=st.lists(st.integers(min_value=0, max_value=256), min_size=1, max_size=20),
    strict=st.booleans(),
)
@settings(max_examples=150, deadline=None)
def test_differential_querystring(raw: bytes, cuts: list[int], strict: bool) -> None:
    chunks = _split_bytes(raw, cuts)
    ref_ev, ref_err, ref_off = _run_querystring(ref_mp, chunks, strict)
    pm_ev, pm_err, pm_off = _run_querystring(pm_mp, chunks, strict)
    assert _merge_data_events(pm_ev) == _merge_data_events(ref_ev)
    assert pm_err == ref_err
    assert pm_off == ref_off


@given(
    val=st.one_of(
        st.none(),
        st.text(alphabet=st.characters(min_codepoint=0, max_codepoint=255), min_size=0, max_size=100),
        st.binary(min_size=0, max_size=100),
    )
)
@settings(max_examples=200, deadline=None)
def test_differential_parse_options_header(val: str | bytes | None) -> None:
    assert pm_mp.parse_options_header(val) == ref_mp.parse_options_header(val)


@given(
    payload=st.binary(min_size=0, max_size=200),
    cuts=st.lists(st.integers(min_value=0, max_value=400), min_size=1, max_size=20),
)
@settings(max_examples=100, deadline=None)
def test_differential_base64_decoder(payload: bytes, cuts: list[int]) -> None:
    import base64

    encoded = base64.b64encode(payload)
    chunks = _split_bytes(encoded, cuts)
    ref_out = io.BytesIO()
    pm_out = io.BytesIO()
    ref_dec = ref_decoders.Base64Decoder(ref_out)
    pm_dec = pm_decoders.Base64Decoder(pm_out)
    for c in chunks:
        ref_dec.write(c)
        pm_dec.write(c)
    ref_dec.finalize()
    pm_dec.finalize()
    assert pm_out.getvalue() == ref_out.getvalue() == payload


@given(
    payload=st.binary(min_size=0, max_size=200),
    cuts=st.lists(st.integers(min_value=0, max_value=600), min_size=1, max_size=20),
)
@settings(max_examples=100, deadline=None)
def test_differential_qp_decoder(payload: bytes, cuts: list[int]) -> None:
    import quopri

    encoded = quopri.encodestring(payload)
    chunks = _split_bytes(encoded, cuts)
    ref_out = io.BytesIO()
    pm_out = io.BytesIO()
    ref_dec = ref_decoders.QuotedPrintableDecoder(ref_out)
    pm_dec = pm_decoders.QuotedPrintableDecoder(pm_out)
    for c in chunks:
        ref_dec.write(c)
        pm_dec.write(c)
    ref_dec.finalize()
    pm_dec.finalize()
    assert pm_out.getvalue() == ref_out.getvalue() == payload


def test_exception_hierarchy_matches() -> None:
    assert issubclass(pm_exc.FormParserError, ValueError)
    assert issubclass(pm_exc.ParseError, pm_exc.FormParserError)
    assert issubclass(pm_exc.MultipartParseError, pm_exc.ParseError)
    assert issubclass(pm_exc.QuerystringParseError, pm_exc.ParseError)
    assert issubclass(pm_exc.DecodeError, pm_exc.ParseError)
    assert issubclass(pm_exc.FileError, pm_exc.FormParserError)
    assert issubclass(pm_exc.FileError, OSError)
    assert pm_exc.ParseError("m", offset=5).offset == ref_exc.ParseError("m", offset=5).offset
