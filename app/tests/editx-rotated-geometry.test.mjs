// features/editx.js (tab Sửa): vẽ hình, phím mũi tên, lật ngang, căn chỉnh. Engine
// nhận toạ độ PDF CHƯA xoay; trước đây các thao tác này dùng `heightPt - y` / coi
// "ngang" là trục x của PDF nên trên trang /Rotate 90/270 hình rơi sai chỗ, phím
// mũi tên dịch sai trục, "Lật ngang" lật dọc. Hợp đồng: viewToPdf/viewDeltaToPdf/
// pdfRectToView của main.js.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { runInNewContext } from "node:vm";
import test from "node:test";

const read = (p) => readFileSync(fileURLToPath(new URL(p, import.meta.url)), "utf8");
const main = read("../src/main.js");
const ed = read("../src/features/editx.js");

function slice(src, from, to) {
  const a = src.indexOf(from);
  assert.ok(a >= 0, "không thấy: " + from);
  const b = src.indexOf(to, a);
  assert.ok(b > a, "không thấy: " + to);
  return src.slice(a, b);
}
const geomSrc = slice(main, "function pageGeom(p)", "// ---------- Khởi tạo ----------");
const helpers = slice(ed, "  const shiftRect =", "  const boxKind =");
const pdfAtSrc = slice(ed, "  function pdfAt(", "  // ---------- Áp op");
const drawSrc = slice(ed, "  function dashArray(", "  // ---------- Quét chọn");
const flipSrc = slice(ed, "  function flipSel(", "  async function extractImage");
const alignSrc = slice(ed, "  function alignObjs(", "  // ---------- Sao chép");
const nudgeSrc = slice(ed, "  function nudge(", "  const ARROWS");

const ROT90 = { widthPt: 800, heightPt: 600, rotation: 90, boxLeft: 0, boxBottom: 0, boxWidth: 600, boxHeight: 800 };
const ROT0 = { widthPt: 600, heightPt: 800, rotation: 0, boxLeft: 0, boxBottom: 0, boxWidth: 600, boxHeight: 800 };

function harness(page, its = []) {
  const handlers = {};
  const staged = [];
  const el = () => ({ setAttribute() {}, appendChild() {}, remove() {}, style: {} });
  const ctx = {
    PT_PER_PX: 1,
    state: { pages: [page], editPage: 0, editScale: 1, editArm: "shape" },
    X: { shapeKind: "rect", shapeStyle: { stroke: [0, 0, 0], fill: null, width: 1, opacity: 1, dash: "solid" }, cropTarget: null, nudgeState: null },
    document: { createElementNS: () => el() },
    $: () => ({ getBoundingClientRect: () => ({ left: 0, top: 0 }), clientWidth: 800, clientHeight: 600 }),
    ov: () => ({ appendChild() {} }),
    window: { addEventListener: (ev, fn) => { handlers[ev] = fn; }, removeEventListener() {}, event: null },
    rgbCss: (c) => `rgb(${c})`,
    setTimeout: (fn) => fn(), clearTimeout() {},
    disarm() {}, hint() {},
    stage: (ops, expected) => staged.push({ ops, expected }),
    usable: () => its,
    boxFor: () => null,
    t: (k) => k,
    // dùng cho nudge/align:
    items: () => its,
  };
  runInNewContext(
    [geomSrc, helpers, "const keepSame = (its) => its.map((it) => ({ kind: it.kind, rect: it.rect }));", pdfAtSrc, drawSrc, flipSrc, alignSrc, nudgeSrc,
      "this.startDraw = startDraw; this.flipSel = flipSel; this.alignObjs = alignObjs; this.nudge = nudge;"].join("\n"),
    ctx,
  );
  return { ctx, handlers, staged };
}

test("a shape dragged on a /Rotate 90 page is staged where it was drawn", () => {
  const { ctx, handlers, staged } = harness(ROT90);
  ctx.startDraw({ clientX: 50, clientY: 100 });
  handlers.mousemove({ clientX: 130, clientY: 220 });
  handlers.mouseup();
  const op = staged[0].ops[0];
  // View (50,100)-(130,220) ↔ PDF (100,50)-(220,130): x_pdf = y_view, y_pdf = x_view.
  assert.deepEqual([op.x0, op.y0, op.x1, op.y1], [100, 50, 220, 130]);
});

test("a click-only shape on a rotated page gets its default size in the viewed direction", () => {
  const { ctx, handlers, staged } = harness(ROT90);
  ctx.startDraw({ clientX: 50, clientY: 100 });
  handlers.mouseup();
  const op = staged[0].ops[0];
  // 100 pt sang PHẢI trên màn hình = +100 theo y PDF; 60 pt xuống = +60 theo x PDF.
  assert.deepEqual([op.x0, op.y0, op.x1, op.y1], [100, 50, 160, 150]);
});

test("unrotated pages keep the old mapping", () => {
  const { ctx, handlers, staged } = harness(ROT0);
  ctx.startDraw({ clientX: 50, clientY: 100 });
  handlers.mousemove({ clientX: 150, clientY: 200 });
  handlers.mouseup();
  const op = staged[0].ops[0];
  assert.deepEqual([op.x0, op.y0, op.x1, op.y1], [50, 700, 150, 600]);
});

test("Flip horizontal flips the screen axis on a /Rotate 90 page", () => {
  const its = [{ rep: 1, kind: "path", rect: { left: 0, right: 10, bottom: 0, top: 10 }, runs: [1] }];
  const r90 = harness(ROT90, its);
  r90.ctx.flipSel(true);
  assert.equal(r90.staged[0].ops[0].horizontal, false, "ngang màn hình = dọc PDF");
  const r0 = harness(ROT0, its);
  r0.ctx.flipSel(true);
  assert.equal(r0.staged[0].ops[0].horizontal, true);
});

test("arrow-key nudge moves objects in the viewed direction on a rotated page", () => {
  const its = [{ rep: 1, kind: "path", rect: { left: 0, right: 10, bottom: 0, top: 10 }, runs: [1] }];
  const { ctx, staged } = harness(ROT90, its);
  ctx.nudge(5, 0); // phím mũi tên PHẢI 5pt
  const op = staged[0].ops[0];
  // Sang phải trên màn hình /Rotate 90 = +y trong PDF chưa xoay.
  assert.deepEqual([op.dx, op.dy], [0, 5]);
});

test("align-left uses the left edge the user sees on a rotated page", () => {
  // Hai khung PDF; view x = y_pdf - B → 'trái' của view là bottom nhỏ nhất.
  const its = [
    { rep: 1, kind: "path", rect: { left: 0, right: 10, bottom: 20, top: 30 }, runs: [1] },
    { rep: 2, kind: "path", rect: { left: 0, right: 10, bottom: 50, top: 60 }, runs: [2] },
  ];
  const { ctx, staged } = harness(ROT90, its);
  ctx.alignObjs("left");
  const ops = staged[0].ops;
  assert.equal(ops.length, 1);
  assert.equal(ops[0].index, 2);
  // Khung 2 phải dời -30 theo y PDF (về cùng mép trái nhìn thấy với khung 1), x giữ nguyên.
  assert.deepEqual([ops[0].dx + 0, ops[0].dy + 0], [0, -30]);
});
