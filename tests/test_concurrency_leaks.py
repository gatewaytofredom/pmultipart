from __future__ import annotations

import concurrent.futures
import tracemalloc

from pmultipart.multipart import MultipartParser, QuerystringParser, parse_options_header


def _worker(iterations: int) -> int:
    boundary = b"benchbound"
    payload = (
        b"--benchbound\r\n"
        b'Content-Disposition: form-data; name="f1"\r\n\r\n'
        b"value1\r\n"
        b"--benchbound\r\n"
        b'Content-Disposition: form-data; name="file"; filename="a.bin"\r\n'
        b"Content-Type: application/octet-stream\r\n\r\n" + (b"X" * 256) + b"\r\n--benchbound--\r\n"
    )
    count = 0
    for _ in range(iterations):
        p = MultipartParser(boundary, {"on_part_data": lambda _d, s, e: None})
        p.write(payload)
        p.finalize()
        qp = QuerystringParser({"on_field_data": lambda _d, s, e: None})
        qp.write(b"a=1&b=2&c=3")
        qp.finalize()
        parse_options_header('multipart/form-data; boundary="benchbound"')
        count += 1
    return count


def test_multithreaded_hammer() -> None:
    with concurrent.futures.ThreadPoolExecutor(max_workers=8) as pool:
        futures = [pool.submit(_worker, 500) for _ in range(8)]
        results = [f.result() for f in futures]
    assert results == [500] * 8


def test_no_memory_leak_tracemalloc() -> None:
    # Warmup
    _worker(200)

    tracemalloc.start()
    snap1 = tracemalloc.take_snapshot()
    _worker(5000)
    snap2 = tracemalloc.take_snapshot()
    tracemalloc.stop()

    diff = snap2.compare_to(snap1, "lineno")
    total_growth = sum(stat.size_diff for stat in diff)
    # 5000 * 3 operations = 15,000+ parser runs; growth must be negligible (< 512 KB)
    assert total_growth < 512 * 1024, f"Unexpected memory growth: {total_growth} bytes"
