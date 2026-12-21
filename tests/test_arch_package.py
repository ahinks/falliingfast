"""The Arch package's checksums: makepkg refuses to build when one is stale."""

import hashlib
import re
from pathlib import Path

ARCH = Path(__file__).resolve().parents[1] / "clients" / "linux" / "packaging" / "arch"


def words(name: str) -> list[str]:
    body = re.search(rf"^{name}=\((.*?)\)", (ARCH / "PKGBUILD").read_text(), re.S | re.M).group(1)
    return [w.strip("'\"") for w in body.split()]


def test_the_checksums_match_the_files_next_to_the_pkgbuild():
    sources, sums = words("source"), words("sha256sums")
    assert len(sources) == len(sums)
    local = {s: h for s, h in zip(sources, sums, strict=True) if "::" not in s}
    assert set(local) == {"freefall.sh", "freefall-brain.sh", "freefall.desktop", "freefall-tray.desktop"}
    # A Windows checkout may have CRLF; makepkg runs on Linux and sees LF.
    content = {s: (ARCH / s).read_bytes().replace(b"\r\n", b"\n") for s in local}
    assert local == {s: hashlib.sha256(c).hexdigest() for s, c in content.items()}
