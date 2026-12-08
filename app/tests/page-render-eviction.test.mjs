// Cuộn qua tài liệu dài không được GIỮ LẠI ảnh/text của mọi trang đã vẽ: mỗi
// trang là 1 data URL PNG ~1-2 MB + hộp ký tự + hàng trăm <span> → 1000 trang
// là hàng GB bộ nhớ WebView và hàng chục nghìn node DOM. Chỉ giữ PAGE_KEEP
// trang gần trang hiện tại nhất (+ mọi trang đang trong vùng nhìn).
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { runInNewContext } from "node:vm";
import test from "node:test";

const source = readFileSync(fileURLToPath(new URL("../src/main.js", import.meta.url)), "utf8");
const a = source.indexOf("// <evict-start>");
const b = source.indexOf("// <evict-end>");
assert.ok(a >= 0 && b > a, "cần khối evict trong main.js");
const evictSource = source.slice(a, b);

function fakeSlot(idx) {
  const kids = [];
  const mk = (cls) => ({
    cls, removed: false, children: [],
    remove() { this.removed = true; const i = kids.indexOf(this); if (i >= 0) kids.splice(i, 1); },
    replaceChildren() { this.children = []; },
  });
  const slot = {
    dataset: { renderedZoom: "1.000" }, _renderToken: 5, kids,
    querySelector(sel) {
      const cls = sel.replace(/^[.]/, "");
      return kids.find((k) => k.cls === cls || (sel === "img" && k.cls === "img")) || null;
    },
    insertBefore(el) { kids.unshift(el); },
  };
  kids.push(mk("img"));
  const tl = mk("textlayer"); tl.children = [1, 2, 3]; kids.push(tl);
  slot.img = kids[0]; slot.layer = tl;
  return slot;
}

function harness(n, current, visible) {
  const slots = Array.from({ length: n }, (_, i) => fakeSlot(i));
  const state = {
    slots, current, visible: new Set(visible), textLayers: {},
  };
  const context = {
    state,
    t: (k, args) => `${k}:${args && args.n}`,
    document: { createElement: () => ({ cls: "", set className(v) { this.cls = v; }, textContent: "" }) },
    Math, Set, Number,
  };
  runInNewContext(evictSource + "\nthis.__api = { paintedPages, trimPaintedPages, evictPage, PAGE_KEEP };", context);
  return { state, slots, ...context.__api };
}

test("painting more than PAGE_KEEP pages evicts the farthest ones", () => {
  const h = harness(200, 100, [100]);
  for (let i = 0; i < 100; i++) { h.state.textLayers[i] = [{}]; h.paintedPages.add(i); }
  h.state.current = 99;
  h.trimPaintedPages();
  assert.equal(h.paintedPages.size, h.PAGE_KEEP, "phải về đúng giới hạn");
  // Gần trang hiện tại (99) giữ, xa nhất (0) bị gỡ.
  assert.ok(h.paintedPages.has(99) && h.paintedPages.has(80));
  assert.ok(!h.paintedPages.has(0) && !h.paintedPages.has(50));
  const gone = h.slots[0];
  assert.equal(gone.img.removed, true, "ảnh trang xa phải bị gỡ để giải phóng data URL");
  assert.deepEqual(gone.layer.children, [], "lớp text của trang xa phải trống");
  assert.equal(h.state.textLayers[0], undefined, "hộp ký tự trang xa phải bị bỏ");
  assert.equal(gone.dataset.renderedZoom, "", "phải render lại khi cuộn quay lại");
  assert.ok(gone._renderToken > 5, "lần render đang bay phải bị vô hiệu");
  assert.ok(gone.querySelector(".ph"), "slot phải có lại placeholder");
  assert.notEqual(h.slots[99].dataset.renderedZoom, "", "trang gần giữ nguyên");
});

test("pages inside the viewport are never evicted, even beyond the cap", () => {
  const h = harness(200, 10, [0, 1, 2]);
  for (let i = 0; i < 150; i++) h.paintedPages.add(i);
  h.trimPaintedPages();
  for (const i of [0, 1, 2]) {
    assert.ok(h.paintedPages.has(i), `trang ${i} đang nhìn thấy`);
    assert.equal(h.slots[i].img.removed, false);
  }
  assert.ok(h.paintedPages.size <= h.PAGE_KEEP);
});

test("under the cap nothing is evicted", () => {
  const h = harness(50, 0, [0]);
  for (let i = 0; i < h.PAGE_KEEP; i++) h.paintedPages.add(i);
  h.trimPaintedPages();
  assert.equal(h.paintedPages.size, h.PAGE_KEEP);
  assert.ok(h.slots.every((s) => !s.img.removed));
});

test("main.js resets the painted set when pages are rebuilt and guards the text layer", () => {
  assert.match(source, /paintedPages\.clear\(\);/, "buildPages phải xoá tập trang đã vẽ");
  assert.match(source, /if \(!paintedPages\.has\(idx\)\) return;/,
    "buildTextLayer không được dựng lại text cho trang đã bị gỡ ảnh");
  assert.match(source, /paintedPages\.add\(idx\);\s*\n?\s*trimPaintedPages\(\);/,
    "renderSlot phải ghi nhận trang đã vẽ rồi cắt bớt");
});
