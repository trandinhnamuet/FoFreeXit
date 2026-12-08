// Hộp thoại phải là một "bẫy focus" thật: Tab / Shift+Tab chỉ xoay vòng trong
// hộp thoại, không rơi ra tài liệu / thanh công cụ phía sau (nơi phím Enter,
// Space vẫn kích hoạt nút → thao tác lên tài liệu mà người dùng không thấy).
// Hộp thoại cũng phải khai báo role="dialog" + aria-modal + tiêu đề để trình
// đọc màn hình không đọc cả trang phía sau.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { runInNewContext } from "node:vm";
import test from "node:test";

const source = readFileSync(fileURLToPath(new URL("../src/main.js", import.meta.url)), "utf8");
const start = source.indexOf("let modalDismiss = null;");
assert.ok(start >= 0, "cần khối modalDismiss trong main.js");
const cfm = source.indexOf("function confirmModal(", start);
const close = /\r?\n}\r?\n/.exec(source.slice(cfm));
const modalSource = source.slice(start, cfm + close.index + close[0].length);

function harness({ focusables = 3 } = {}) {
  const attrs = {};
  const items = Array.from({ length: focusables }, (_, i) => ({
    name: "f" + i, disabled: false, hidden: false, getClientRects: () => [1],
    focus() { document.activeElement = this; },
  }));
  const box = {
    innerHTML: "",
    attrs,
    setAttribute(k, v) { attrs[k] = v; },
    querySelectorAll: () => items,
    querySelector: () => ({ addEventListener() {}, focus() {} }),
    contains: (el) => items.includes(el) || el === box,
    focus() { document.activeElement = box; },
  };
  const overlay = {
    dataset: {}, _hidden: true,
    classList: {
      add: (c) => { if (c === "hidden") overlay._hidden = true; },
      remove: (c) => { if (c === "hidden") overlay._hidden = false; },
      contains: (c) => c === "hidden" && overlay._hidden,
    },
  };
  const nodes = { modalBox: box, modalOverlay: overlay };
  const outside = { name: "outside", focus() { document.activeElement = this; } };
  const document = { body: { tagName: "BODY" }, activeElement: outside };
  const context = {
    document, $: (id) => nodes[id], applyIcons() {}, escapeHtml: (s) => String(s),
    t: (k) => k, documentLoadSeq: 1, setTimeout, console,
  };
  runInNewContext(modalSource, context);
  const press = (opts = {}) => {
    let prevented = false;
    context.trapModalTab({ key: "Tab", shiftKey: false, preventDefault: () => { prevented = true; }, ...opts });
    return prevented;
  };
  return { ...context, box, overlay, items, press, document, outside };
}

test("Tab on the last control wraps to the first", () => {
  const h = harness();
  h.openModal("x", "");
  h.document.activeElement = h.items[2];
  assert.equal(h.press(), true);
  assert.equal(h.document.activeElement, h.items[0]);
});

test("Shift+Tab on the first control wraps to the last", () => {
  const h = harness();
  h.openModal("x", "");
  h.document.activeElement = h.items[0];
  assert.equal(h.press({ shiftKey: true }), true);
  assert.equal(h.document.activeElement, h.items[2]);
});

test("Tab in the middle is left to the browser", () => {
  const h = harness();
  h.openModal("x", "");
  h.document.activeElement = h.items[1];
  assert.equal(h.press(), false);
});

test("focus that is outside the dialog is pulled back in", () => {
  const h = harness();
  h.openModal("x", "");
  assert.equal(h.press(), true);
  assert.equal(h.document.activeElement, h.items[0]);
  h.document.activeElement = h.outside;
  assert.equal(h.press({ shiftKey: true }), true);
  assert.equal(h.document.activeElement, h.items[2]);
});

test("dialog with nothing focusable keeps focus on the dialog itself", () => {
  const h = harness({ focusables: 0 });
  h.openModal("x", "");
  assert.equal(h.press(), true);
  assert.equal(h.document.activeElement, h.box);
});

test("disabled and hidden controls are skipped when wrapping", () => {
  const h = harness();
  h.openModal("x", "");
  h.items[2].disabled = true;
  h.items[1].getClientRects = () => []; // nằm trong tab đang ẩn
  h.document.activeElement = h.items[0];
  assert.equal(h.press(), true, "f0 giờ là điều khiển cuối cùng");
  assert.equal(h.document.activeElement, h.items[0]);
});

test("does nothing when no dialog is open or for other keys", () => {
  const h = harness();
  assert.equal(h.press(), false, "hộp thoại đang đóng");
  h.openModal("x", "");
  h.document.activeElement = h.items[2];
  assert.equal(h.press({ key: "Enter" }), false);
  assert.equal(h.document.activeElement, h.items[2]);
});

test("openModal marks the box as a labelled modal dialog", () => {
  const h = harness();
  const box = h.openModal("Tiêu đề", "<p></p>");
  assert.equal(box.attrs.role, "dialog");
  assert.equal(box.attrs["aria-modal"], "true");
  assert.equal(box.attrs.tabindex, "-1", "để có chỗ giữ focus khi hộp thoại không có điều khiển nào");
  assert.match(h.box.innerHTML, /<h3 id="modalTitle">Tiêu đề<\/h3>/);
  assert.equal(box.attrs["aria-labelledby"], "modalTitle");
});

test("main.js registers the trap on keydown", () => {
  assert.match(source, /addEventListener\("keydown", trapModalTab, true\)/);
});

test("openModal({ global: true }) marks the dialog document-independent, and a normal open clears it", () => {
  const h = harness();
  h.openModal("AI", "", { global: true });
  assert.equal(h.overlay.dataset.global, "1");
  h.openModal("Props", "");
  assert.equal(h.overlay.dataset.global, undefined, "hộp thoại sau không được thừa hưởng cờ global");
});
