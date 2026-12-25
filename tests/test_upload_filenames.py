"""A client-supplied filename must never choose where UPLOAD_DIR files are written.

Regression tests for gatewaytofredom/pmultipart#2 (GHSA-v2qr-c7qm-5hwr upstream).
The Windows cases apply `ntpath` rules so they run on every operating system.
"""

from __future__ import annotations

import io
import ntpath
import os
import pathlib
import posixpath
import types
from typing import Any

import pmultipart.multipart as mp
import pytest
from hypothesis import given, settings
from hypothesis import strategies as st

WIN_DIR = rb"C:\srv\uploads"
POSIX_DIR = b"/srv/uploads"


def _opened_path(file_name: bytes, flavour: Any, upload_dir: bytes, keep_extensions: bool = True) -> bytes:
    """Return the path `File` would open for `file_name` under the given path rules. Writes nothing."""
    opened: list[bytes] = []

    def fake_open(path: bytes, mode: str) -> io.BytesIO:
        opened.append(path)
        return io.BytesIO()

    config: mp.FileConfig = {
        "UPLOAD_DIR": upload_dir,
        "UPLOAD_KEEP_FILENAME": True,
        "UPLOAD_KEEP_EXTENSIONS": keep_extensions,
        "MAX_MEMORY_FILE_SIZE": 1,
    }
    with pytest.MonkeyPatch.context() as patch:
        patch.setattr(mp, "os", types.SimpleNamespace(path=flavour, fsencode=os.fsencode))
        patch.setattr(mp, "open", fake_open, raising=False)
        mp.File(file_name, b"f", config=config).write(b"payload")
    return opened[0]


# --- positive: ordinary names are kept as sent ---


@pytest.mark.parametrize(
    ("file_name", "saved"),
    [
        (b"report.txt", b"report.txt"),
        (b"archive.tar.gz", b"archive.tar.gz"),
        (b".env", b".env"),
        (b"no_extension", b"no_extension"),
        (b"with space (1).pdf", b"with space (1).pdf"),
        ("r\xe9sum\xe9.doc".encode(), "r\xe9sum\xe9.doc".encode()),
        (b"ab:c.txt", b"ab:c.txt"),  # not a drive prefix: the colon is the third character
    ],
)
@pytest.mark.parametrize(("flavour", "upload_dir"), [(ntpath, WIN_DIR), (posixpath, POSIX_DIR)])
def test_ordinary_name_is_kept(file_name: bytes, saved: bytes, flavour: Any, upload_dir: bytes) -> None:
    assert _opened_path(file_name, flavour, upload_dir) == flavour.join(upload_dir, saved)


@pytest.mark.parametrize("file_name", [b"a:b.txt", b"x:D:evil.txt", b"D:"])
def test_colons_are_ordinary_characters_on_posix(file_name: bytes) -> None:
    assert _opened_path(file_name, posixpath, POSIX_DIR) == posixpath.join(POSIX_DIR, file_name)


def test_extension_dropped_when_not_kept() -> None:
    assert _opened_path(b"x:D:evil.txt", ntpath, WIN_DIR, keep_extensions=False) == ntpath.join(WIN_DIR, b"evil")


# --- negative: directory and drive parts never reach the path ---


@pytest.mark.parametrize(
    ("file_name", "saved"),
    [
        (b"x:D:evil.txt", b"evil.txt"),
        (b"x/D:evil.txt", b"evil.txt"),
        (b"x\\D:evil.txt", b"evil.txt"),
        (b"D:evil.txt", b"evil.txt"),
        (b"C:D:E:nested.txt", b"nested.txt"),
        (rb"\\server\share\D:unc.txt", b"unc.txt"),
        (b"../../etc/passwd", b"passwd"),
        (rb"..\..\windows\win.ini", b"win.ini"),
        (b"/etc/passwd", b"passwd"),
        (rb"C:\Windows\system32\drivers.sys", b"drivers.sys"),
        (b"a:", b""),
    ],
)
def test_windows_prefixes_are_stripped(file_name: bytes, saved: bytes) -> None:
    assert _opened_path(file_name, ntpath, WIN_DIR) == ntpath.join(WIN_DIR, saved)


_NAME = st.lists(
    st.sampled_from([b"a", b"C", b"x", b":", b"/", b"\\", b".", b" ", b"?", b"$", b"txt"]), max_size=14
).map(b"".join)


@given(file_name=_NAME, keep_extensions=st.booleans())
@settings(max_examples=2000, deadline=None)
def test_no_name_leaves_the_upload_dir_under_windows_rules(file_name: bytes, keep_extensions: bool) -> None:
    path = _opened_path(file_name, ntpath, WIN_DIR, keep_extensions)
    assert ntpath.dirname(path) == WIN_DIR


@given(file_name=_NAME, keep_extensions=st.booleans())
@settings(max_examples=2000, deadline=None)
def test_no_name_leaves_the_upload_dir_under_posix_rules(file_name: bytes, keep_extensions: bool) -> None:
    path = _opened_path(file_name, posixpath, POSIX_DIR, keep_extensions)
    assert posixpath.dirname(path) == POSIX_DIR


# --- real filesystem, with whatever path rules this machine has ---


@pytest.mark.parametrize(
    "file_name",
    [b"plain.txt", b"../escape.txt", b"sub/dir/name.txt", b"x:D:evil.txt", b"x/D:evil.txt"],
)
def test_file_lands_inside_the_upload_dir(tmp_path: pathlib.Path, file_name: bytes) -> None:
    upload_dir = tmp_path / "uploads"
    upload_dir.mkdir()
    upload = mp.File(
        file_name,
        b"f",
        config={"UPLOAD_DIR": str(upload_dir), "UPLOAD_KEEP_FILENAME": True, "MAX_MEMORY_FILE_SIZE": 4},
    )
    upload.write(b"payload")
    upload.finalize()
    upload.close()

    # With UPLOAD_KEEP_FILENAME, `actual_file_name` is the name inside UPLOAD_DIR, not a full path.
    assert upload.actual_file_name is not None
    name = os.fsdecode(upload.actual_file_name)
    assert os.path.basename(name) == name
    assert [p.name for p in upload_dir.iterdir()] == [name]
    assert (upload_dir / name).read_bytes() == b"payload"
    assert [p.name for p in tmp_path.iterdir()] == ["uploads"]
