// Chất lượng văn bản: không lẫn ngôn ngữ, không quên dịch, phím tắt/đuôi tệp/URL khớp giữa vi/en,
// tham chiếu tên nút ("Protect ▸ Remove Password") trỏ đúng nhãn thật, và không dùng chữ "hợp lệ/valid"
// cho thứ chưa được xác minh.
import assert from "node:assert/strict";
import test from "node:test";
import { loadI18N } from "./i18n-harness.mjs";
import { VI_CHARS } from "./i18n-rust.mjs";

const { vi, en } = loadI18N("vi").I18N.dict;
const show = (a) => "\n  " + a.slice(0, 40).join("\n  ") + (a.length > 40 ? `\n  … +${a.length - 40}` : "");
const keys = Object.keys(vi);

test("EN không chứa chữ Việt (trừ tên ngôn ngữ 'Tiếng Việt')", () => {
  const ALLOW = new Set(["ai.set.langVi"]);
  const bad = keys.filter((k) => !ALLOW.has(k) && VI_CHARS.test(en[k] ?? "")).map((k) => `${k} = ${en[k]}`);
  assert.equal(bad.length, 0, show(bad));
});

test("VI: chuỗi dài không có dấu tiếng Việt nào là dấu hiệu quên dịch/dán nhầm bản EN", () => {
  const bad = keys.filter((k) => vi[k].length > 25 && !VI_CHARS.test(vi[k])).map((k) => `${k} = ${vi[k]}`);
  assert.equal(bad.length, 0, show(bad));
});

test("vi và en chỉ được GIỐNG HỆT nhau với tên riêng/đơn vị/định dạng trong danh sách cho phép", () => {
  // Thêm khoá mới vào đây CHỈ khi chuỗi thật sự không cần dịch (tên sản phẩm, định dạng, đơn vị).
  const SAME_OK = new Set([
    "pagex.font.helvetica", "pagex.font.times", "pagex.font.courier", "ds.kb", "ds.mb",
    "ds.src.email", "ds.src.cccd", "ds.src.cmnd", "ds.src.iban", "ds.prPageSizeVal", "ai.set.model",
    "ai.set.langVi", "ai.set.langEn", "create.exp.word", "create.exp.excel", "create.exp.ppt",
    "create.exp.html", "create.exp.jpeg", "create.exp.rtf", "create.size.a4", "create.size.a3",
    "create.size.a5", "create.kind.office", "create.kind.html", "fx.fmt.fdf", "sx.idEmail",
    "sx.opt.word", "x.propsSizeVal",
  ]);
  const bad = keys.filter((k) => vi[k] === en[k] && vi[k].replace(/\{\w+\}/g, "").trim().length > 3 && !SAME_OK.has(k))
    .map((k) => `${k} = ${vi[k]}`);
  assert.equal(bad.length, 0, "giống hệt ở cả hai ngôn ngữ (quên dịch?):" + show(bad));
});

test("vệ sinh văn bản: không khoảng trắng thừa, không '...' (dùng …), dấu ngoặc {} cân bằng", () => {
  const bad = [];
  for (const [l, d] of [["vi", vi], ["en", en]]) for (const k of keys) {
    const v = d[k] ?? "";
    if (/^\s|\s$/.test(v.replace(/\n/g, ""))) bad.push(`[${l}] ${k}: khoảng trắng đầu/cuối`);
    if (/ {2,}/.test(v)) bad.push(`[${l}] ${k}: hai khoảng trắng liền nhau`);
    if (/\.\.\./.test(v)) bad.push(`[${l}] ${k}: dùng "..." thay vì "…"`);
    if ((v.match(/\{/g) || []).length !== (v.match(/\}/g) || []).length) bad.push(`[${l}] ${k}: ngoặc nhọn lệch`);
  }
  assert.equal(bad.length, 0, show(bad));
});

test("phím tắt, F-key, URL, đuôi tệp giống nhau giữa vi và en", () => {
  const tok = (s) => (s.replace(/\{\w+\}/g, "").match(/(?:Ctrl|Shift|Alt)\+(?:[A-Z]|F\d{1,2}|Enter|Esc|Tab|Delete|Home|End|Page ?(?:Up|Down)|[-+=])(?![a-zA-Zà-ỹ])|\bF\d{1,2}\b|https?:\/\/\S+|\.[a-z]{2,4}\b/g) || [])
    .map((x) => x.replace(/[.,;:)]+$/, "")).sort().join("|");
  const bad = keys.filter((k) => tok(vi[k]) !== tok(en[k])).map((k) => `${k}: vi[${tok(vi[k])}] en[${tok(en[k])}]`);
  assert.equal(bad.length, 0, show(bad));
});

test("tham chiếu 'Tab ▸ Nút' trong chuỗi trỏ đúng nhãn thật của ribbon", () => {
  const bad = [];
  const checks = [
    ["en", en, "Protect", ["ribbon.protect."]],
    ["vi", vi, "Bảo vệ", ["ribbon.protect."]],
  ];
  for (const [l, d, tab, prefixes] of checks) {
    const labels = new Set(keys.filter((k) => prefixes.some((p) => k.startsWith(p)) && !k.endsWith("Tip")).map((k) => d[k]));
    assert.equal(d["tab.protect"], tab, `nhãn tab Protect đổi → cập nhật test (${l})`);
    for (const k of keys) {
      for (const m of d[k].matchAll(new RegExp(`${tab} [→▸] ([^.)—,;]+)`, "g"))) {
        const label = m[1].trim().replace(/ for details$| để xem chi tiết$/, "");
        if (![...labels].some((x) => label === x || label.startsWith(x))) bad.push(`[${l}] ${k}: "${tab} ▸ ${label}" không phải nhãn nút nào`);
      }
    }
  }
  assert.equal(bad.length, 0, show(bad));
});

test("trạng thái 'chưa xác minh' không dùng chữ valid / hợp lệ", () => {
  const unverified = ["sx.vIntactUnverified", "sx.vAllIntactUnverified", "sx.barIntactUnverified", "sig.intactUnverified"];
  const bad = [];
  for (const k of unverified) {
    assert.ok(k in vi && k in en, `thiếu khoá ${k}`);
    if (/\bvalid/i.test(en[k])) bad.push(`en ${k}: ${en[k]}`);
    if (/hợp lệ/i.test(vi[k])) bad.push(`vi ${k}: ${vi[k]}`);
  }
  assert.equal(bad.length, 0, show(bad));
});
