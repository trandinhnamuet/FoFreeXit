// features/annot.js vẽ / dời / co giãn hình trên trang đã xoay (/Rotate 90/180/270)
// hoặc có CropBox lệch gốc. Toạ độ GỬI engine (cssToPdf) đã đúng từ trước, nhưng
// phần HIỂN THỊ + KÉO dùng `H - y` (chỉ đúng khi xoay 0, gốc 0,0) nên hình hiện sai
// chỗ và tay nắm co giãn kéo sai cạnh. Hợp đồng: pdfToView/pdfRectToView/viewRectToPdf
// của main.js.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { runInNewContext } from "node:vm";
import test from "node:test";

const read = (p) => readFileSync(fileURLToPath(new URL(p, import.meta.url)), "utf8");
const main = read("../src/main.js");
const annot = read("../src/features/annot.js");

function slice(src, from, to) {
  const a = src.indexOf(from);
  assert.ok(a >= 0, "không thấy: " + from);
  const b = src.indexOf(to, a);
  assert.ok(b > a, "không thấy: " + to);
  return src.slice(a, b);
}
const geomSrc = slice(main, "function pageGeom(p)", "// ---------- Khởi tạo ----------");
const drawSrc = slice(annot, "  function mapGeom(", "  // ---------- Vẽ lớp chú thích");
const dragSrc = slice(annot, "  function onDragMove(", "  function endDrag()");

function harness(page, item = null) {
  const state = { pages: [page], zoom: 1 };
  const context = {
    PT_PER_PX: 1, state, item,
    fmtN: (v) => Math.round(v * 100) / 100,
    esc: (s) => String(s),
    rgbCss: (c) => `rgb(${c.join(",")})`,
    FILLABLE: ["rect", "oval", "polygon", "cloud"],
    X: { imgs: new Map(), snaps: new Map(), drag: null },
    pushUndo() {}, captureSnap() {}, drawAnnotsForPage() {},
  };
  runInNewContext(
    [
      geomSrc,
      "const scale = () => PT_PER_PX * state.zoom;",
      "const findItem = () => item;",
      drawSrc,
      dragSrc,
      "this.svgOf = svgOf; this.hitOf = hitOf; this.onDragMove = onDragMove;",
    ].join("\n"),
    context,
  );
  return context;
}

// Trang /Rotate 90: hộp chưa xoay 600×800, khung hiển thị 800×600.
const ROT90 = { widthPt: 800, heightPt: 600, rotation: 90, boxLeft: 0, boxBottom: 0, boxWidth: 600, boxHeight: 800 };
const ROT0 = { widthPt: 600, heightPt: 800, rotation: 0, boxLeft: 0, boxBottom: 0, boxWidth: 600, boxHeight: 800 };
const CROP = { widthPt: 500, heightPt: 700, rotation: 0, boxLeft: 50, boxBottom: 20, boxWidth: 500, boxHeight: 700 };
const num = (svg, attr) => Number(new RegExp(`[\\s<]${attr}="([-\\d.]+)"`).exec(svg)[1]);

test("rect annotation is drawn at the viewed position on a /Rotate 90 page", () => {
  const h = harness(ROT90);
  const it = { kind: "rect", left: 100, right: 220, bottom: 50, top: 130, color: [0, 0, 0], width: 0 };
  const svg = h.svgOf(it, ROT90);
  // PDF (x,y) → view (x', y') = (y - B, x - L); khung 120×80 PDF → 80×120 trên màn hình.
  assert.equal(num(svg, "x"), 50);
  assert.equal(num(svg, "y"), 100);
  assert.equal(num(svg, "width"), 80);
  assert.equal(num(svg, "height"), 120);
});

test("rotation 0 keeps the legacy H - y mapping", () => {
  const h = harness(ROT0);
  const it = { kind: "rect", left: 100, right: 220, bottom: 50, top: 130, color: [0, 0, 0], width: 0 };
  const svg = h.svgOf(it, ROT0);
  assert.equal(num(svg, "x"), 100);
  assert.equal(num(svg, "y"), 800 - 130);
  assert.equal(num(svg, "width"), 120);
  assert.equal(num(svg, "height"), 80);
});

test("a cropped page (box origin != 0) shifts the drawing by the box origin", () => {
  const h = harness(CROP);
  const it = { kind: "rect", left: 100, right: 220, bottom: 50, top: 130, color: [0, 0, 0], width: 0 };
  const svg = h.svgOf(it, CROP);
  assert.equal(num(svg, "x"), 50); // 100 - boxLeft
  assert.equal(num(svg, "y"), 700 - (130 - 20)); // BH - (top - boxBottom)
});

test("ink / line points and hit areas follow the rotated page too", () => {
  const h = harness(ROT90);
  const line = { kind: "line", left: 0, right: 0, bottom: 0, top: 0, points: [[100, 50], [220, 130]], color: [0, 0, 0], width: 1, id: 1 };
  const svg = h.svgOf(line, ROT90);
  assert.equal(num(svg, "x1"), 50); assert.equal(num(svg, "y1"), 100);
  assert.equal(num(svg, "x2"), 130); assert.equal(num(svg, "y2"), 220);
  const hit = h.hitOf({ ...line, kind: "line" }, ROT90);
  assert.match(hit, /points="50,100 130,220"/);
});

test("dragging the south-east handle resizes the corner you see, on a rotated page", () => {
  const item = { id: 1, pageIndex: 0, left: 100, right: 220, bottom: 50, top: 130, points: null, strokes: null, quads: null };
  const h = harness(ROT90, item);
  h.X.drag = {
    id: 1, mode: "se", sx: 0, sy: 0, started: true,
    base: { left: 100, bottom: 50, right: 220, top: 130, points: null, strokes: null, quads: null },
  };
  // Kéo sang PHẢI 10px: cạnh phải NHÌN THẤY = PDF top (view x = uy - B) → top tăng 10.
  h.onDragMove({ clientX: 10, clientY: 0 });
  assert.equal(item.top, 140);
  assert.equal(item.right, 220, "PDF right không đổi khi chỉ kéo ngang trên view");
  assert.equal(item.left, 100);
  assert.equal(item.bottom, 50);
});

test("moving a shape left by more than its width moves it instead of stretching it", () => {
  const item = { id: 1, pageIndex: 0, left: 100, right: 160, bottom: 50, top: 130, points: null, strokes: null, quads: null };
  const h = harness(ROT0, item);
  h.X.drag = { id: 1, mode: "move", sx: 0, sy: 0, started: true, base: { left: 100, bottom: 50, right: 160, top: 130, points: null, strokes: null, quads: null } };
  h.onDragMove({ clientX: -200, clientY: 0 }); // rộng 60, dời trái 200
  assert.equal(item.right - item.left, 60, "bề rộng phải giữ nguyên khi dời");
  assert.equal(item.left, -100);
});
