"""Dựng lại bảng xref chuẩn cho các PDF mẫu trong corpus/.

Các tệp corpus/hello.pdf, sample-multipage.pdf, big-1000.pdf từng bị hỏng xref:
header subsection sai ("xref 6", "0 14 65535 f") và git autocrlf đổi LF → CRLF
làm lệch mọi offset. PDFium tự sửa được nên vẫn xem được, nhưng lopdf (bảng
Bookmark) và `qpdf --check` báo lỗi. Script này đọc từng "N G obj ... endobj",
chuẩn hoá xuống dòng LF, tính lại /Length stream, ghi xref + trailer đúng, rồi
tạo corrupt-truncated.pdf = sample-multipage.pdf cắt 200 byte cuối.

Chạy: python scripts/fix-corpus.py   (ghi đè tại chỗ, idempotent)
encrypted.pdf là tệp nhị phân do qpdf tạo, hợp lệ — không đụng tới.
"""
import re
import sys
from pathlib import Path

CORPUS = Path(__file__).resolve().parent.parent / "corpus"
OBJ_RE = re.compile(rb"(\d+)\s+(\d+)\s+obj\b(.*?)\bendobj", re.S)
STREAM_RE = re.compile(rb"^(\s*<<.*?>>)\s*stream\r?\n(.*?)\r?\nendstream\s*$", re.S)


def rebuild(src: bytes) -> bytes:
    src = src.replace(b"\r\n", b"\n")
    trailer = re.search(rb"trailer\s*(<<.*?>>)\s*startxref", src, re.S)
    if not trailer:
        raise ValueError("không thấy trailer")
    root = re.search(rb"/Root\s+(\d+\s+\d+\s+R)", trailer.group(1)).group(1)
    info = re.search(rb"/Info\s+(\d+\s+\d+\s+R)", trailer.group(1))

    objs = {}
    for m in OBJ_RE.finditer(src):
        num, gen, body = int(m.group(1)), int(m.group(2)), m.group(3).strip(b"\n ")
        s = STREAM_RE.match(body)
        if s:
            dict_part, data = s.group(1), s.group(2)
            dict_part = re.sub(rb"/Length\s+\d+(\s+\d+\s+R)?", b"/Length %d" % len(data), dict_part)
            body = dict_part + b"\nstream\n" + data + b"\nendstream"
        objs[num] = (gen, body)

    header = src[: src.index(b"\n") + 1]  # "%PDF-1.x\n"
    out = bytearray(header)
    offsets = {}
    for num in sorted(objs):
        gen, body = objs[num]
        offsets[num] = len(out)
        out += b"%d %d obj\n" % (num, gen) + body + b"\nendobj\n"

    size = max(objs) + 1
    xref_at = len(out)
    out += b"xref\n0 %d\n" % size
    out += b"0000000000 65535 f \n"
    for num in range(1, size):
        if num in offsets:
            out += b"%010d %05d n \n" % (offsets[num], objs[num][0])
        else:
            out += b"0000000000 00000 f \n"
    out += b"trailer\n<< /Size %d /Root %s" % (size, root)
    if info:
        out += b" /Info " + info.group(1)
    out += b" >>\nstartxref\n%d\n%%%%EOF\n" % xref_at
    return bytes(out)


def main() -> int:
    for name in ("hello.pdf", "sample-multipage.pdf", "big-1000.pdf"):
        p = CORPUS / name
        p.write_bytes(rebuild(p.read_bytes()))
        print(f"OK  {name}")
    sample = (CORPUS / "sample-multipage.pdf").read_bytes()
    (CORPUS / "corrupt-truncated.pdf").write_bytes(sample[:-200])
    print("OK  corrupt-truncated.pdf (sample-multipage.pdf minus last 200 bytes)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
