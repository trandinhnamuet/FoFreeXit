// Thông báo lỗi backend (Rust, tiếng Việt) phải được dịch hết sang tiếng Anh khi UI ở EN
// (app/src/i18n/part-errors.js), giữ nguyên đường dẫn/số/lỗi hệ điều hành, và KHÔNG bị
// đụng tới khi UI ở VI.
import assert from "node:assert/strict";
import { join } from "node:path";
import { runInNewContext } from "node:vm";
import test from "node:test";
import { SRC, loadI18N, read } from "./i18n-harness.mjs";
import { ROOT, VI_CHARS, fillPlaceholders, readRust, rsFiles, rustStrings } from "./i18n-rust.mjs";

const en = loadI18N("en").I18N;
const vi = loadI18N("vi").I18N;
const show = (a) => "\n  " + a.slice(0, 40).join("\n  ") + (a.length > 40 ? `\n  … +${a.length - 40}` : "");

// --- Chuỗi Rust không phải thông báo lỗi hiển thị qua {e} (mô tả lý do bỏ qua) ---
const NOT_ERROR_TEXT = new Set([
  "có trang", "có segment",                                   // .expect("…") — chỉ hiện khi panic
  "Tài liệu PDF (FoFreeXit)", "Tài liệu Office", "Dữ liệu form", "Ảnh", // tên bộ lọc hộp thoại hệ thống (xem báo cáo)
]);
const SKIP_FILES = /startup_watchdog\.rs$|ff-cli[\\/]/;       // hộp thoại native khi khởi động / CLI dev
const stillVi = (o) => VI_CHARS.test(o) || /\btrang\b/.test(o);
const isCode = (v) => /^\(\?i:|ErrorActionPreference/.test(v);   // regex PII, script PowerShell

const messages = [];
for (const dir of ["crates/ff-engine/src", "app/src-tauri/src"]) {
  for (const f of rsFiles(join(ROOT, ...dir.split("/")))) {
    if (SKIP_FILES.test(f)) continue;
    for (const s of rustStrings(readRust(f))) {
      // Có chữ Việt, hoặc tiếng Việt không dấu lẫn trong chuỗi (vd "flatten trang {i}: …").
      if (!(VI_CHARS.test(s.value) || /\btrang \{/.test(s.value)) || NOT_ERROR_TEXT.has(s.value) || isCode(s.value)) continue;
      messages.push({ where: `${f.slice(ROOT.length + 1).replace(/\\/g, "/")}:${s.line}`, value: s.value });
    }
  }
}

test("trích được đủ thông báo Rust tiếng Việt (parser không câm)", () => {
  assert.ok(messages.length > 250, `chỉ thấy ${messages.length} thông báo`);
});

test("EN: mọi thông báo Rust tiếng Việt đều được dịch hết (không còn chữ Việt)", () => {
  const bad = [];
  for (const m of messages) {
    // {} có thể là số (trang) hoặc đường dẫn → chấp nhận nếu MỘT trong hai mẫu dịch sạch.
    const outs = ["5", "C:\\docs\\a.pdf"].map((v) => en.trErr(fillPlaceholders(m.value, v)));
    if (outs.every(stillVi)) bad.push(`${m.where}  ${JSON.stringify(m.value.slice(0, 120))}`);
  }
  assert.equal(bad.length, 0, "còn tiếng Việt sau khi dịch:" + show(bad));
});

test("EN: bản dịch không để sót $1/$2 hay undefined", () => {
  const bad = [];
  for (const m of messages) {
    for (const v of ["5", "C:\\docs\\a.pdf"]) {
      const o = en.trErr(fillPlaceholders(m.value, v));
      if (/\$\d|undefined|\[object/.test(o)) bad.push(`${m.where} → ${o.slice(0, 120)}`);
    }
  }
  assert.equal(bad.length, 0, show(bad));
});

test("VI: tiếng Việt gốc đi qua nguyên vẹn", () => {
  const bad = [];
  for (const m of messages) {
    const s = fillPlaceholders(m.value, "C:\\docs\\a.pdf");
    if (vi.trErr(s) !== s) bad.push(`${m.where}: ${vi.trErr(s).slice(0, 100)}`);
  }
  assert.equal(bad.length, 0, show(bad));
});

test("quy tắc: số nhóm $n trong chuỗi thay thế không vượt số nhóm bắt của regex", () => {
  const rules = { en: [], vi: [] };
  runInNewContext(read(join(SRC, "i18n", "part-errors.js")), { I18N: { addErrorRules: (l, r) => rules[l].push(...r) } });
  assert.ok(rules.en.length > 150, `chỉ ${rules.en.length} quy tắc EN`);
  const bad = [];
  for (const l of ["en", "vi"]) for (const [re, rep] of rules[l]) {
    if (typeof rep !== "string") continue;
    const groups = new RegExp(re.source + "|").exec("").length - 1;
    for (const m of rep.matchAll(/\$(\d)/g)) if (+m[1] > groups) bad.push(`[${l}] ${re} → ${rep}`);
  }
  assert.equal(bad.length, 0, show(bad));
});

// --- Mẫu cụ thể (đường dẫn, số, lỗi hệ điều hành Windows) ---
const CASES = [
  // Lỗi PDFium đã humanize + đường dẫn Windows có dấu hai chấm.
  ["mở C:\\Users\\An\\a.pdf: tệp PDF hỏng hoặc không đúng định dạng (FormatError)",
    "open C:\\Users\\An\\a.pdf: the PDF file is damaged or not a valid PDF (FormatError)"],
  ["mở D:\\Tai lieu\\b.pdf: tệp được bảo vệ bằng mật khẩu hoặc mật khẩu không đúng (PasswordError)",
    "open D:\\Tai lieu\\b.pdf: the file is password-protected or the password is wrong (PasswordError)"],
  ["trang 12 không tồn tại", "page 12 does not exist"],
  ["trang đích 3 không tồn tại", "target page 3 does not exist"],
  ["không lấy được trang 7: PageIndexOutOfBounds", "cannot get page 7: invalid page number (PageIndexOutOfBounds)"],
  ["không lấy được trang 7: invalid page number (PageIndexOutOfBounds)", "cannot get page 7: invalid page number (PageIndexOutOfBounds)"],
  ["góc xoay 45° không hợp lệ — phải là bội số của 90", "rotation 45° is invalid — it must be a multiple of 90"],
  ["bề rộng render tối đa là 8000px (nhận 12000px)", "the maximum render width is 8000px (got 12000px)"],
  ["ảnh render quá lớn: 20000 × 30000 px (~600 triệu pixel), tối đa 100 triệu — hãy giảm độ phân giải (DPI) hoặc mức phóng đại",
    "the rendered image is too large: 20000 × 30000 px (~600 million pixels), maximum 100 million — lower the resolution (DPI) or the zoom level"],
  // Đường dẫn được giữ nguyên, kể cả chứa chữ Việt không khớp quy tắc.
  ["thư mục lưu không tồn tại: C:\\Users\\Lê Văn Tám\\Documents\\Hồ sơ", "the save folder does not exist: C:\\Users\\Lê Văn Tám\\Documents\\Hồ sơ"],
  ["nơi lưu là một thư mục, không phải tệp: D:\\out", "the save location is a folder, not a file: D:\\out"],
  ["không thay được tệp D:\\out\\x.pdf: Access is denied. (os error 5)", "cannot replace the file D:\\out\\x.pdf: Access is denied. (os error 5)"],
  ["lưu file: The process cannot access the file because it is being used by another process. (os error 32)",
    "save file: The process cannot access the file because it is being used by another process. (os error 32)"],
  ["tệp đã tồn tại và không phải định dạng PDF — chọn tên khác để không ghi đè nhầm: C:\\a.txt",
    "that file already exists and is not a PDF file — choose another name so nothing is overwritten by mistake: C:\\a.txt"],
  // Công cụ ngoài + chi tiết lỗi gốc tiếng Anh.
  ["chạy soffice: program not found", "run LibreOffice: program not found"],
  ["soffice lỗi (exit Some(81)): Error: source file could not be loaded", "LibreOffice error (exit Some(81)): Error: source file could not be loaded"],
  ["tesseract lỗi (exit Some(1)): Error opening data file", "Tesseract error (exit Some(1)): Error opening data file"],
  ["nạp font: bad data", "load font: bad data"],
  ["đọc text trang 4: PdfiumLibraryInternalError", "read the text of page 4: PdfiumLibraryInternalError"],
  ["render trang 9 thất bại: out of memory", "rendering page 9 failed: out of memory"],
  ["form: tên \"Họ tên\" đã tồn tại", "form: the name \"Họ tên\" already exists"],
  ["bookmark \"Chương 1\" trỏ tới trang 99 không tồn tại", "bookmark \"Chương 1\" points to page 99, which does not exist"],
  ["dải \"5-9\" vượt quá số trang (4)", "range \"5-9\" exceeds the page count (4)"],
  ["tài liệu đang mã hoá bằng mật khẩu mở tài liệu — hãy mở tệp bằng mật khẩu (hoặc Bảo vệ ▸ Gỡ mật khẩu) rồi thử lại (ENCRYPTED)",
    "the document is encrypted with an open password — open the file with its password (or Protect ▸ Remove Password) and try again (ENCRYPTED)"],
  ["sửa trong form làm lệch hiển thị NGOÀI vùng sửa (0.3% điểm ảnh) — đã huỷ để bảo toàn file (cấu trúc file chưa hỗ trợ)",
    "editing inside the form changed the display OUTSIDE the edited area (0.3% of pixels) — cancelled to keep the file intact (this file structure is not supported yet)"],
  ["flatten trang 3: boom", "flatten page 3: boom"],
  ["crop trang 12: boom", "crop page 12: boom"],
  ["API key chưa được cấu hình", "the API key is not configured"],
  ["mở tài liệu: tệp PDF hỏng hoặc không đúng định dạng (FormatError)", "open document: the PDF file is damaged or not a valid PDF (FormatError)"],
  ["tiền tố tên tệp chứa ký tự không dùng được cho tên tệp: \"/\"", "the file name prefix contains a character that cannot be used in a file name: \"/\""],
  ["hậu tố tên tệp chứa ký tự không dùng được cho tên tệp: '?'", "the file name suffix contains a character that cannot be used in a file name: '?'"],
];
for (const [vn, want] of CASES) {
  test(`EN: ${vn.slice(0, 70)}`, () => assert.equal(en.trErr(vn), want));
}

test("EN: thông báo tiếng Anh sẵn có (đường dẫn, lỗi OS) không bị biến dạng", () => {
  for (const s of [
    "C:\\Users\\Admin\\Documents\\report-final.pdf",
    "D:\\read page\\open file\\save as.pdf",
    "The system cannot find the path specified. (os error 3)",
    "Access is denied. (os error 5)",
    "invalid page number (PageIndexOutOfBounds)",
    "failed to read the file: unexpected end of file",
    "https://example.com/a?b=1&c=2",
  ]) assert.equal(en.trErr(s), s);
});

test("EN: lỗi PageIndexOutOfBounds thô được làm rõ, bản đã làm rõ không bị lặp", () => {
  assert.equal(en.trErr("PdfiumLibraryInternalError(PageIndexOutOfBounds)"), "PdfiumLibraryInternalError(PageIndexOutOfBounds)");
  assert.equal(en.trErr("PageIndexOutOfBounds"), "invalid page number (PageIndexOutOfBounds)");
});

test("VI: lỗi hệ điều hành tiếng Anh được dịch, đường dẫn giữ nguyên", () => {
  assert.equal(vi.trErr("D:\\a.pdf: Access is denied. (os error 5)"),
    "D:\\a.pdf: Không có quyền truy cập (tệp/thư mục bị khoá hoặc chỉ đọc). (os error 5)");
  assert.equal(vi.trErr("The system cannot find the file specified. (os error 2)"), "Không tìm thấy tệp. (os error 2)");
  assert.equal(vi.trErr("C:\\Open File\\a.pdf"), "C:\\Open File\\a.pdf");
});

test("t(): tham số {e} được dịch theo ngôn ngữ, phần còn lại của chuỗi giữ nguyên", () => {
  const ctx = loadI18N("en");
  assert.match(ctx.t("viewer.errOpen", { e: "mở a.pdf: tệp PDF hỏng hoặc không đúng định dạng (FormatError)" }),
    /the PDF file is damaged or not a valid PDF/);
  ctx.I18N.setLang("vi");
  assert.match(ctx.t("viewer.errOpen", { e: "mở a.pdf: tệp PDF hỏng hoặc không đúng định dạng (FormatError)" }),
    /tệp PDF hỏng hoặc không đúng định dạng/);
});
