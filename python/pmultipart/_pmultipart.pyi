from __future__ import annotations

from collections.abc import Callable
from typing import Any, final

__all__ = [
    "BaseParser",
    "MultipartParser",
    "OctetStreamParser",
    "QuerystringParser",
    "decode_base64_block",
    "decode_qp",
    "parse_options_header",
]

def parse_options_header(value: str | bytes | None) -> tuple[bytes, dict[bytes, bytes]]: ...
def decode_base64_block(data: bytes) -> bytes: ...
def decode_qp(data: bytes) -> bytes: ...

class BaseParser:
    callbacks: dict[str, Any]
    def __new__(cls) -> BaseParser: ...
    def callback(
        self,
        name: str,
        data: bytes | None = None,
        start: int | None = None,
        end: int | None = None,
    ) -> None: ...
    def set_callback(self, name: str, new_func: Callable[..., Any] | None) -> None: ...
    def close(self) -> None: ...
    def finalize(self) -> None: ...
    def __repr__(self) -> str: ...

@final
class OctetStreamParser(BaseParser):
    max_size: int | float
    def __new__(
        cls,
        callbacks: dict[str, Any] | None = None,
        max_size: float | None = None,
    ) -> OctetStreamParser: ...
    def write(self, data: bytes | bytearray) -> int: ...
    def finalize(self) -> None: ...
    def __repr__(self) -> str: ...

@final
class QuerystringParser(BaseParser):
    state: int
    strict_parsing: bool
    max_size: int | float
    def __new__(
        cls,
        callbacks: dict[str, Any] | None = None,
        strict_parsing: bool = False,
        max_size: float | None = None,
    ) -> QuerystringParser: ...
    def write(self, data: bytes | bytearray) -> int: ...
    def finalize(self) -> None: ...
    def __repr__(self) -> str: ...

@final
class MultipartParser(BaseParser):
    state: int
    index: int
    flags: int
    boundary: bytes
    max_size: int | float
    max_header_count: int
    max_header_size: int
    def __new__(
        cls,
        boundary: bytes | str,
        callbacks: dict[str, Any] | None = None,
        max_size: float | None = None,
        *,
        max_header_count: int = 8,
        max_header_size: int = 4224,
    ) -> MultipartParser: ...
    def write(self, data: bytes | bytearray) -> int: ...
    def finalize(self) -> None: ...
    def __repr__(self) -> str: ...
