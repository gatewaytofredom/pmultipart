# pmultipart

[![PyPI version](https://img.shields.io/pypi/v/pmultipart.svg)](https://pypi.org/project/pmultipart/)
[![Python versions](https://img.shields.io/pypi/pyversions/pmultipart.svg)](https://pypi.org/project/pmultipart/)
[![License](https://img.shields.io/pypi/l/pmultipart.svg)](https://github.com/gatewaytofredom/pmultipart/blob/main/LICENSE)

**Fast streaming multipart and form-data parser for Python.**

`pmultipart` is a drop-in replacement for `python-multipart` that eliminates Python regex and byte-scanning bottlenecks in file uploads and form parsing. It delivers up to **13.4x** faster multi-part parsing and **6.5x** faster streaming uploads while keeping full API, exception, and callback compatibility with Starlette, FastAPI, and Gradio.

```bash
pip install pmultipart
```

```python
from pmultipart.multipart import MultipartParser, parse_options_header

content_type, params = parse_options_header(b'multipart/form-data; boundary="abc123"')
parser = MultipartParser(params[b"boundary"], {"on_part_data": lambda data, s, e: print(data[s:e])})
parser.write(b"--abc123\r\nContent-Disposition: form-data; name=\"field\"\r\n\r\nhello\r\n--abc123--\r\n")
parser.finalize()
```

---

## Drop-In Compatibility

`pmultipart` mirrors the `python_multipart` package layout (`pmultipart.multipart`, `pmultipart.decoders`, `pmultipart.exceptions`) and passes the full upstream `python-multipart` test suite (188/188 tests) as well as Starlette, FastAPI, and Gradio integration suites.

### Streaming Form Parsing (`FormParser` / `parse_form`)

```python
from io import BytesIO
from pmultipart import parse_form

fields = {}
files = {}

parse_form(
    headers={"Content-Type": "multipart/form-data; boundary=myboundary"},
    input_stream=BytesIO(body),
    on_field=lambda field: fields.__setitem__(field.field_name, field.value),
    on_file=lambda file: files.__setitem__(file.field_name, file.file_name),
)
```

### Decoders (`Base64Decoder` / `QuotedPrintableDecoder`)

```python
from pmultipart.decoders import Base64Decoder

chunks = []
decoder = Base64Decoder(type("Sink", (), {"write": lambda self, b: chunks.append(b) or len(b), "finalize": lambda self: None, "close": lambda self: None})())
decoder.write(b"SGVsbG8gd29ybGQh")
decoder.finalize()
```

---

## Benchmarks

Measured against `python-multipart` v0.0.34 (median of 5 runs):

| Workload | x86-64 (`i5-12400` AVX2) | Apple M4 (ARM64 NEON) |
|---|---|---|
| 10 MB Multipart (64 KB chunks) | **6.52x** faster | **1.89x** faster (0.47 ms → 0.25 ms) |
| 50-part Multipart (×200) | **13.42x** faster | **12.83x** faster (20.65 ms → 1.61 ms) |
| `parse_options_header` (×20k) | **4.62x** faster | **4.41x** faster (32.78 ms → 7.43 ms) |
| 100-field Querystring (×500) | **2.57x** faster | **3.23x** faster (14.11 ms → 4.37 ms) |

End-to-end framework benchmarks (including ASGI/HTTP/`SpooledTemporaryFile` overhead):
- **Starlette** (10 MB upload): 21.84 ms → **13.23 ms** (**1.65x** faster)
- **FastAPI** (5 MB upload via `TestClient`): 13.21 ms → **8.43 ms** (**1.57x** faster)
- **Gradio** (10 MB upload + SHA-256 staging): 24.85 ms → **19.66 ms** (**1.26x** faster)

---

## Under the Hood

- **Zero external runtime dependencies:** Built in Rust with PyO3 (`cp39-abi3` limited API, `gil_used = false` for free-threaded Python 3.13t/3.14t).
- **Runtime SIMD dispatch:** AVX2 (32 B/iter) and SSE2 (16 B/iter) on x86-64, 64 B/iter 4x-unrolled NEON on ARM64, plus a pure scalar fallback.
- **PEP 561 typed:** Ships with `py.typed` and `.pyi` stubs verified with `mypy --strict` and `stubtest`.
- **Battle-tested:** Verified with Hypothesis property-based fuzzing, Rust SIMD alignment tests across offsets `0..32`, `abi3audit --strict`, and downstream integration suites.
