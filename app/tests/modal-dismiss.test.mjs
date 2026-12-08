// Hộp thoại xác nhận (confirmModal) trả Promise. Mọi cách đóng hộp thoại —
// nút Huỷ, Esc, bấm nền, hoặc một hộp thoại KHÁC đè lên — đều phải làm
// Promise đó kết thúc; nếu không, lời gọi `await confirmModal(...)` treo mãi
// và thao tác đứng sau nó (lưu, xoá, bỏ thay đổi…) im lặng không bao giờ chạy.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { runInNewContext } from "node:vm";
import test from "node:test";

const source = readFileSync(fileURLToPath(new URL("../src/main.js", import.meta.url)), "utf8");
const start = source.indexOf("let modalDismiss = null;");
assert.ok(start >= 0, "cần khối modalDismiss trong main.js");
const cfm = source.indexOf("function confirmModal(", start);
assert.ok(cfm > start, "cần confirmModal ngay sau khối modalDismiss");
const close = /\r?\n}\r?\n/.exec(source.slice(cfm));
assert.ok(close, "không tìm thấy cuối confirmModal");
const modalSource = source.slice(start, cfm + close.index + close[0].length);

function harness() {
  const clicks = {};      // selector -> handler
  const box = {
    innerHTML: "",
    setAttribute() {},
    querySelector(sel) {
      return { addEventListener: (_ev, fn) => { clicks[sel] = fn; }, focus() {} };
    },
  };
  const overlay = {
    dataset: {},
    _hidden: true,
    classList: {
      add: (c) => { if (c === "hidden") overlay._hidden = true; },
      remove: (c) => { if (c === "hidden") overlay._hidden = false; },
      contains: (c) => c === "hidden" && overlay._hidden,
    },
  };
  const nodes = { modalBox: box, modalOverlay: overlay };
  const body = { tagName: "BODY" };
  const opener = { tagName: "BUTTON", isConnected: true, disabled: false, focused: 0, focus() { this.focused++; } };
  const document = { body, activeElement: opener };
  const context = {
    document,
    $: (id) => nodes[id],
    applyIcons() {},
    escapeHtml: (s) => String(s),
    t: (k) => k,
    documentLoadSeq: 7,
    setTimeout,
    console,
  };
  runInNewContext(modalSource, context);
  return { ...context, box, overlay, clicks, opener, document };
}

const settle = () => new Promise(setImmediate);

test("Esc / closeModal resolves a pending confirmModal as Cancel", async () => {
  const h = harness();
  let out = "PENDING";
  h.confirmModal("t", "m", "ok").then((v) => { out = v; });
  assert.equal(h.overlay._hidden, false, "hộp thoại phải đang mở");
  h.closeModal(); // chính là nhánh Esc và bấm nền của main.js
  await settle();
  assert.equal(out, false);
  assert.equal(h.overlay._hidden, true, "lớp phủ phải được gỡ");
});

test("a second dialog opened on top resolves the first one as Cancel", async () => {
  const h = harness();
  let first = "PENDING";
  h.confirmModal("first", "m", "ok").then((v) => { first = v; });
  h.openModal("second", "<p></p>"); // vd. bấm Phím tắt / Thuộc tính khi đang hỏi
  await settle();
  assert.equal(first, false, "hộp thoại bị thay thế = Huỷ");
  assert.equal(h.overlay._hidden, false, "hộp thoại thứ hai vẫn mở");
  h.closeModal();
  await settle();
  assert.equal(h.overlay._hidden, true);
});

test("the OK button still resolves true and closing afterwards cannot flip it", async () => {
  const h = harness();
  let out = "PENDING";
  h.confirmModal("t", "m", "ok").then((v) => { out = v; });
  h.clicks["#cfmOk"]();
  await settle();
  assert.equal(out, true);
  h.closeModal();
  h.openModal("later", "");
  await settle();
  assert.equal(out, true, "đóng hộp thoại sau đó không được đổi kết quả");
});

test("the Cancel button resolves false exactly once", async () => {
  const h = harness();
  const seen = [];
  h.confirmModal("t", "m", "ok").then((v) => seen.push(v));
  h.clicks["#cfmCancel"]();
  await settle();
  h.closeModal();
  await settle();
  assert.deepEqual(seen.join(","), "false");
});

test("two stacked confirms both settle, newest last", async () => {
  const h = harness();
  const seen = [];
  h.confirmModal("a", "m", "ok").then((v) => seen.push("a:" + v));
  h.confirmModal("b", "m", "ok").then((v) => seen.push("b:" + v));
  await settle();
  assert.equal(seen.join(","), "a:false", "hộp thoại a bị b thay thế → Huỷ");
  h.clicks["#cfmOk"]();
  await settle();
  assert.equal(seen.join(","), "a:false,b:true");
});

test("openModal tags the dialog with the document it belongs to", () => {
  const h = harness();
  h.openModal("x", "");
  assert.equal(h.overlay.dataset.docSeq, "7", "loadDocument dùng dấu này để đóng hộp thoại của tài liệu cũ");
});

test("focus goes back to the control that opened the dialog", () => {
  const h = harness();
  h.openModal("x", "");
  h.document.activeElement = { tagName: "BUTTON" }; // focus đã vào trong hộp thoại
  h.openModal("y", "");                             // hộp thoại thứ 2 đè lên
  h.closeModal();
  assert.equal(h.opener.focused, 1, "phải trả về nút đã mở hộp thoại ĐẦU TIÊN");
});

test("focus is not forced onto a control that left the DOM", () => {
  const h = harness();
  h.openModal("x", "");
  h.opener.isConnected = false; // vd. panel được dựng lại trong lúc hộp thoại mở
  h.closeModal();
  assert.equal(h.opener.focused, 0);
});
