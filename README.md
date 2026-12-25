# pmultipart

[![PyPI version](https://img.shields.io/pypi/v/pmultipart.svg)](https://pypi.org/project/pmultipart/)
[![Python versions](https://img.shields.io/pypi/pyversions/pmultipart.svg)](https://pypi.org/project/pmultipart/)
[![License](https://img.shields.io/pypi/l/pmultipart.svg)](https://github.com/gatewaytofredom/pmultipart/blob/main/LICENSE)

**Fast streaming multipart and form-data parser for Python.**

`pmultipart` is a drop-in replacement for `python-multipart` that eliminates Python regex and byte-scanning bottlenecks in file uploads and form parsing. In parser benchmarks on x86-64 it is up to **14x** faster on forms with many parts and **6.0x** faster on a streamed 10 MB upload (1.9x on Apple M4), with the same API, exceptions and callbacks. A whole upload through a web framework gains much less: see [Benchmarks](#benchmarks).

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

`pmultipart` mirrors the `python_multipart` package layout (`pmultipart.multipart`, `pmultipart.decoders`, `pmultipart.exceptions`) and passes the `python-multipart` 0.0.34 test suite (188/188) and Starlette 1.11.2's form and request tests (214 passed, 2 skipped).

It still differs from `python-multipart` 0.0.37 in these ways:

- Text before the first boundary (a preamble) is rejected instead of skipped.
- Spaces or tabs after the *first* boundary are rejected.
- A boundary containing CR or LF is not refused.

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

Version 0.1.1 against `python-multipart` 0.0.37 on Python 3.12, `benches/bench_local.py`. Times are reference → `pmultipart`.

| Parser workload | x86-64 (`i5-12400`) | Apple M4 |
|---|---|---|
| 10 MB multipart (64 KB chunks) | **6.0x** (3.22 → 0.54 ms) | **1.9x** (0.43 → 0.23 ms) |
| 50-part multipart (×200) | **14.4x** (38.32 → 2.67 ms) | **13.4x** (21.47 → 1.60 ms) |
| `parse_options_header` (×20k) | **7.2x** (72.72 → 10.11 ms) | **5.8x** (41.22 → 7.10 ms) |
| 100-field querystring (×500) | **3.1x** (21.25 → 6.89 ms) | **3.1x** (13.16 → 4.20 ms) |

Whole uploads through a framework (`benches/bench_frameworks.py`) include request handling and writing the file, which dominate, so the gain is at most 1.15x:

| Upload | x86-64 (`i5-12400`) | Apple M4 |
|---|---:|---:|
| Starlette 10 MB upload, 64 KB pieces | 1.06x | 1.07x |
| Starlette 10 MB upload, one piece | 1.04x | 1.15x |
| FastAPI 5 MB upload, 64 KB pieces | 1.10x | 1.07x |
| FastAPI 5 MB upload, one piece | 1.06x | 1.14x |
| Gradio 10 MB upload, 64 KB pieces | 1.04x | 1.04x |
| Gradio 10 MB upload, one piece | 1.01x | 1.05x |

[BENCHMARKS.md](https://github.com/gatewaytofredom/pmultipart/blob/main/BENCHMARKS.md) has the figures for every version.

---

## Under the Hood

- **Zero external runtime dependencies:** Built in Rust with PyO3 (`cp39-abi3` limited API). The published wheels are for standard CPython; free-threaded Python 3.14t builds from source (`gil_used = false`), and 3.13t is not supported.
- **Runtime SIMD dispatch:** AVX2 (32 B/iter) and SSE2 (16 B/iter) on x86-64, 64 B/iter 4x-unrolled NEON on ARM64, plus a pure scalar fallback.
- **PEP 561 typed:** Ships with `py.typed` and `.pyi` stubs verified with `mypy --strict` and `stubtest`.
- **Battle-tested:** Verified with Hypothesis property-based fuzzing, Rust SIMD alignment tests across offsets `0..32`, `abi3audit --strict`, and Starlette's form tests.
