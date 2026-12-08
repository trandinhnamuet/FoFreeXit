// Ảnh render của khung xem chính phải bị chặn theo TỔNG điểm ảnh: trang khổ lớn
// (A0) ở zoom 500% trên màn HiDPI từng yêu cầu bề rộng ~30000 px → bitmap vài GB
// và chuỗi base64 khổng lồ qua IPC (app đơ/hết bộ nhớ).
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { runInNewContext } from "node:vm";
import test from "node:test";

const source = readFileSync(fileURLToPath(new URL("../src/main.js", import.meta.url)), "utf8");
const a = source.indexOf("// <renderw-start>");
const b = source.indexOf("// <renderw-end>");
assert.ok(a >= 0 && b > a, "cần khối renderw trong main.js");
const ctx = { PT_PER_PX: 96 / 72, Math, Number };
runInNewContext(source.slice(a, b) + "\nthis.f = viewerRenderWidth; this.MAX = MAX_RENDER_PIXELS;", ctx);
const { f, MAX } = ctx;
const px = (p, w) => w * (w * (p.heightPt / p.widthPt));

test("ordinary pages are rendered at the exact requested width", () => {
  const letter = { widthPt: 612, heightPt: 792 };
  assert.equal(f(letter, 1, 1), 816);
  assert.equal(f(letter, 1.5, 2), Math.round(612 * (96 / 72) * 3));
  assert.equal(f(letter, 5, 1), 4080); // zoom tối đa, màn thường: vẫn nét tuyệt đối
});

test("huge pages / zoom / DPR are capped by total pixel count", () => {
  const a0 = { widthPt: 2384, heightPt: 3370 };
  const w = f(a0, 5, 2); // yêu cầu thô ≈ 31800 px
  assert.ok(w < 10000, `bề rộng ${w}`);
  assert.ok(px(a0, w) <= MAX * 1.001, "tổng điểm ảnh phải ≤ giới hạn");
  assert.ok(w > 1000, "không được co về quá nhỏ");
  const letter = { widthPt: 612, heightPt: 792 };
  const w2 = f(letter, 5, 3);
  assert.ok(px(letter, w2) <= MAX * 1.001);
});

test("degenerate inputs never return 0 or NaN", () => {
  assert.equal(f({ widthPt: 1, heightPt: 1 }, 0.25, 1) >= 1, true);
  assert.ok(Number.isFinite(f({ widthPt: 5000, heightPt: 14400 }, 5, 4)));
});

test("renderSlot uses the capped width", () => {
  assert.match(source, /const renderWidth = viewerRenderWidth\(p, state\.zoom, DPR\);/);
});
