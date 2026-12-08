// escapeHtml (main.js) chỉ escape & < > — KHÔNG escape dấu nháy kép. Mọi chỗ chèn
// chuỗi vào thuộc tính HTML "..." (value=, title=, data-*=) phải dùng bản escape cả
// `"`: tên trường / tooltip / caption đọc từ PDF (độc hại) hoặc chữ người dùng gõ
// (đầu trang, tiền tố Bates, mật khẩu bước Batch) có `"` sẽ thoát khỏi thuộc tính
// (chèn được onfocus=… → XSS trong webview có quyền gọi lệnh Tauri) hoặc bị cụt.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { runInNewContext } from "node:vm";
import test from "node:test";

const read = (name) => readFileSync(fileURLToPath(new URL("../src/features/" + name, import.meta.url)), "utf8");
const escapeHtml = (s) => s.replace(/[&<>]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;" }[c]));

function helper(file, decl) {
  const src = read(file);
  const m = new RegExp("^\\s*const " + decl + " = .*$", "m").exec(src);
  assert.ok(m, `không thấy ${decl} trong ${file}`);
  return runInNewContext(`(${m[0].replace(/^\s*const \w+ = /, "").replace(/;\s*$/, "")})`, { escapeHtml });
}

const HOSTILE = 'x" autofocus onfocus="alert(1)';

for (const [file, decl] of [["formx.js", "escAttr"], ["pagex.js", "escAttr"], ["signx.js", "esc"]]) {
  test(`${file}: ${decl}() neutralises a double quote`, () => {
    const f = helper(file, decl);
    const out = f(HOSTILE);
    assert.ok(!out.includes('"'), "không còn dấu nháy kép thô: " + out);
    assert.equal(`<input value="${out}">`.match(/"/g).length, 2, "chỉ còn 2 dấu nháy của thuộc tính");
    assert.equal(f(null), "");
    assert.equal(f(5), "5");
  });

  test(`${file}: no attribute is filled with the quote-unsafe escapeHtml`, () => {
    const bad = [...read(file).matchAll(/\b(value|title|placeholder|data-[\w-]+)="\$\{escapeHtml\(/g)];
    assert.deepEqual(bad.map((m) => m[0]), []);
  });
}
