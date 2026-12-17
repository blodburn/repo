"""Independently read artifacts created through the REPO desktop smoke path."""
from pathlib import Path
import re
import subprocess
import sys
import xml.etree.ElementTree as ET
from zipfile import ZipFile

root = Path(sys.argv[1])
edited = "한글 편집 검증"
raw = (root / "script" / "main.txt").read_text(encoding="utf-8")
assert raw.startswith(edited + "\n# 철수가 등장"), raw[:50]
assert raw.count(edited) == 1 and "// 비밀메모" in raw


def check_text(label, text):
    normalized = "".join(text.split())
    assert normalized.count("".join(edited.split())) == 1, label
    assert "철수가등장" in normalized, label
    for i in range(1, 91):
        assert f"행{i:03d}한글원고" in normalized, (label, i)
    assert "비밀메모" not in normalized and "예전원고" not in normalized, label
    print(f"PASS: {label}, 90 Korean rows, edit once, no private note/history")


for ext, file in [("docx", "word/document.xml"), ("hwpx", "Contents/section0.xml")]:
    with ZipFile(root / f"export.{ext}") as archive:
        assert archive.testzip() is None, ext
        for name in archive.namelist():
            if name.endswith((".xml", ".rels", ".hpf")):
                ET.fromstring(archive.read(name))
        document = ET.fromstring(archive.read(file))
        check_text(ext, " ".join(document.itertext()))

check_text("txt", (root / "export.txt").read_text(encoding="utf-8"))
pdf = str(root / "export.pdf")
info = subprocess.check_output(["pdfinfo", pdf], encoding="utf-8")
assert re.search(r"^Pages:\s+3$", info, re.MULTILINE), info
check_text("pdf", subprocess.check_output(["pdftotext", "-layout", pdf, "-"], encoding="utf-8"))
print("PASS: PDF has 3 pages")

# Both editor modes use the print plan rather than the legacy export layout.
for name in ("scenario-print", "markdown-print"):
    pdf = str(root / (name + ".pdf"))
    info = subprocess.check_output(["pdfinfo", pdf], encoding="utf-8")
    assert "A4" in info, info
    text = subprocess.check_output(["pdftotext", "-layout", pdf, "-"], encoding="utf-8")
    if name == "scenario-print":
        check_text(name, text)
    else:
        normalized = "".join(text.split())
        for expected in ("한글문서", "강조본문", "표검증", "100", "병합확인", "//keep_me", "fnmain(){}", "이어붙인문서"):
            assert expected in normalized, (expected, text)
        assert "**" not in text and "```" not in text and "repo-colspan" not in text
        assert b"re S Q" in Path(pdf).read_bytes(), "PDF table borders missing"
        assert (root / "b.md").read_text(encoding="utf-8") == "## 이어붙인 문서\n"
    assert re.search(r"1\s*/\s*\d+", text), (name, text)
    subprocess.run(["pdftoppm", "-f", "1", "-l", "1", "-r", "96", "-png", pdf,
                    str(root / name)], check=True)
    assert (root / (name + "-1.png")).stat().st_size > 100
    print(f"PASS: {name}, A4 PDF, page footer, extract and render")
