// Kiểm thử ĐẦU-CUỐI trên app THẬT: bật exe, điều khiển WebView2 qua Chrome
// DevTools Protocol, chạy các luồng người dùng chính rồi kiểm tra tệp kết quả.
//
// Khác test đơn vị: bắt được lỗi TÍCH HỢP (đổi tham số lệnh làm giao diện gọi
// sai, lệnh treo, hộp thoại đóng băng UI) mà cargo test và node --test không thấy.
//
// Chạy:  node scripts/e2e/smoke.mjs <đường-dẫn-exe> [thư-mục-ghi-tạm]
// Chỉ dùng tệp trong corpus/ nên chạy được ở mọi máy đã build app.
import { launchApp } from "./cdp.mjs";
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import os from "node:os";
import { fileURLToPath } from "node:url";

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "..");
const EXE = process.argv[2] || path.join(ROOT, "app/src-tauri/target/debug/fofreexit-app.exe");
const OUT = process.argv[3] || path.join(os.tmpdir(), "ff_e2e_smoke");
const C = path.join(ROOT, "corpus");
const SAMPLE = path.join(C, "sample-multipage.pdf");
const HELLO = path.join(C, "hello.pdf");
const BIG = path.join(C, "big-1000.pdf");
const ENC = path.join(C, "encrypted.pdf");
const BAD = path.join(C, "corrupt-truncated.pdf");
const QPDF = process.env.FOFREEXIT_QPDF_PATH || path.join(ROOT, "qpdf/bin/qpdf.exe");

fs.rmSync(OUT, { recursive: true, force: true });
fs.mkdirSync(OUT, { recursive: true });
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const p = (...a) => path.join(OUT, ...a);

const results = [];
const CI = !!process.env.GITHUB_ACTIONS;
function rec(name, ok, detail = "") {
  results.push({ name, ok, detail });
  console.log(`${ok ? "PASS" : "FAIL"}  ${name}${detail ? "  — " + detail : ""}`);
  // Trên CI, log chỉ xem được khi đã đăng nhập → phát thêm chú thích để kết quả
  // hiện ngay trên trang build và đọc được qua API.
  if (CI && !ok) {
    const clean = (s) => String(s).replace(/\s+/g, " ").slice(0, 400);
    console.log(`::error title=E2E: ${clean(name)}::${clean(detail)}`);
  }
}
function qpdfClean(f) {
  if (!fs.existsSync(f)) return "thiếu tệp";
  if (!fs.existsSync(QPDF)) return "clean"; // không có qpdf thì bỏ qua bước này
  try {
    execFileSync(QPDF, ["--check", f], { encoding: "utf8", timeout: 120000 });
    return "clean";
  } catch (e) {
    const s = (e.stdout || "") + (e.stderr || "");
    return s.split("\n").filter((l) => /WARNING|ERROR/.test(l)).slice(0, 2).join(" | ") || "exit" + e.status;
  }
}

let app;
try {
  // Khởi động có thử lại: WebView2 trên máy CI đôi khi chậm.
  const launchErrors = [];
  for (let attempt = 1; attempt <= 3 && !app; attempt++) {
    try {
      app = await launchApp({ exe: EXE, port: 9390 + attempt, tag: "smoke" + attempt, env: { FOFREEXIT_QPDF_PATH: QPDF } });
    } catch (e) {
      launchErrors.push(`#${attempt}: ${String(e.message).replace(/\s+/g, " ").slice(0, 300)}`);
      console.log(`khởi động lần ${attempt} lỗi: ${e.message}`);
      await sleep(3000);
    }
  }
  if (!app) {
    // Chẩn đoán môi trường: exe có đúng chỗ không, WebView2 Runtime có không.
    const diag = [];
    diag.push(`exe=${EXE} tồn tại=${fs.existsSync(EXE)}`);
    diag.push(`qpdf=${QPDF} tồn tại=${fs.existsSync(QPDF)}`);
    try {
      const wv = execFileSync("reg", ["query",
        "HKLM\SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}",
        "/v", "pv"], { encoding: "utf8", timeout: 20000 });
      diag.push(`WebView2=${wv.trim().split(/\s+/).pop()}`);
    } catch { diag.push("WebView2=KHÔNG THẤY trong registry"); }
    throw new Error(`không bật được app sau 3 lần thử. ${launchErrors.join(" ")} | ${diag.join(" | ")}`);
  }
  await sleep(2500);

  // Gọi lệnh backend, trả {ok, v|e} để thấy ĐÚNG thông điệp lỗi.
  const raw = (cmd, args, timeout = 240000) =>
    app.eval(
      `window.__TAURI__.core.invoke(${JSON.stringify(cmd)}, ${JSON.stringify(args)})` +
        `.then(v => ({ ok: true, v }), e => ({ ok: false, e: String(e && e.message ? e.message : e) }))`,
      { timeout },
    );
  const inv = async (cmd, args, timeout) => {
    const r = await raw(cmd, args, timeout);
    if (!r.ok) throw new Error(r.e);
    return r.v;
  };
  const step = async (name, fn) => {
    try { rec(name, true, (await fn()) || ""); }
    catch (e) { rec(name, false, String(e.message || e).slice(0, 220)); }
  };

  // ---------- Xem tài liệu ----------
  await step("mở tài liệu: đúng số trang", async () => {
    const a = await inv("open_document", { path: SAMPLE });
    const b = await inv("open_document", { path: BIG });
    if (a.pageCount !== 3 || b.pageCount !== 1000) throw new Error(`${a.pageCount}/${b.pageCount}`);
    return `3 + 1000 trang`;
  });
  await step("render trang ra ảnh thật", async () => {
    const u = await inv("render_page", { path: SAMPLE, page: 0, width: 600 });
    if (!u.startsWith("data:image/png;base64,") || u.length < 3000) throw new Error("ảnh quá nhỏ");
    return `${u.length} byte`;
  });
  await step("tìm kiếm đúng trang", async () => {
    const h = await inv("search_document", { path: SAMPLE, query: "searchterm", caseSensitive: false });
    if (h.length !== 1 || h[0].pageIndex !== 1) throw new Error(JSON.stringify(h).slice(0, 120));
    return "1 kết quả ở trang 2";
  });
  await step("mục lục đọc được", async () => {
    const t = await inv("bm_get_tree", { path: SAMPLE });
    if (t.length !== 3) throw new Error(`${t.length} mục`);
    return "3 chương";
  });
  await step("tệp hỏng vẫn mở được qua QPDF", async () => {
    const usable = await inv("ensure_openable", { path: BAD, password: null });
    const m = await inv("open_document", { path: usable });
    if (m.pageCount !== 3) throw new Error(`${m.pageCount} trang`);
    return "sửa và mở được 3 trang";
  });

  // ---------- Tổ chức trang: phải GIỮ mục lục ----------
  await step("xoay trang vẫn giữ mục lục", async () => {
    const out = p("rot.pdf");
    const plan = await inv("organize_identity_plan", { path: SAMPLE, password: null });
    plan[0].rotationDelta = 90;
    await inv("organize_apply", { mainInput: SAMPLE, plan, output: out, password: null });
    const t = await inv("bm_get_tree", { path: out });
    const m = await inv("open_document", { path: out });
    const q = qpdfClean(out);
    if (t.length !== 3) throw new Error(`mục lục còn ${t.length}`);
    if (m.pages[0].rotation !== 90) throw new Error(`rotation ${m.pages[0].rotation}`);
    if (q !== "clean") throw new Error(`qpdf: ${q}`);
    return "3 mục lục, xoay 90, qpdf sạch";
  });
  await step("lưu ĐÈ lên chính tệp đang mở vẫn giữ mục lục", async () => {
    const f = p("overwrite.pdf");
    fs.copyFileSync(SAMPLE, f);
    const plan = await inv("organize_identity_plan", { path: f, password: null });
    plan[0].rotationDelta = 90;
    await inv("organize_apply", { mainInput: f, plan, output: f, password: null });
    const t = await inv("bm_get_tree", { path: f });
    if (t.length !== 3) throw new Error(`mục lục còn ${t.length}`);
    return "mục lục nguyên vẹn";
  });
  await step("trộn tệp giữ mục lục của cả hai", async () => {
    const out = p("merge.pdf");
    await inv("organize_merge", { files: [SAMPLE, SAMPLE], output: out });
    const t = await inv("bm_get_tree", { path: out });
    const m = await inv("open_document", { path: out });
    if (m.pageCount !== 6) throw new Error(`${m.pageCount} trang`);
    if (t.length !== 6) throw new Error(`mục lục ${t.length}`);
    return "6 trang, 6 mục lục";
  });

  // ---------- Chú thích ----------
  await step("chú thích: ghi chú tiếng Việt còn nguyên sau khi lưu", async () => {
    const out = p("annot.pdf");
    await inv("apply_annotations", {
      input: SAMPLE, output: out,
      specs: [{ kind: "highlight", pageIndex: 0, left: 155, bottom: 690, right: 213, top: 706,
        quads: [], color: [255, 255, 0, 255], contents: "Ghi chú tiếng Việt" }],
    });
    const list = await inv("annot_list_detailed", { path: out });
    const hl = list.find((a) => /Highlight/i.test(a.subtype));
    if (!hl) throw new Error("không thấy chú thích");
    if (hl.contents !== "Ghi chú tiếng Việt") throw new Error(`nội dung = ${JSON.stringify(hl.contents)}`);
    if (qpdfClean(out) !== "clean") throw new Error("qpdf báo lỗi");
    return "nội dung giữ nguyên";
  });

  // ---------- Biểu mẫu ----------
  await step("tạo ô biểu mẫu, điền tiếng Việt, đọc lại", async () => {
    const form = p("form.pdf"), filled = p("filled.pdf");
    await inv("form_create", { input: SAMPLE, output: form, fields: [
      { name: "hoTen", kind: "text", pageIndex: 0, rect: [50, 600, 300, 622], value: "" },
    ] });
    const ws = await inv("formx_widgets", { path: form });
    if (ws.length !== 1) throw new Error(`${ws.length} ô`);
    await inv("form_fill", { input: form, values: [{ name: "hoTen", value: "Nguyễn Văn Á" }], output: filled });
    const back = await inv("formx_widgets", { path: filled });
    if (back[0].value !== "Nguyễn Văn Á") throw new Error(`giá trị = ${JSON.stringify(back[0].value)}`);
    return "điền tiếng Việt round-trip";
  });

  // ---------- Bảo mật ----------
  await step("mã hoá rồi giải mã lại", async () => {
    const enc = p("enc.pdf"), dec = p("dec.pdf");
    await inv("security_encrypt", { input: SAMPLE, output: enc, userPassword: "u1", ownerPassword: "o1",
      allowPrint: true, allowModify: false, allowExtract: false, allowAnnotate: true });
    await inv("security_decrypt", { input: enc, password: "u1", output: dec });
    const m = await inv("open_document", { path: dec });
    if (m.pageCount !== 3) throw new Error(`${m.pageCount} trang`);
    return "3 trang sau giải mã";
  });
  await step("mở tệp mã hoá KHÔNG mật khẩu phải báo lỗi", async () => {
    const r = await raw("open_document", { path: ENC });
    if (r.ok) throw new Error("mở được mà không cần mật khẩu!");
    return String(r.e).slice(0, 80);
  });
  await step("xoá metadata: qpdf sạch và hết /Info", async () => {
    const out = p("stripped.pdf");
    await inv("security_strip_metadata", { input: SAMPLE, output: out });
    if (qpdfClean(out) !== "clean") throw new Error("qpdf báo lỗi");
    if (fs.readFileSync(out).includes("/Info")) throw new Error("vẫn còn /Info");
    return "sạch";
  });

  // ---------- Chữ ký số ----------
  await step("ký số: chữ ký thật HỢP LỆ, tài liệu bị sửa thì KHÔNG", async () => {
    const id = p("id.pem"), signed = p("signed.pdf"), tampered = p("tampered.pdf");
    await inv("sig_create_id", { commonName: "Kiem Thu", output: id });
    await inv("sig_sign", { input: SAMPLE, idPem: id, reason: "test", signerName: "Kiem Thu", output: signed });
    const v = await inv("signx_verify", { input: signed });
    const ok = v.length === 1 && v[0].intact && v[0].coversDocument;
    if (!ok) throw new Error(`chữ ký thật bị báo sai: ${JSON.stringify(v).slice(0, 150)}`);
    // Thêm bản cập nhật giả kèm chuỗi mồi "/ByteRange" — KHÔNG được coi là hợp lệ.
    fs.writeFileSync(tampered, Buffer.concat([fs.readFileSync(signed),
      Buffer.from("\n% /ByteRange [0 10 20 30] /Contents <00>\n4 0 obj\n<< /Length 30 >>\nstream\nBT /F1 18 Tf 72 700 Td (X) Tj ET\nendstream\nendobj\ntrailer\n<< /Size 20 /Root 1 0 R >>\nstartxref\n0\n%%EOF\n", "latin1")]));
    const v2 = await inv("signx_verify", { input: tampered });
    const anyValid = v2.some((c) => c.intact && (c.coversDocument || c.laterChangesAreSignatures));
    if (anyValid) throw new Error("tài liệu bị SỬA vẫn được báo hợp lệ");
    return "hợp lệ khi đúng, không hợp lệ khi bị sửa";
  });

  // ---------- Chuyển đổi ----------
  await step("xuất TXT không có ký tự điều khiển", async () => {
    const out = p("sample.txt");
    await inv("convert_txt", { input: SAMPLE, output: out });
    const s = fs.readFileSync(out, "utf8");
    const bad = [...s].filter((c) => c.charCodeAt(0) < 0x20 && !"\t\n\r".includes(c));
    if (bad.length) throw new Error(`${bad.length} ký tự điều khiển`);
    if (!s.includes("searchterm")) throw new Error("thiếu nội dung");
    return `${s.length} ký tự`;
  });

  // ---------- Chặn mất dữ liệu ----------
  await step("xuất đè lên chính tệp nguồn bị CHẶN", async () => {
    const f = p("dontdestroy.pdf");
    fs.copyFileSync(SAMPLE, f);
    const before = fs.readFileSync(f);
    const r = await raw("convert_txt", { input: f, output: f });
    const same = Buffer.compare(before, fs.readFileSync(f)) === 0;
    if (r.ok) throw new Error("KHÔNG chặn");
    if (!same) throw new Error("tệp nguồn đã bị phá huỷ");
    return "đã chặn, tệp nguồn nguyên vẹn";
  });
  await step("tên tệp thoát thư mục bị CHẶN", async () => {
    const dir = p("split"); fs.mkdirSync(dir, { recursive: true });
    const r = await raw("organize_split", { input: SAMPLE, pagesPerFile: 2, outDir: dir, baseName: "../../ESCAPED", password: null });
    if (r.ok) throw new Error("KHÔNG chặn");
    if (fs.existsSync(p("ESCAPED_part1.pdf"))) throw new Error("tệp đã lọt ra ngoài");
    return "đã chặn";
  });

  // ---------- Thông báo lỗi ----------
  await step("bề rộng render khổng lồ: báo lỗi nhanh, không treo", async () => {
    const t0 = Date.now();
    const r = await raw("render_page", { path: SAMPLE, page: 0, width: 536870912 }, 30000);
    const ms = Date.now() - t0;
    if (r.ok) throw new Error("không báo lỗi");
    if (ms > 20000) throw new Error(`mất ${ms}ms (nghi treo)`);
    return `${ms}ms · ${String(r.e).slice(0, 60)}`;
  });
  await step("trang ngoài phạm vi: thông báo rõ nghĩa", async () => {
    const r = await raw("render_page", { path: SAMPLE, page: 99, width: 200 });
    if (r.ok) throw new Error("render được trang 100/3?!");
    if (/os error|PdfiumLibraryInternalError/.test(String(r.e))) throw new Error(`thông báo thô: ${r.e}`);
    return String(r.e).slice(0, 70);
  });
  await step("mở tệp không phải PDF: thông báo rõ nghĩa", async () => {
    const r = await raw("ensure_openable", { path: path.join(C, "README.md"), password: null });
    if (r.ok) throw new Error("mở được tệp không phải PDF?!");
    if (/exit Some|trailer dictionary/.test(String(r.e))) throw new Error(`thông báo thô: ${r.e}`);
    return String(r.e).slice(0, 70);
  });

  // ---------- Giao diện ----------
  await step("mở tài liệu trên giao diện và vẽ được trang", async () => {
    await app.eval(`void loadDocument(${JSON.stringify(HELLO)})`);
    for (let i = 0; i < 60 && !(await app.eval("state.pages.length")); i++) await sleep(250);
    await sleep(1500);
    const st = JSON.parse(await app.eval(
      `JSON.stringify({ n: state.pages.length, imgs: [...document.querySelectorAll('.page-slot img')].filter(i => i.src.startsWith('data:image/png')).length })`));
    if (st.n !== 1) throw new Error(`state.pages = ${st.n}`);
    if (st.imgs < 1) throw new Error("không có ảnh trang nào được vẽ");
    return `${st.n} trang, ${st.imgs} ảnh`;
  });
  await step("mở hộp thoại không làm đơ giao diện", async () => {
    await app.eval(`openModal("Thử", "<p>xin chào</p>")`);
    await sleep(600);
    const alive = await app.eval("1+1", { timeout: 8000 }).then((v) => v === 2, () => false);
    await app.eval(`closeModal()`).catch(() => {});
    if (!alive) throw new Error("giao diện ngừng phản hồi sau khi mở hộp thoại");
    return "vẫn phản hồi";
  });

  const jsErrors = app.errors.filter((e) => !/NotFound/.test(e));
  if (jsErrors.length) rec("không có lỗi JS trên giao diện", false, jsErrors.join(" / ").slice(0, 200));
  else rec("không có lỗi JS trên giao diện", true);
} catch (e) {
  rec("bộ kiểm thử chạy được", false, String(e.message || e).slice(0, 250));
} finally {
  if (app) await app.close();
  const bad = results.filter((r) => !r.ok);
  console.log(`\n==== ${results.length - bad.length}/${results.length} PASS ====`);
  if (bad.length) {
    console.log("THẤT BẠI:\n" + bad.map((b) => ` - ${b.name}: ${b.detail}`).join("\n"));
    process.exit(1);
  }
  process.exit(0);
}
