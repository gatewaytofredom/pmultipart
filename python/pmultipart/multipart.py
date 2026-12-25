from __future__ import annotations

import logging
import os
import shutil
import sys
import tempfile
from collections.abc import Callable
from enum import IntEnum
from io import BufferedRandom, BytesIO
from typing import Any, Protocol, TypedDict, cast

from ._pmultipart import (
    BaseParser as BaseParser,
)
from ._pmultipart import (
    MultipartParser as MultipartParser,
)
from ._pmultipart import (
    OctetStreamParser as OctetStreamParser,
)
from ._pmultipart import (
    QuerystringParser as QuerystringParser,
)
from ._pmultipart import (
    parse_options_header as parse_options_header,
)
from .decoders import Base64Decoder, QuotedPrintableDecoder
from .exceptions import FileError, FormParserError


class SupportsRead(Protocol):
    def read(self, n: int, /) -> bytes: ...


class QuerystringCallbacks(TypedDict, total=False):
    on_field_start: Callable[[], None]
    on_field_name: Callable[[bytes, int, int], None]
    on_field_data: Callable[[bytes, int, int], None]
    on_field_end: Callable[[], None]
    on_end: Callable[[], None]


class OctetStreamCallbacks(TypedDict, total=False):
    on_start: Callable[[], None]
    on_data: Callable[[bytes, int, int], None]
    on_end: Callable[[], None]


class MultipartCallbacks(TypedDict, total=False):
    on_part_begin: Callable[[], None]
    on_part_data: Callable[[bytes, int, int], None]
    on_part_end: Callable[[], None]
    on_header_begin: Callable[[], None]
    on_header_field: Callable[[bytes, int, int], None]
    on_header_value: Callable[[bytes, int, int], None]
    on_header_end: Callable[[], None]
    on_headers_finished: Callable[[], None]
    on_end: Callable[[], None]


class FileConfig(TypedDict, total=False):
    UPLOAD_DIR: str | bytes | None
    UPLOAD_DELETE_TMP: bool
    UPLOAD_KEEP_FILENAME: bool
    UPLOAD_KEEP_EXTENSIONS: bool
    MAX_MEMORY_FILE_SIZE: int


class FormParserConfig(FileConfig):
    UPLOAD_ERROR_ON_BAD_CTE: bool
    MAX_BODY_SIZE: float
    MAX_FIELDS: int | float
    MAX_FIELD_SIZE: int | float
    MAX_HEADER_COUNT: int
    MAX_HEADER_SIZE: int


_missing: Any = object()


class QuerystringState(IntEnum):
    """Querystring parser states."""

    BEFORE_FIELD = 0
    FIELD_NAME = 1
    FIELD_DATA = 2


class MultipartState(IntEnum):
    """Multipart parser states."""

    START = 0
    START_BOUNDARY = 1
    HEADER_FIELD_START = 2
    HEADER_FIELD = 3
    HEADER_VALUE_START = 4
    HEADER_VALUE = 5
    HEADER_VALUE_ALMOST_DONE = 6
    HEADERS_ALMOST_DONE = 7
    PART_DATA_START = 8
    PART_DATA = 9
    PART_DATA_END = 10
    END_BOUNDARY = 11
    END = 12
    BOUNDARY_PADDING = 13


BEFORE_FIELD = QuerystringState.BEFORE_FIELD
FIELD_NAME = QuerystringState.FIELD_NAME
FIELD_DATA = QuerystringState.FIELD_DATA

START = MultipartState.START
START_BOUNDARY = MultipartState.START_BOUNDARY
HEADER_FIELD_START = MultipartState.HEADER_FIELD_START
HEADER_FIELD = MultipartState.HEADER_FIELD
HEADER_VALUE_START = MultipartState.HEADER_VALUE_START
HEADER_VALUE = MultipartState.HEADER_VALUE
HEADER_VALUE_ALMOST_DONE = MultipartState.HEADER_VALUE_ALMOST_DONE
HEADERS_ALMOST_DONE = MultipartState.HEADERS_ALMOST_DONE
PART_DATA_START = MultipartState.PART_DATA_START
PART_DATA = MultipartState.PART_DATA
PART_DATA_END = MultipartState.PART_DATA_END
END_BOUNDARY = MultipartState.END_BOUNDARY
END = MultipartState.END
BOUNDARY_PADDING = MultipartState.BOUNDARY_PADDING

FLAG_PART_BOUNDARY = 1
FLAG_LAST_BOUNDARY = 2

CR = b"\r"[0]
LF = b"\n"[0]
COLON = b":"[0]
SPACE = b" "[0]
HYPHEN = b"-"[0]
AMPERSAND = b"&"[0]
LOWER_A = b"a"[0]
LOWER_Z = b"z"[0]
NULL = b"\x00"[0]

TOKEN_CHARS = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789!#$%&'*+-.^_`|~"
TOKEN_CHARS_SET = frozenset(TOKEN_CHARS)

DEFAULT_MAX_HEADER_COUNT = 8
DEFAULT_MAX_HEADER_SIZE = 4096 + 128
MAX_BOUNDARY_LENGTH = 256


class Field:
    """A Field object represents a (parsed) form field."""

    def __init__(self, name: bytes | None, *, content_type: str | None = None) -> None:
        self._name = name
        self._value: list[bytes] = []
        self._content_type = content_type
        self._cache: Any = _missing

    @classmethod
    def from_value(cls, name: bytes, value: bytes | None) -> Field:
        f = cls(name)
        if value is None:
            f.set_none()
        else:
            f.write(value)
        f.finalize()
        return f

    def write(self, data: bytes) -> int:
        return self.on_data(data)

    def on_data(self, data: bytes) -> int:
        self._value.append(data)
        self._cache = _missing
        return len(data)

    def on_end(self) -> None:
        if self._cache is _missing:
            self._cache = b"".join(self._value)

    def finalize(self) -> None:
        self.on_end()

    def close(self) -> None:
        if self._cache is _missing:
            self._cache = b"".join(self._value)
        del self._value

    def set_none(self) -> None:
        self._cache = None

    @property
    def field_name(self) -> bytes | None:
        return self._name

    @property
    def value(self) -> bytes | None:
        if self._cache is _missing:
            self._cache = b"".join(self._value)
        assert isinstance(self._cache, bytes) or self._cache is None
        return self._cache

    @property
    def content_type(self) -> str | None:
        return self._content_type

    def __eq__(self, other: object) -> bool:
        if isinstance(other, Field):
            return self.field_name == other.field_name and self.value == other.value
        return NotImplemented

    def __repr__(self) -> str:
        v = repr(self.value[:97])[:-1] + "...'" if self.value is not None and len(self.value) > 97 else repr(self.value)
        return f"{self.__class__.__name__}(field_name={self.field_name!r}, value={v})"


class File:
    """This class represents an uploaded file."""

    def __init__(
        self,
        file_name: bytes | None,
        field_name: bytes | None = None,
        config: FileConfig | None = None,
        *,
        content_type: str | None = None,
    ) -> None:
        self.logger = logging.getLogger(__name__)
        self._config: FileConfig = {} if config is None else config
        self._in_memory = True
        self._bytes_written = 0
        self._fileobj: BytesIO | BufferedRandom = BytesIO()

        self._field_name = field_name
        self._file_name = file_name
        self._content_type = content_type
        self._actual_file_name: bytes | None = None

        self._file_base: bytes | None = None
        self._ext = b""
        if file_name is not None:
            basename = os.path.basename(file_name)
            # On Windows `basename()` can leave a drive prefix behind (`x:D:foo`, `x/C:foo`), which
            # would make the later `join()` with UPLOAD_DIR land on another drive.
            if os.path.splitdrive(basename)[0]:
                i = 0
                while basename[i + 1 : i + 2] == b":":
                    i += 2
                basename = basename[i:]
            base, ext = os.path.splitext(basename)
            self._file_base = base
            self._ext = ext

    @property
    def field_name(self) -> bytes | None:
        return self._field_name

    @property
    def file_name(self) -> bytes | None:
        return self._file_name

    @property
    def actual_file_name(self) -> bytes | None:
        return self._actual_file_name

    @property
    def file_object(self) -> BytesIO | BufferedRandom:
        return self._fileobj

    @property
    def size(self) -> int:
        return self._bytes_written

    @property
    def in_memory(self) -> bool:
        return self._in_memory

    @property
    def content_type(self) -> str | None:
        return self._content_type

    def flush_to_disk(self) -> None:
        if not self._in_memory:
            self.logger.warning("Trying to flush to disk when we're not in memory")
            return

        self._fileobj.seek(0)
        new_file = self._get_disk_file()
        shutil.copyfileobj(self._fileobj, new_file)
        new_file.seek(self._bytes_written)

        old_fileobj = self._fileobj
        self._fileobj = new_file
        self._in_memory = False
        old_fileobj.close()

    def _get_disk_file(self) -> BufferedRandom:
        file_dir = self._config.get("UPLOAD_DIR")
        keep_filename = self._config.get("UPLOAD_KEEP_FILENAME", False)
        keep_extensions = self._config.get("UPLOAD_KEEP_EXTENSIONS", False)
        delete_tmp = self._config.get("UPLOAD_DELETE_TMP", True)

        if file_dir is not None and keep_filename and self._file_base is not None:
            fname = self._file_base + self._ext if keep_extensions else self._file_base
            path = os.path.join(os.fsencode(file_dir), fname)
            try:
                tmp_file: BufferedRandom = open(path, "w+b")  # noqa: SIM115
            except OSError as exc:
                raise FileError(f"Error opening temporary file: {path!r}") from exc
        else:
            suffix = self._ext.decode(sys.getfilesystemencoding()) if keep_extensions else None
            if file_dir is None:
                dir_str: str | None = None
            elif isinstance(file_dir, bytes):
                dir_str = file_dir.decode(sys.getfilesystemencoding())
            else:
                dir_str = file_dir

            try:
                tmp_file = cast(
                    BufferedRandom,
                    tempfile.NamedTemporaryFile(suffix=suffix, delete=delete_tmp, dir=dir_str),  # noqa: SIM115
                )
            except OSError as exc:
                raise FileError("Error creating named temporary file") from exc

            if isinstance(tmp_file.name, str):
                fname = tmp_file.name.encode(sys.getfilesystemencoding())
            else:
                fname = cast(bytes, tmp_file.name)

        self._actual_file_name = fname
        return tmp_file

    def write(self, data: bytes) -> int:
        return self.on_data(data)

    def on_data(self, data: bytes) -> int:
        bwritten = self._fileobj.write(data)
        if bwritten != len(data):
            self.logger.warning("bwritten != len(data) (%d != %d)", bwritten, len(data))
            return bwritten

        self._bytes_written += bwritten
        max_memory_file_size = self._config.get("MAX_MEMORY_FILE_SIZE")
        if self._in_memory and max_memory_file_size is not None and self._bytes_written > max_memory_file_size:
            self.flush_to_disk()
        return bwritten

    def on_end(self) -> None:
        self._fileobj.flush()

    def finalize(self) -> None:
        self.on_end()

    def close(self) -> None:
        self._fileobj.close()

    def __repr__(self) -> str:
        return f"{self.__class__.__name__}(file_name={self.file_name!r}, field_name={self.field_name!r})"


class FormParser:
    """All-in-one streaming form parser."""

    DEFAULT_CONFIG: FormParserConfig = {
        "MAX_BODY_SIZE": float("inf"),
        "MAX_FIELDS": float("inf"),
        "MAX_FIELD_SIZE": float("inf"),
        "MAX_HEADER_COUNT": DEFAULT_MAX_HEADER_COUNT,
        "MAX_HEADER_SIZE": DEFAULT_MAX_HEADER_SIZE,
        "MAX_MEMORY_FILE_SIZE": 1 * 1024 * 1024,
        "UPLOAD_DIR": None,
        "UPLOAD_DELETE_TMP": True,
        "UPLOAD_KEEP_FILENAME": False,
        "UPLOAD_KEEP_EXTENSIONS": False,
        "UPLOAD_ERROR_ON_BAD_CTE": False,
    }

    def __init__(
        self,
        content_type: str,
        on_field: Callable[[Field], None] | None,
        on_file: Callable[[File], None] | None,
        on_end: Callable[[], None] | None = None,
        boundary: bytes | str | None = None,
        file_name: bytes | None = None,
        config: dict[Any, Any] | None = None,
    ) -> None:
        self.logger = logging.getLogger(__name__)
        self.content_type = content_type
        self.boundary = boundary
        self.bytes_received = 0
        self.parser: OctetStreamParser | MultipartParser | QuerystringParser | None = None

        self.on_field = on_field
        self.on_file = on_file
        self.on_end = on_end

        self.config: FormParserConfig = self.DEFAULT_CONFIG.copy()
        if config is not None:
            self.config.update(config)  # type: ignore[typeddict-item]

        max_fields = self.config["MAX_FIELDS"]
        max_field_size = self.config["MAX_FIELD_SIZE"]
        for key, limit in (("MAX_FIELDS", max_fields), ("MAX_FIELD_SIZE", max_field_size)):
            if not isinstance(limit, (int, float)) or not limit >= 0:
                raise ValueError(f"{key} must be a non-negative number, not {limit!r}")

        parser: OctetStreamParser | MultipartParser | QuerystringParser

        if content_type == "application/octet-stream":
            file: File | None = None

            def on_start() -> None:
                nonlocal file
                file = File(file_name, None, config=self.config)

            def on_data(data: bytes, start: int, end: int) -> None:
                assert file is not None
                file.write(data[start:end])

            def _on_end() -> None:
                assert file is not None
                file.finalize()
                if on_file:
                    on_file(file)
                if self.on_end is not None:
                    self.on_end()

            parser = OctetStreamParser(
                callbacks={"on_start": on_start, "on_data": on_data, "on_end": _on_end},
                max_size=self.config["MAX_BODY_SIZE"],
            )

        elif content_type in ("application/x-www-form-urlencoded", "application/x-url-encoded"):
            name_buffer: list[bytes] = []
            field_count = 0
            field_size = 0
            f: Field | None = None

            def on_field_start() -> None:
                nonlocal field_count, field_size
                field_count += 1
                if field_count > max_fields:
                    raise FormParserError(f"Too many fields. Maximum number of fields is {max_fields}.")
                field_size = 0

            def on_field_name(data: bytes, start: int, end: int) -> None:
                nonlocal field_size
                field_size += end - start
                if field_size > max_field_size:
                    raise FormParserError(f"Field exceeded maximum size of {max_field_size} bytes.")
                name_buffer.append(data[start:end])

            def on_field_data(data: bytes, start: int, end: int) -> None:
                nonlocal f, field_size
                field_size += end - start
                if field_size > max_field_size:
                    raise FormParserError(f"Field exceeded maximum size of {max_field_size} bytes.")
                if f is None:
                    f = Field(b"".join(name_buffer))
                    del name_buffer[:]
                f.write(data[start:end])

            def on_field_end() -> None:
                nonlocal f
                if f is None:
                    f = Field(b"".join(name_buffer))
                    del name_buffer[:]
                    f.set_none()
                f.finalize()
                if on_field:
                    on_field(f)
                f = None

            def _on_end() -> None:
                if self.on_end is not None:
                    self.on_end()

            parser = QuerystringParser(
                callbacks={
                    "on_field_start": on_field_start,
                    "on_field_name": on_field_name,
                    "on_field_data": on_field_data,
                    "on_field_end": on_field_end,
                    "on_end": _on_end,
                },
                max_size=self.config["MAX_BODY_SIZE"],
            )

        elif content_type == "multipart/form-data":
            if boundary is None:
                self.logger.error("No boundary given")
                raise FormParserError("No boundary given")

            header_name: list[bytes] = []
            header_value: list[bytes] = []
            headers: dict[bytes, bytes] = {}
            f_multi: File | Field | None = None
            writer: File | Field | Base64Decoder | QuotedPrintableDecoder | None = None
            is_file = False
            part_count = 0  # parts that are fields; files are not limited here
            part_size = 0

            def on_part_begin() -> None:
                nonlocal headers
                headers = {}

            def on_part_data(data: bytes, start: int, end: int) -> None:
                nonlocal part_size
                assert writer is not None
                if not is_file:
                    part_size += end - start
                    if part_size > max_field_size:
                        raise FormParserError(f"Field exceeded maximum size of {max_field_size} bytes.")
                writer.write(data[start:end])

            def on_part_end() -> None:
                assert f_multi is not None
                assert writer is not None
                writer.finalize()
                if is_file:
                    if on_file:
                        assert isinstance(f_multi, File)
                        on_file(f_multi)
                elif on_field:
                    assert isinstance(f_multi, Field)
                    on_field(f_multi)

            def on_header_field(data: bytes, start: int, end: int) -> None:
                header_name.append(data[start:end])

            def on_header_value(data: bytes, start: int, end: int) -> None:
                header_value.append(data[start:end])

            def on_header_end() -> None:
                headers[b"".join(header_name).lower()] = b"".join(header_value).strip(b" \t")
                del header_name[:]
                del header_value[:]

            def on_headers_finished() -> None:
                nonlocal is_file, f_multi, writer, part_count, part_size
                is_file = False
                content_disp = headers.get(b"content-disposition")
                _disp, options = parse_options_header(content_disp)

                field_name = options.get(b"name")
                file_name_opt = options.get(b"filename")
                if field_name is None:
                    raise FormParserError(f'Field name not found in Content-Disposition: "{content_disp!r}"')

                content_type_b = headers.get(b"content-type")
                part_content_type = content_type_b.decode("latin-1") if content_type_b is not None else None
                if file_name_opt is None:
                    part_count += 1
                    if part_count > max_fields:
                        raise FormParserError(f"Too many fields. Maximum number of fields is {max_fields}.")
                    part_size = len(field_name)
                    if part_size > max_field_size:
                        raise FormParserError(f"Field exceeded maximum size of {max_field_size} bytes.")
                    f_multi = Field(field_name, content_type=part_content_type)
                else:
                    f_multi = File(file_name_opt, field_name, config=self.config, content_type=part_content_type)
                    is_file = True

                transfer_encoding = headers.get(b"content-transfer-encoding", b"7bit").lower()
                if transfer_encoding in (b"binary", b"8bit", b"7bit"):
                    writer = f_multi
                elif transfer_encoding == b"base64":
                    writer = Base64Decoder(f_multi)
                elif transfer_encoding == b"quoted-printable":
                    writer = QuotedPrintableDecoder(f_multi)
                else:
                    self.logger.warning("Unknown Content-Transfer-Encoding: %r", transfer_encoding)
                    if self.config["UPLOAD_ERROR_ON_BAD_CTE"]:
                        raise FormParserError(f'Unknown Content-Transfer-Encoding "{transfer_encoding!r}"')
                    writer = f_multi

            def _on_end() -> None:
                if self.on_end is not None:
                    self.on_end()

            parser = MultipartParser(
                boundary,
                callbacks={
                    "on_part_begin": on_part_begin,
                    "on_part_data": on_part_data,
                    "on_part_end": on_part_end,
                    "on_header_field": on_header_field,
                    "on_header_value": on_header_value,
                    "on_header_end": on_header_end,
                    "on_headers_finished": on_headers_finished,
                    "on_end": _on_end,
                },
                max_size=self.config["MAX_BODY_SIZE"],
                max_header_count=self.config["MAX_HEADER_COUNT"],
                max_header_size=self.config["MAX_HEADER_SIZE"],
            )

        else:
            self.logger.warning("Unknown Content-Type: %r", content_type)
            raise FormParserError(f"Unknown Content-Type: {content_type}")

        self.parser = parser

    def write(self, data: bytes) -> int:
        self.bytes_received += len(data)
        assert self.parser is not None
        return self.parser.write(data)

    def finalize(self) -> None:
        if self.parser is not None and hasattr(self.parser, "finalize"):
            self.parser.finalize()

    def close(self) -> None:
        if self.parser is not None and hasattr(self.parser, "close"):
            self.parser.close()

    def __repr__(self) -> str:
        return f"{self.__class__.__name__}(content_type={self.content_type!r}, parser={self.parser!r})"


def create_form_parser(
    headers: dict[str, bytes],
    on_field: Callable[[Field], None] | None,
    on_file: Callable[[File], None] | None,
    config: dict[Any, Any] | None = None,
) -> FormParser:
    content_type_raw: str | bytes | None = headers.get("Content-Type")
    if content_type_raw is None:
        logging.getLogger(__name__).warning("No Content-Type header given")
        raise ValueError("No Content-Type header given!")

    content_type_b, params = parse_options_header(content_type_raw)
    boundary = params.get(b"boundary")
    content_type = content_type_b.decode("latin-1")

    return FormParser(content_type, on_field, on_file, boundary=boundary, config=config)


def parse_form(
    headers: dict[str, bytes],
    input_stream: SupportsRead,
    on_field: Callable[[Field], None] | None,
    on_file: Callable[[File], None] | None,
    chunk_size: int = 1048576,
) -> None:
    if chunk_size < 1:
        raise ValueError(f"chunk_size must be a positive number, not {chunk_size!r}")

    parser = create_form_parser(headers, on_field, on_file)

    content_length_raw: int | float | bytes | None = headers.get("Content-Length")
    content_length: float
    if content_length_raw is not None:
        content_length = int(content_length_raw)
        if content_length < 0:
            raise ValueError("Content-Length must be non-negative")
    else:
        content_length = float("inf")
    bytes_read = 0

    while True:
        max_readable = int(min(content_length - bytes_read, chunk_size))
        buff = input_stream.read(max_readable)
        parser.write(buff)
        bytes_read += len(buff)
        if len(buff) != max_readable or bytes_read == content_length:
            break

    parser.finalize()
