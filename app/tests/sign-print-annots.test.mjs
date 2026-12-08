// (1) In (Ctrl+P) với "In chú thích" bật gửi MỌI state.annotSpecs cho `apply_annotations`,
//     lệnh này chỉ biết 6 loại markup → chỉ cần 1 hình vẽ mới (ink/rect/oval/line/...) là
//     cả lệnh in lỗi "loại annotation không hỗ trợ". Phải đi qua cùng đường ghi với nút Lưu.
// (2) Khung chữ ký số kéo trên trang xoay/crop phải đổi sang điểm PDF chưa xoay
//     (engine ghi thẳng vào /Rect).
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { runInNewContext } from "node:vm";
import test from "node:test";

const read = (p) => readFileSync(fileURLToPath(new URL(p, import.meta.url)), "utf8");
const main = read("../src/main.js");
const sign = read("../src/features/signx.js");
const annot = read("../src/features/annot.js");

function slice(src, from, to) {
  const a = src.indexOf(from);
  assert.ok(a >= 0, "không thấy: " + from);
  const b = src.indexOf(to, a);
  assert.ok(b > a, "không thấy: " + to);
  return src.slice(a, b);
}
const geomSrc = slice(main, "function pageGeom(p)", "// ---------- Khởi tạo ----------");

test("signature rectangle is converted from the viewed page to PDF user space", () => {
  const fn = slice(sign, "  function sigRectToPdf(", "  function drawSigRectPreview");
  const ctx = {};
  runInNewContext(geomSrc + "\n" + fn + "\nthis.sigRectToPdf = sigRectToPdf;", ctx);
  const ROT0 = { widthPt: 600, heightPt: 800, rotation: 0, boxLeft: 0, boxBottom: 0, boxWidth: 600, boxHeight: 800 };
  const ROT90 = { widthPt: 800, heightPt: 600, rotation: 90, boxLeft: 0, boxBottom: 0, boxWidth: 600, boxHeight: 800 };
  const CROP = { widthPt: 500, heightPt: 700, rotation: 0, boxLeft: 50, boxBottom: 20, boxWidth: 500, boxHeight: 700 };
  const r = { x: 50, top: 100, w: 180, h: 60 };
  // xoay 0: như công thức cũ [x, H - top - h, x + w, H - top]
  assert.deepEqual([...ctx.sigRectToPdf(ROT0, r)], [50, 800 - 100 - 60, 230, 700]);
  // xoay 90: view (x,y) -> PDF (ux,uy) = (y, x)
  assert.deepEqual([...ctx.sigRectToPdf(ROT90, r)], [100, 50, 160, 230]);
  // crop: gốc hộp lệch (50,20)
  assert.deepEqual([...ctx.sigRectToPdf(CROP, r)], [100, 20 + 700 - 160, 280, 20 + 700 - 100]);
});

function printHarness({ annotExt }) {
  const calls = [];
  const ctx = {
    window: { AnnotExt: annotExt },
    AnnotExt: annotExt,
    state: {
      annotSpecs: [
        { kind: "highlight", pageIndex: 0, left: 1, bottom: 2, right: 3, top: 4, color: [1, 2, 3], quads: [] },
        { kind: "ink", ext: true, pageIndex: 0, left: 1, bottom: 2, right: 3, top: 4, color: [1, 2, 3], strokes: [] },
      ],
    },
    invoke: async (cmd, args) => { calls.push({ cmd, args }); },
  };
  runInNewContext(slice(sign, "  async function writePendingAnnots(", "  async function runPrint(") + "\nthis.writePendingAnnots = writePendingAnnots;", ctx);
  return { ctx, calls };
}

test("print writes pending annotations through AnnotExt (the same path as Save)", async () => {
  const seen = [];
  const { ctx } = printHarness({ annotExt: { writePending: async (i, o) => { seen.push([i, o]); return 2; } } });
  assert.equal(await ctx.writePendingAnnots("a.pdf", "t.pdf"), 2);
  assert.deepEqual(seen, [["a.pdf", "t.pdf"]]);
});

test("print fallback never sends extended shapes to apply_annotations", async () => {
  const { ctx, calls } = printHarness({ annotExt: undefined });
  assert.equal(await ctx.writePendingAnnots("a.pdf", "t.pdf"), 1);
  assert.equal(calls.length, 1);
  assert.deepEqual(calls[0].args.specs.map((s) => s.kind), ["highlight"], "chỉ markup, không có ink");
});

test("annot.js: pending payload carries new shapes, replies, edits and deletions", () => {
  const src = slice(annot, "  function markupDto(", "  async function save()");
  const ctx = {
    state: {
      annotSpecs: [
        { id: 1, kind: "highlight", pageIndex: 0, left: 1, bottom: 2, right: 3, top: 4, color: [1, 2, 3], quads: [] },
        { id: 2, ext: true, kind: "ink", pageIndex: 0, left: 1, bottom: 2, right: 3, top: 4, color: [1, 2, 3], strokes: [[[1, 2], [3, 4]]], width: 2 },
        { id: 3, ext: true, kind: "reply", pageIndex: 0, irt: "x:0:0", contents: "hi", color: [0, 0, 0] },
      ],
      annotExisting: [
        { xid: "x:0:0", pageIndex: 0, annotIndex: 0, nm: null, deleted: false },
        { xid: "x:0:1", pageIndex: 0, annotIndex: 1, nm: null, deleted: true },
      ],
    },
    findItem: (id) => ctx.state.annotExisting.find((r) => r.xid === id) || null,
    updateOf: () => null,
  };
  runInNewContext(src + "\nthis.pendingPayload = pendingPayload;", ctx);
  const p = ctx.pendingPayload();
  assert.equal(p.specs.length, 1);
  assert.equal(p.shapes.length, 1);
  assert.equal(p.shapes[0].kind, "ink");
  assert.equal(p.replies.length, 1);
  assert.equal(p.deletes.length, 1);
  assert.equal(p.n, 4);
});
