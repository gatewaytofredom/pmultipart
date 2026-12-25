"""End-to-end upload timings in Starlette, FastAPI and Gradio, with each parser swapped in.

    pip install pmultipart python-multipart starlette fastapi gradio httpx
    python benches/bench_frameworks.py

Each request goes through the framework's ASGI app (httpx.ASGITransport), so the figures include
request handling and writing the upload to a temporary file, not only parsing. Every case runs twice:
with the body delivered in 64 KB pieces, as a server such as uvicorn does, and in a single piece.
Parser cost mostly shows in the first; in the second both libraries scan one large buffer.
"""

from __future__ import annotations

import asyncio
import hashlib
import os
import statistics
import tempfile
import time
from collections.abc import AsyncIterator, Callable
from importlib.metadata import version
from typing import Any

os.environ.setdefault("GRADIO_ANALYTICS_ENABLED", "False")
os.environ.setdefault("GRADIO_TEMP_DIR", tempfile.mkdtemp(prefix="bench-gradio-"))

import gradio as gr
import gradio.route_utils
import gradio.routes
import httpx
import pmultipart.exceptions
import pmultipart.multipart
import python_multipart.exceptions
import python_multipart.multipart
import starlette.formparsers
import starlette.requests
from fastapi import FastAPI, File, UploadFile
from starlette.applications import Starlette
from starlette.requests import Request
from starlette.responses import PlainTextResponse
from starlette.routing import Route

PARSERS = {
    "python-multipart": (python_multipart.multipart, python_multipart.exceptions),
    "pmultipart": (pmultipart.multipart, pmultipart.exceptions),
}
ROUNDS = 25
CHUNK_SIZES = {"64 KB pieces": 64 * 1024, "one piece": 1 << 30}
Case = Callable[[int], None]


def use(name: str) -> None:
    """Point every framework module that imported python-multipart at the chosen parser."""
    parser, errors = PARSERS[name]
    starlette.formparsers.multipart = parser
    starlette.formparsers.FormParserError = errors.FormParserError
    starlette.formparsers.parse_options_header = parser.parse_options_header
    starlette.requests.parse_options_header = parser.parse_options_header
    gradio.route_utils.MultipartParser = parser.MultipartParser
    gradio.route_utils.MultipartParseError = errors.MultipartParseError
    gradio.route_utils.parse_options_header = parser.parse_options_header
    gradio.routes.parse_options_header = parser.parse_options_header


def post(app: Any, url: str, field: str, payload: bytes, chunk_size: int) -> httpx.Response:
    """Upload `payload` to the app, handing it the request body `chunk_size` bytes at a time."""
    request = httpx.Request("POST", "http://bench" + url, files={field: ("a.bin", payload)})
    body = request.read()

    async def pieces() -> AsyncIterator[bytes]:
        for start in range(0, len(body), chunk_size):
            yield body[start : start + chunk_size]

    async def send() -> httpx.Response:
        async with httpx.AsyncClient(transport=httpx.ASGITransport(app=app)) as client:
            return await client.post("http://bench" + url, content=pieces(), headers=dict(request.headers))

    return asyncio.run(send())


def starlette_case() -> Case:
    payload = os.urandom(10 * 1024 * 1024)

    async def upload(request: Request) -> PlainTextResponse:
        async with request.form(max_part_size=len(payload) + 1) as form:
            return PlainTextResponse(str(len(await form["file"].read())))

    app = Starlette(routes=[Route("/", upload, methods=["POST"])])

    def run(chunk_size: int) -> None:
        assert post(app, "/", "file", payload, chunk_size).text == str(len(payload))

    return run


def fastapi_case() -> Case:
    payload = os.urandom(5 * 1024 * 1024)
    app = FastAPI()

    @app.post("/")
    async def upload(file: UploadFile = File(...)) -> int:  # noqa: B008
        return len(await file.read())

    def run(chunk_size: int) -> None:
        assert post(app, "/", "file", payload, chunk_size).json() == len(payload)

    return run


def gradio_case() -> Case:
    payload = os.urandom(10 * 1024 * 1024)
    with gr.Blocks() as blocks:
        gr.File()
    blocks.max_file_size = None  # normally set by launch()
    app = gr.routes.App.create_app(blocks)

    def run(chunk_size: int) -> None:
        response = post(app, "/gradio_api/upload", "files", payload, chunk_size)
        assert response.status_code == 200, response.text
        with open(response.json()[0], "rb") as saved:
            assert hashlib.sha256(saved.read()).digest() == hashlib.sha256(payload).digest()

    return run


def main() -> None:
    packages = ("pmultipart", "python-multipart", "starlette", "fastapi", "gradio")
    print(", ".join(f"{p} {version(p)}" for p in packages))
    cases = {
        "Starlette 10 MB upload": starlette_case,
        "FastAPI 5 MB upload": fastapi_case,
        "Gradio 10 MB upload": gradio_case,
    }
    for label, make in cases.items():
        run = make()
        for mode, chunk_size in CHUNK_SIZES.items():
            times: dict[str, list[float]] = {name: [] for name in PARSERS}
            for round_number in range(ROUNDS + 2):
                for name in PARSERS:
                    use(name)
                    start = time.perf_counter()
                    run(chunk_size)
                    if round_number >= 2:  # warm-up
                        times[name].append((time.perf_counter() - start) * 1000)
            before, after = (statistics.median(times[name]) for name in PARSERS)
            print(
                f"{label}, {mode}: python-multipart={before:.2f}ms  pmultipart={after:.2f}ms  "
                f"speedup={before / after:.2f}x"
            )


if __name__ == "__main__":
    main()
