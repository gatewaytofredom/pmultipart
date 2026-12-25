# Benchmarks by version

Every commit on `main` that changes the code was built as a release wheel and timed with the same
`benches/bench_local.py`, on Python 3.12 against python-multipart 0.0.37. Each cell is the median over rounds in which
the versions were interleaved, and reads `this library's time (times faster than the reference)`.
0.1.1 is the last row of each table.

The x86-64 machine is a desktop in use. Its 10 MB case ranges from 0.49 to 0.67 ms here,
including between commits that do not touch the parser, so treat differences in that column as noise.

## x86-64 (i5-12400, Linux; 31 rounds, pinned to one core)

| Version | 100-field Querystring x500 | 10MB Multipart (64KB chunks) | 50-part Multipart x200 | parse_options_header x20k |
|---|---:|---:|---:|---:|
| 0.1.0 | 7.08 ms (2.94x) | 0.67 ms (4.96x) | 2.58 ms (14.64x) | 9.90 ms (7.30x) |
| after #6: Track quote and escape state when splitting header parameters | 6.87 ms (3.07x) | 0.49 ms (6.73x) | 2.49 ms (15.09x) | 10.12 ms (7.04x) |
| after #7: Strip repeated Windows drive prefixes from upload filenames | 6.87 ms (3.07x) | 0.53 ms (6.25x) | 2.51 ms (15.06x) | 10.23 ms (7.09x) |
| after #8: End a header-only part at the delimiter that follows it | 6.92 ms (3.04x) | 0.51 ms (6.33x) | 2.54 ms (14.87x) | 10.02 ms (7.21x) |
| after #9: Reject a bare LF inside a part header value | 6.89 ms (3.10x) | 0.60 ms (5.67x) | 2.70 ms (14.06x) | 10.07 ms (7.18x) |
| after #10: Apply MAX_FIELDS and MAX_FIELD_SIZE to multipart forms | 6.85 ms (3.05x) | 0.61 ms (5.48x) | 2.69 ms (14.16x) | 10.01 ms (7.19x) |
| after #12: Upgrade PyO3 to 0.29.3 | 6.89 ms (3.08x) | 0.54 ms (5.96x) | 2.67 ms (14.35x) | 10.11 ms (7.19x) |

## Apple M4 (macOS; 7 rounds)

| Version | 100-field Querystring x500 | 10MB Multipart (64KB chunks) | 50-part Multipart x200 | parse_options_header x20k |
|---|---:|---:|---:|---:|
| 0.1.0 | 4.13 ms (3.21x) | 0.23 ms (1.87x) | 1.51 ms (14.22x) | 6.78 ms (6.08x) |
| after #6: Track quote and escape state when splitting header parameters | 4.17 ms (3.16x) | 0.23 ms (1.87x) | 1.54 ms (14.03x) | 7.11 ms (5.79x) |
| after #7: Strip repeated Windows drive prefixes from upload filenames | 4.13 ms (3.19x) | 0.23 ms (1.83x) | 1.51 ms (14.20x) | 7.10 ms (5.81x) |
| after #8: End a header-only part at the delimiter that follows it | 4.16 ms (3.17x) | 0.23 ms (1.87x) | 1.56 ms (13.72x) | 6.98 ms (5.88x) |
| after #9: Reject a bare LF inside a part header value | 4.13 ms (3.19x) | 0.24 ms (1.79x) | 1.57 ms (13.66x) | 7.00 ms (5.88x) |
| after #10: Apply MAX_FIELDS and MAX_FIELD_SIZE to multipart forms | 4.21 ms (3.15x) | 0.23 ms (1.87x) | 1.61 ms (13.40x) | 7.09 ms (5.80x) |
| after #12: Upgrade PyO3 to 0.29.3 | 4.20 ms (3.13x) | 0.23 ms (1.87x) | 1.60 ms (13.42x) | 7.10 ms (5.81x) |

## Framework uploads

`benches/bench_frameworks.py`, median of 25 requests, with Starlette 1.11.2, FastAPI 0.168.4,
Gradio 6.34.0 and python-multipart 0.0.37. Each cell is `python-multipart time → pmultipart time (ratio)`.

| Upload | 0.1.0, x86-64 | 0.1.1, x86-64 | 0.1.0, M4 | 0.1.1, M4 |
|---|---:|---:|---:|---:|
| Starlette 10 MB upload, 64 KB pieces | 20.76 → 18.43 ms (1.13x) | 20.74 → 19.49 ms (1.06x) | 12.99 → 12.02 ms (1.08x) | 13.01 → 12.12 ms (1.07x) |
| Starlette 10 MB upload, one piece | 22.91 → 23.10 ms (0.99x) | 21.96 → 21.04 ms (1.04x) | 4.67 → 4.08 ms (1.14x) | 4.68 → 4.05 ms (1.15x) |
| FastAPI 5 MB upload, 64 KB pieces | 11.72 → 10.96 ms (1.07x) | 10.35 → 9.44 ms (1.10x) | 6.93 → 6.26 ms (1.11x) | 6.94 → 6.50 ms (1.07x) |
| FastAPI 5 MB upload, one piece | 8.65 → 8.37 ms (1.03x) | 7.79 → 7.33 ms (1.06x) | 2.82 → 2.46 ms (1.15x) | 2.80 → 2.46 ms (1.14x) |
| Gradio 10 MB upload, 64 KB pieces | 42.64 → 41.09 ms (1.04x) | 42.67 → 41.10 ms (1.04x) | 23.42 → 22.65 ms (1.03x) | 23.52 → 22.63 ms (1.04x) |
| Gradio 10 MB upload, one piece | 37.34 → 36.91 ms (1.01x) | 38.05 → 37.79 ms (1.01x) | 13.06 → 12.41 ms (1.05x) | 13.14 → 12.49 ms (1.05x) |
