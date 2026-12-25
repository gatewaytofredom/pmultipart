# Benchmarks by version

Every commit on `main` that changes the code was built as a release wheel and timed with the same
`benches/bench_local.py`, on Python 3.12 against python-multipart 0.0.37. Each cell is the median over
rounds in which the versions were interleaved, and reads `pmultipart time (times faster than the
reference)`. 0.1.1 is the last row of each table.

## x86-64 (i5-12400, Linux; 31 rounds, pinned to one core)

| Version | 100-field Querystring x500 | 10MB Multipart (64KB chunks) | 50-part Multipart x200 | parse_options_header x20k |
|---|---:|---:|---:|---:|
| 0.1.0 | 7.02 ms (2.94x) | 0.49 ms (6.51x) | 2.57 ms (14.53x) | 9.77 ms (7.26x) |
| after #6: Track quote and escape state when splitting header parameters | 6.86 ms (3.01x) | 0.51 ms (6.16x) | 2.49 ms (14.96x) | 9.97 ms (7.15x) |
| after #7: Strip repeated Windows drive prefixes from upload filenames | 6.80 ms (3.04x) | 0.50 ms (6.32x) | 2.48 ms (15.06x) | 10.00 ms (7.10x) |
| after #8: End a header-only part at the delimiter that follows it | 6.81 ms (3.02x) | 0.50 ms (6.54x) | 2.54 ms (14.73x) | 9.82 ms (7.23x) |
| after #9: Reject a bare LF inside a part header value | 6.81 ms (3.06x) | 0.49 ms (6.55x) | 2.67 ms (14.01x) | 9.79 ms (7.25x) |
| after #10: Apply MAX_FIELDS and MAX_FIELD_SIZE to multipart forms | 6.74 ms (3.05x) | 0.48 ms (6.56x) | 2.65 ms (14.01x) | 9.89 ms (7.16x) |

## Apple M4 (macOS; 7 rounds)

| Version | 100-field Querystring x500 | 10MB Multipart (64KB chunks) | 50-part Multipart x200 | parse_options_header x20k |
|---|---:|---:|---:|---:|
| 0.1.0 | 4.14 ms (3.18x) | 0.23 ms (1.87x) | 1.52 ms (13.93x) | 6.86 ms (6.00x) |
| after #6: Track quote and escape state when splitting header parameters | 4.17 ms (3.19x) | 0.23 ms (1.87x) | 1.52 ms (14.05x) | 7.09 ms (5.77x) |
| after #7: Strip repeated Windows drive prefixes from upload filenames | 4.14 ms (3.21x) | 0.23 ms (1.83x) | 1.53 ms (13.84x) | 7.11 ms (5.83x) |
| after #8: End a header-only part at the delimiter that follows it | 4.17 ms (3.18x) | 0.23 ms (1.87x) | 1.53 ms (13.86x) | 7.15 ms (5.75x) |
| after #9: Reject a bare LF inside a part header value | 4.14 ms (3.19x) | 0.23 ms (1.83x) | 1.57 ms (13.55x) | 7.12 ms (5.72x) |
| after #10: Apply MAX_FIELDS and MAX_FIELD_SIZE to multipart forms | 4.19 ms (3.18x) | 0.23 ms (1.87x) | 1.57 ms (13.62x) | 7.22 ms (5.72x) |

## Framework uploads

`benches/bench_frameworks.py`, median of 25 requests, with Starlette 1.11.2, FastAPI 0.168.4,
Gradio 6.34.0 and python-multipart 0.0.37. Each cell is `python-multipart time → pmultipart time (ratio)`.

| Upload | 0.1.0, x86-64 | 0.1.1, x86-64 | 0.1.0, M4 | 0.1.1, M4 |
|---|---:|---:|---:|---:|
| Starlette 10 MB upload, 64 KB pieces | 20.21 → 18.20 ms (1.11x) | 20.04 → 18.82 ms (1.06x) | 13.09 → 12.13 ms (1.08x) | 12.94 → 12.08 ms (1.07x) |
| Starlette 10 MB upload, one piece | 21.86 → 21.16 ms (1.03x) | 21.12 → 21.42 ms (0.99x) | 4.72 → 4.13 ms (1.14x) | 4.74 → 4.07 ms (1.17x) |
| FastAPI 5 MB upload, 64 KB pieces | 10.50 → 9.81 ms (1.07x) | 10.69 → 9.88 ms (1.08x) | 6.88 → 6.44 ms (1.07x) | 6.89 → 6.29 ms (1.09x) |
| FastAPI 5 MB upload, one piece | 8.23 → 7.99 ms (1.03x) | 8.60 → 7.76 ms (1.11x) | 2.82 → 2.46 ms (1.15x) | 2.77 → 2.43 ms (1.14x) |
| Gradio 10 MB upload, 64 KB pieces | 40.97 → 39.38 ms (1.04x) | 42.91 → 42.21 ms (1.02x) | 23.29 → 22.36 ms (1.04x) | 23.39 → 22.50 ms (1.04x) |
| Gradio 10 MB upload, one piece | 39.33 → 39.27 ms (1.00x) | 39.71 → 36.83 ms (1.08x) | 13.05 → 12.39 ms (1.05x) | 13.06 → 12.44 ms (1.05x) |
