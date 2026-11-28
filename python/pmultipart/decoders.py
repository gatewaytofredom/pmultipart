from __future__ import annotations

from typing import Protocol, TypeVar

from ._pmultipart import decode_base64_block, decode_qp
from .exceptions import DecodeError

_T_contra = TypeVar("_T_contra", contravariant=True)


class SupportsWrite(Protocol[_T_contra]):
    def write(self, b: _T_contra, /) -> object: ...


class Base64Decoder:
    """Streaming Base64 decoder."""

    def __init__(self, underlying: SupportsWrite[bytes]) -> None:
        self.cache = bytearray()
        self.underlying = underlying

    def write(self, data: bytes) -> int:
        if len(self.cache) > 0:
            data = bytes(self.cache) + data

        decode_len = (len(data) // 4) * 4
        val = data[:decode_len]

        if len(val) > 0:
            decoded = decode_base64_block(val)
            self.underlying.write(decoded)

        remaining_len = len(data) % 4
        if remaining_len > 0:
            self.cache[:] = data[-remaining_len:]
        else:
            self.cache[:] = b""

        return len(data)

    def close(self) -> None:
        close_fn = getattr(self.underlying, "close", None)
        if close_fn is not None:
            close_fn()

    def finalize(self) -> None:
        if len(self.cache) > 0:
            raise DecodeError(
                f"There are {len(self.cache)} bytes remaining in the Base64Decoder cache when finalize() is called"
            )
        finalize_fn = getattr(self.underlying, "finalize", None)
        if finalize_fn is not None:
            finalize_fn()

    def __repr__(self) -> str:
        return f"{self.__class__.__name__}(underlying={self.underlying!r})"


class QuotedPrintableDecoder:
    """Streaming Quoted-Printable decoder."""

    def __init__(self, underlying: SupportsWrite[bytes]) -> None:
        self.cache = b""
        self.underlying = underlying

    def write(self, data: bytes) -> int:
        if len(self.cache) > 0:
            data = self.cache + data

        idx = data.find(b"=", max(0, len(data) - 2))
        if idx != -1:
            enc, rest = data[:idx], data[idx:]
        else:
            enc = data
            rest = b""

        if len(enc) > 0:
            self.underlying.write(decode_qp(enc))

        self.cache = rest
        return len(data)

    def close(self) -> None:
        close_fn = getattr(self.underlying, "close", None)
        if close_fn is not None:
            close_fn()

    def finalize(self) -> None:
        if len(self.cache) > 0:
            self.underlying.write(decode_qp(self.cache))
            self.cache = b""
        finalize_fn = getattr(self.underlying, "finalize", None)
        if finalize_fn is not None:
            finalize_fn()

    def __repr__(self) -> str:
        return f"{self.__class__.__name__}(underlying={self.underlying!r})"
