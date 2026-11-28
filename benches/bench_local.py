from __future__ import annotations

import statistics
import time
from typing import Any

import pmultipart.multipart as pm_mp
import python_multipart.multipart as ref_mp


def _bench(fn: Any, runs: int = 5) -> float:
    fn()
    times: list[float] = []
    for _ in range(runs):
        t0 = time.perf_counter()
        fn()
        times.append(time.perf_counter() - t0)
    return statistics.median(times)


def main() -> None:
    boundary = b"----WebKitFormBoundary7MA4YWxkTrZu0gW"
    chunk_body = b"A" * (10 * 1024 * 1024)
    mp_payload = (
        b"--" + boundary + b"\r\n"
        b'Content-Disposition: form-data; name="file"; filename="big.bin"\r\n'
        b"Content-Type: application/octet-stream\r\n\r\n" + chunk_body + b"\r\n--" + boundary + b"--\r\n"
    )
    chunks = [mp_payload[i : i + 65536] for i in range(0, len(mp_payload), 65536)]

    def run_mp(mod: Any) -> None:
        p = mod.MultipartParser(boundary, {"on_part_data": lambda _d, _s, _e: None})
        for c in chunks:
            p.write(c)
        p.finalize()

    t_ref_mp = _bench(lambda: run_mp(ref_mp))
    t_pm_mp = _bench(lambda: run_mp(pm_mp))
    print(
        f"10MB Multipart (64KB chunks): ref={t_ref_mp * 1000:.2f}ms  "
        f"pmultipart={t_pm_mp * 1000:.2f}ms  speedup={t_ref_mp / t_pm_mp:.2f}x"
    )

    # Many-field multipart (50 fields)
    many_parts = (
        b"".join(
            b"--"
            + boundary
            + b'\r\nContent-Disposition: form-data; name="f'
            + str(i).encode()
            + b'"\r\n\r\nval'
            + str(i).encode()
            + b"\r\n"
            for i in range(50)
        )
        + b"--"
        + boundary
        + b"--\r\n"
    )

    def run_many(mod: Any) -> None:
        for _ in range(200):
            p = mod.MultipartParser(
                boundary,
                {
                    "on_header_field": lambda _d, _s, _e: None,
                    "on_header_value": lambda _d, _s, _e: None,
                    "on_part_data": lambda _d, _s, _e: None,
                },
            )
            p.write(many_parts)
            p.finalize()

    t_ref_many = _bench(lambda: run_many(ref_mp))
    t_pm_many = _bench(lambda: run_many(pm_mp))
    print(
        f"50-part Multipart x200:       ref={t_ref_many * 1000:.2f}ms  "
        f"pmultipart={t_pm_many * 1000:.2f}ms  speedup={t_ref_many / t_pm_many:.2f}x"
    )

    # parse_options_header
    hdr = 'form-data; name="field"; filename="example.png"'

    def run_opt(mod: Any) -> None:
        for _ in range(20000):
            mod.parse_options_header(hdr)

    t_ref_opt = _bench(lambda: run_opt(ref_mp))
    t_pm_opt = _bench(lambda: run_opt(pm_mp))
    print(
        f"parse_options_header x20k:    ref={t_ref_opt * 1000:.2f}ms  "
        f"pmultipart={t_pm_opt * 1000:.2f}ms  speedup={t_ref_opt / t_pm_opt:.2f}x"
    )

    # QuerystringParser
    qs = b"&".join(f"key{i}=value{i}".encode() for i in range(100))

    def run_qs(mod: Any) -> None:
        for _ in range(500):
            p = mod.QuerystringParser(
                {"on_field_name": lambda _d, _s, _e: None, "on_field_data": lambda _d, _s, _e: None}
            )
            p.write(qs)
            p.finalize()

    t_ref_qs = _bench(lambda: run_qs(ref_mp))
    t_pm_qs = _bench(lambda: run_qs(pm_mp))
    print(
        f"100-field Querystring x500:   ref={t_ref_qs * 1000:.2f}ms  "
        f"pmultipart={t_pm_qs * 1000:.2f}ms  speedup={t_ref_qs / t_pm_qs:.2f}x"
    )


if __name__ == "__main__":
    main()
