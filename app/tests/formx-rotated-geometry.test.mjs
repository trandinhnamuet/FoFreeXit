// features/formx.js đặt ô điền / khung sửa trường / trường mới bằng `H - top`: chỉ
// đúng với trang xoay 0 gốc (0,0). Widget từ engine (và rect gửi lại engine) ở
// không gian PDF CHƯA xoay → trên trang /Rotate hoặc CropBox lệch gốc, ô nằm sai
// chỗ và trường vừa kéo ra lại nằm chỗ khác trong file. Hợp đồng: pdfRectToView /
// viewRectToPdf / viewDeltaToPdf của main.js.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { runInNewContext } from "node:vm";
import test from "node:test";

const read = (p) => readFileSync(fileURLToPath(new URL(p, import.meta.url)), "utf8");
const main = read("../src/main.js");
const fx = read("../src/features/formx.js");

function slice(src, from, to) {
  const a = src.indexOf(from);
  assert.ok(a >= 0, "không thấy: " + from);
  const b = src.indexOf(to, a);
  assert.ok(b > a, "không thấy: " + to);
  return src.slice(a, b);
}
const geomSrc = slice(main, "function pageGeom(p)", "// ---------- Khởi tạo ----------");
const rectCssSrc = slice(fx, "  function rectCss(", "  function positionLayer(");
const moveSrc = slice(fx, "  function startMove(", "  function deleteItem(");
const drawSrc = slice(fx, "  function finishDraw(", "  // ---------- Hộp Thuộc tính");

// Trang /Rotate 90: hộp chưa xoay 600×800, khung hiển thị 800×600.
const ROT90 = { widthPt: 800, heightPt: 600, rotation: 90, boxLeft: 0, boxBottom: 0, boxWidth: 600, boxHeight: 800 };
const ROT0 = { widthPt: 600, heightPt: 800, rotation: 0, boxLeft: 0, boxBottom: 0, boxWidth: 600, boxHeight: 800 };
const CROP = { widthPt: 500, heightPt: 700, rotation: 0, boxLeft: 50, boxBottom: 20, boxWidth: 500, boxHeight: 700 };

function harness(page) {
  const handlers = {};
  const creates = [];
  const edits = new Map();
  const ctx = {
    PT_PER_PX: 1,
    state: { pages: [page], zoom: 1 },
    FX: { arm: "text", creates, seq: 1, sel: null, gen: 0, edits },
    DEF_SIZE: { text: [150, 22] },
    window: { addEventListener: (ev, fn) => { handlers[ev] = fn; }, removeEventListener() {} },
    defaultSpec: (kind, pageIndex, rect) => ({ kind, pageIndex, rect }),
    setArm() {}, rebuildAll() {}, updateDirty() {}, openProps() {},
    layerOf: () => null, select() {}, layoutPage() {},
    itemRect: () => ctx.rect, itemPage: () => 0,
    setItemRect: (_k, r) => { ctx.saved = r; },
    rect: [100, 50, 220, 130],
    saved: null,
  };
  runInNewContext(
    [geomSrc, "const sc = () => PT_PER_PX * state.zoom;", rectCssSrc, moveSrc, drawSrc,
      "this.rectCss = rectCss; this.startMove = startMove; this.finishDraw = finishDraw;"].join("\n"),
    ctx,
  );
  return { ctx, handlers, creates };
}

test("rectCss puts a widget where the page shows it on a /Rotate 90 page", () => {
  const { ctx } = harness(ROT90);
  // PDF [100,50,220,130] (120×80) → view x=50,y=100, 80×120.
  assert.deepEqual({ ...ctx.rectCss(0, [100, 50, 220, 130]) }, { left: 50, top: 100, width: 80, height: 120 });
});

test("rectCss keeps the old mapping for an unrotated page and honours the CropBox origin", () => {
  assert.deepEqual({ ...harness(ROT0).ctx.rectCss(0, [100, 50, 220, 130]) }, { left: 100, top: 670, width: 120, height: 80 });
  assert.deepEqual({ ...harness(CROP).ctx.rectCss(0, [100, 50, 220, 130]) }, { left: 50, top: 590, width: 120, height: 80 });
});

test("a field drawn on a rotated page is stored where it was drawn", () => {
  const { ctx, creates } = harness(ROT90);
  // Kéo ở view từ (50,100) đến (130,220) px (scale 1) → PDF [100,50,220,130].
  ctx.finishDraw({ idx: 0, x0: 50, y0: 100, x1: 130, y1: 220 });
  assert.deepEqual([...creates[0].spec.rect], [100, 50, 220, 130]);
});

test("a click-only field on a rotated page keeps its default size in view space", () => {
  const { ctx, creates } = harness(ROT90);
  ctx.finishDraw({ idx: 0, x0: 100, y0: 100, x1: 100, y1: 100 });
  const [l, b, r, t] = creates[0].spec.rect;
  // 150×22 NHÌN THẤY → trên PDF chưa xoay là 22 rộng × 150 cao.
  assert.equal(Math.round(r - l), 22);
  assert.equal(Math.round(t - b), 150);
});

test("dragging the east handle on a rotated page grows the edge the user sees", () => {
  const { ctx, handlers } = harness(ROT90);
  ctx.startMove({ button: 0, preventDefault() {}, stopPropagation() {}, target: { dataset: { h: "se" } }, clientX: 0, clientY: 0 }, { key: "w1" });
  handlers.mousemove({ clientX: 10, clientY: 0 }); // sang phải 10px
  handlers.mouseup();
  // Cạnh phải NHÌN THẤY là PDF top (view x = uy - B): top 130 → 140, right giữ 220.
  assert.deepEqual([...ctx.saved], [100, 50, 220, 140]);
});
