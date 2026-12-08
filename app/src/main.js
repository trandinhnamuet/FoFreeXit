const { invoke } = window.__TAURI__.core;
const $ = (id) => document.getElementById(id);

const PT_PER_PX = 96 / 72; // 1pt = 1.333px ở zoom 100%
const DPR = window.devicePixelRatio || 1;

const state = {
  path: null,
  pages: [],          // [{index,widthPt,heightPt}]
  zoom: 1.0,          // 1.0 = 100%
  slots: [],          // phần tử DOM theo trang
  visible: new Set(), // trang đang trong vùng nhìn
  current: 0,         // trang hiện tại (trên cùng vùng nhìn)
  hits: [],           // kết quả tìm kiếm
  hitIdx: -1,
  textLayers: {},     // cache hộp ký tự theo trang
  tool: null,         // công cụ chú thích đang chọn
  color: [255, 230, 0], // màu chú thích (RGB)
  annotSpecs: [],     // chú thích chưa lưu
  selectedId: null,   // annotation đang chọn
  recentColors: [],   // màu dùng gần đây
  undoStack: [],      // snapshot {annotSpecs,pagePlan} trước mỗi hành động (Ctrl+Z)
  redoStack: [],
  pagePlan: [],       // [{kind:'existing'|'blank', source, srcIndex, widthPt, heightPt, rotationDelta, crop}]
  organizeMode: false,
  orgSelected: new Set(), // index trong pagePlan đang chọn (chế độ Tổ chức trang)
  orgAnchor: null,        // index neo cho Shift-click chọn dải
  orgThumbs: new Map(),   // cache dataURL thumbnail theo "source#srcIndex" (tránh render lại khi chọn/xoay)
  // ----- Phase 4: Sửa nội dung -----
  editMode: false,
  editPage: 0,            // trang đang sửa
  editBase: null,         // file làm việc hiện tại (mỗi op materialize ra file tạm mới)
  editUndo: [],           // stack đường dẫn editBase trước mỗi op
  editRedo: [],
  editObjects: [],        // ObjectInfo của editPage (đọc lại từ editBase sau mỗi op)
  editSel: null,          // index object đại diện đang chọn
  editSelRuns: [],        // mọi run thuộc khung đang chọn (dòng text = nhiều run)
  editScale: 1,           // px/pt của ảnh stage
  editArm: null,          // 'text' | 'image' khi đang chờ click đặt; null = không
  editPendingImage: null, // đường dẫn ảnh chờ đặt (Thêm ảnh)
  editPendingPoint: null, // điểm PDF chờ mở ô sửa (đúp chuột từ viewer thường)
  editZoom: 1,            // zoom stage sửa (1.0 = 100% như viewer)
  editColor: [0, 0, 0],   // màu chữ áp khi sửa/thêm text
  editTemps: [],          // mọi file tạm đã materialize trong phiên sửa (để dọn)
  secMode: false,         // thanh Bảo mật (Phase 5) đang mở
  redactMarks: [],        // [{page, rect{left,bottom,right,top}}] chờ áp dụng
  formMode: false,        // thanh Form (Phase 6) đang mở
  formFields: [],         // field đọc từ tài liệu hiện tại
  convMode: false,        // thanh Chuyển đổi (Phase 7) đang mở
};
const UNDO_LIMIT = 50;
let annotIdSeq = 1;
const PRESET_COLORS = [
  [255, 230, 0], [255, 145, 0], [255, 0, 0], [233, 30, 99],
  [156, 39, 176], [63, 81, 181], [33, 150, 243], [0, 188, 212],
  [0, 150, 136], [76, 175, 80], [0, 0, 0], [120, 120, 120],
];

function displaySize(p) {
  return {
    w: Math.round(p.widthPt * PT_PER_PX * state.zoom),
    h: Math.round(p.heightPt * PT_PER_PX * state.zoom),
  };
}

// <renderw-start>
// Bề rộng (px) gửi cho render_page ở khung xem chính. Zoom tối đa 500% × màn
// HiDPI × trang khổ lớn (bản vẽ A0 ≈ 3200 px ở 100%) cho ảnh hàng tỉ điểm ảnh:
// bitmap RGBA vài GB + chuỗi base64 hàng trăm MB qua IPC → app hết bộ nhớ hoặc
// đơ cả phút (đo: bề rộng 20000 px trang Letter mất 108 s, 2 GB). Giới hạn TỔNG
// điểm ảnh; vượt thì render nhỏ hơn và để CSS co giãn lên (cùng cách đang dùng
// cho ảnh cũ trong lúc kéo zoom). Trang thường ở zoom thường không bị chạm tới.
const MAX_RENDER_PIXELS = 48e6;
function viewerRenderWidth(p, zoom, dpr) {
  const w = Math.max(1, Math.round(p.widthPt * PT_PER_PX * zoom * dpr));
  const h = w * (p.heightPt / p.widthPt);
  if (!(w * h > MAX_RENDER_PIXELS)) return w;
  return Math.max(1, Math.floor(Math.sqrt(MAX_RENDER_PIXELS * (p.widthPt / p.heightPt))));
}
// <renderw-end>

// ---------- Toạ độ trang: không gian PDF (CHƯA xoay) <-> khung hiển thị ----------
// Char box / kết quả tìm / annotation / redaction đều ở không gian người dùng
// PDF CHƯA xoay; ảnh render (widthPt×heightPt) đã áp /Rotate và chỉ phủ hộp
// trang hiển thị (CropBox ∩ MediaBox, gốc có thể khác 0 hoặc âm). "View" =
// điểm (pt) tính từ góc TRÊN-trái trang đang hiển thị; px màn hình = pt × scale.
// Backend cũ không trả rotation/box* → dự phòng: xoay 0, hộp (0,0,widthPt,heightPt)
// — y hệt công thức cũ `x`, `heightPt − y`.
function pageGeom(p) {
  const r = (((Number(p.rotation) || 0) % 360) + 360) % 360;
  const rot = r === 90 || r === 180 || r === 270 ? r : 0;
  if (Number.isFinite(p.boxWidth) && Number.isFinite(p.boxHeight) && p.boxWidth > 0 && p.boxHeight > 0) {
    return { rot, L: Number(p.boxLeft) || 0, B: Number(p.boxBottom) || 0, BW: p.boxWidth, BH: p.boxHeight };
  }
  // Không có hộp: gốc (0,0), kích thước CHƯA xoay suy từ khung hiển thị.
  return rot === 90 || rot === 270
    ? { rot, L: 0, B: 0, BW: p.heightPt, BH: p.widthPt }
    : { rot, L: 0, B: 0, BW: p.widthPt, BH: p.heightPt };
}

// Điểm PDF (ux,uy) → điểm view {x,y} (pt từ góc trên-trái trang hiển thị).
function pdfToView(p, ux, uy) {
  const g = pageGeom(p);
  switch (g.rot) {
    case 90: return { x: uy - g.B, y: ux - g.L };
    case 180: return { x: g.BW - (ux - g.L), y: uy - g.B };
    case 270: return { x: g.BH - (uy - g.B), y: g.BW - (ux - g.L) };
    default: return { x: ux - g.L, y: g.BH - (uy - g.B) };
  }
}

// Điểm view {x,y} (pt từ góc trên-trái) → điểm PDF {ux,uy} chưa xoay.
function viewToPdf(p, x, y) {
  const g = pageGeom(p);
  switch (g.rot) {
    case 90: return { ux: g.L + y, uy: g.B + x };
    case 180: return { ux: g.L + g.BW - x, uy: g.B + y };
    case 270: return { ux: g.L + g.BW - y, uy: g.B + g.BH - x };
    default: return { ux: g.L + x, uy: g.B + g.BH - y };
  }
}

// Rect PDF {left,bottom,right,top} → rect view {x,y,w,h} (pt). Xoay 90/270 thì
// rộng/cao đổi chỗ; w/h lấy thẳng từ kích thước rect (xoay 0 khớp đúng công thức cũ).
function pdfRectToView(p, r) {
  const a = pdfToView(p, r.left, r.top);
  const b = pdfToView(p, r.right, r.bottom);
  const swap = pageGeom(p).rot % 180 === 90;
  return {
    x: Math.min(a.x, b.x),
    y: Math.min(a.y, b.y),
    w: swap ? r.top - r.bottom : r.right - r.left,
    h: swap ? r.right - r.left : r.top - r.bottom,
  };
}

// Hai góc view (pt) → rect PDF {left,bottom,right,top} (min/max sau biến đổi).
function viewRectToPdf(p, x0, y0, x1, y1) {
  const a = viewToPdf(p, x0, y0);
  const b = viewToPdf(p, x1, y1);
  return {
    left: Math.min(a.ux, b.ux),
    right: Math.max(a.ux, b.ux),
    bottom: Math.min(a.uy, b.uy),
    top: Math.max(a.uy, b.uy),
  };
}

// Độ dời view (dx,dy pt; y xuống) → độ dời PDF {dx,dy} (y lên) — kéo di chuyển.
function viewDeltaToPdf(p, dx, dy) {
  switch (pageGeom(p).rot) {
    case 90: return { dx: dy, dy: dx };
    case 180: return { dx: -dx, dy: dy };
    case 270: return { dx: -dy, dy: -dx };
    default: return { dx: dx, dy: -dy };
  }
}

// ---------- Khởi tạo ----------

function shortName(path) {
  return path.split(/[\\/]/).pop();
}

// Phân loại lỗi mở tệp từ backend (chuỗi lỗi PDFium / IO / qpdf).
// Không tìm thấy / không đọc được tệp → sửa qua QPDF cũng vô ích (và tốn vài giây).
function isNotFoundError(e) {
  return /os error [23]\b|code:\s*[23]\b|NotFound|not found|No such file|kh\u00f4ng t\u00ecm th\u1ea5y|FileError/i.test(String(e));
}
function isPasswordError(e) {
  return /PasswordError|invalid password/i.test(String(e));
}

// Đường dẫn file tạm trong thư mục temp của hệ thống.
async function tempFilePath(name) {
  const P = window.__TAURI__.path;
  return P.join(await P.tempDir(), name);
}

// Hộp thoại nhập mật khẩu cho tệp PDF có mã hoá. Đúng mật khẩu → giải mã ra
// 1 file tạm và trả đường dẫn file đó; Huỷ/đóng hộp thoại → null.
function askPasswordAndDecrypt(path) {
  return new Promise((resolve) => {
    const box = openModal(t("viewer.pwTitle"), `
      <p class="muted">${t("viewer.pwIntro", { name: escapeHtml(shortName(path)) })}</p>
      <label for="openPwInput">${t("viewer.pwLabel")}</label>
      <input type="password" id="openPwInput" autocomplete="current-password">
      <div class="err" id="openPwErr"></div>
      <div class="foot"><button id="openPwCancel">${t("common.cancel")}</button><button id="openPwOk" class="primary">${t("common.ok")}</button></div>
    `);
    const inp = box.querySelector("#openPwInput");
    const err = box.querySelector("#openPwErr");
    const ok = box.querySelector("#openPwOk");
    let done = false;
    let busy = false;
    const finish = (v) => {
      if (done) return;
      done = true;
      obs.disconnect();
      if (ok.isConnected) closeModal();
      resolve(v);
    };
    // Hộp thoại bị đóng bằng Esc / bấm nền / modal khác thay thế → coi như Huỷ.
    const obs = new MutationObserver(() => {
      if (!ok.isConnected || $("modalOverlay").classList.contains("hidden")) finish(null);
    });
    obs.observe($("modalOverlay"), { attributes: true, attributeFilter: ["class"] });
    obs.observe(box, { childList: true });
    const fail = (e) => {
      busy = false;
      ok.disabled = false;
      if (done) return;
      err.textContent = isPasswordError(e) ? t("viewer.pwWrong") : t("viewer.pwErr", { e });
      inp.focus();
      inp.select();
    };
    const submit = async () => {
      if (busy || done) return;
      const pw = inp.value;
      if (!pw) { err.textContent = t("viewer.pwEmpty"); inp.focus(); return; }
      busy = true;
      ok.disabled = true;
      err.textContent = t("viewer.pwChecking");
      try {
        // Kiểm tra nhanh bằng PDFium (sai mật khẩu → PasswordError tức thì,
        // không phải chờ qpdf thử hết các kiểu mã hoá mật khẩu).
        await invoke("organize_identity_plan", { path, password: pw });
      } catch (e) {
        fail(e);
        return;
      }
      try {
        // ensure_openable chỉ xác nhận mở được (trả lại CHÍNH tệp đã mã hoá) —
        // các lệnh khác mở tệp không kèm mật khẩu nên cần 1 bản đã giải mã.
        const out = await tempFilePath(`ff_decrypted_${Date.now()}.pdf`);
        await invoke("security_decrypt", { input: path, password: pw, output: out });
        const usable = await invoke("ensure_openable", { path: out, password: null });
        if (done) return;
        busy = false;
        finish(usable);
      } catch (e) {
        fail(e);
      }
    };
    ok.addEventListener("click", submit);
    box.querySelector("#openPwCancel").addEventListener("click", () => finish(null));
    inp.addEventListener("keydown", (e) => {
      if (e.key === "Enter") { e.preventDefault(); submit(); }
    });
  });
}

let documentLoadSeq = 0;
// Chọn nơi lưu là hộp thoại hệ điều hành (JS vẫn chạy phía sau): nếu trong lúc
// đó một tài liệu khác được nạp (kết quả nền xong, mở từ nơi khác…), thao tác
// lưu đọc `state.path` SAU hộp thoại sẽ áp dụng lên tài liệu KHÁC với cái người
// dùng định lưu. Chụp (đường dẫn, lượt nạp) TRƯỚC hộp thoại, kiểm tra SAU nó.
function docSnap() { return { path: state.path, seq: documentLoadSeq }; }
function docSnapStale(s) {
  if (state.path === s.path && documentLoadSeq === s.seq) return false;
  $("status").textContent = t("shell.docChangedDuringSave");
  return true;
}
// Trả về "ok" | "cancelled" (huỷ nhập mật khẩu / yêu cầu mở file đã cũ)
// | "missing" (không tìm thấy tệp) | "error".
async function loadDocument(path) {
  const seq = ++documentLoadSeq;
  // Mở tệp TRƯỚC, chỉ khi thành công mới xoá trạng thái tài liệu cũ — mở lỗi
  // (tệp gần đây đã bị xoá…) không được làm mất chú thích chưa lưu.
  const prevPath = state.path;
  let loaded = false;
  try {
    let meta;
    let openedPath = path;
    try {
      meta = await invoke("open_document", { path });
    } catch (e) {
      if (seq !== documentLoadSeq) return "cancelled";
      if (isNotFoundError(e)) throw e;
      if (isPasswordError(e)) {
        // Tệp có mật khẩu → hỏi mật khẩu, mở bản đã giải mã (file tạm) nhưng
        // vẫn hiển thị/ghi "gần đây" theo đường dẫn GỐC.
        const usable = await askPasswordAndDecrypt(path);
        if (seq !== documentLoadSeq) {
          if (usable) invoke("edit_cleanup", { paths: [usable] }).catch(() => {});
          return "cancelled";
        }
        if (!usable) {
          $("status").textContent = t("viewer.pwCancelled", { name: shortName(path) });
          return "cancelled"; // Huỷ → giữ nguyên tài liệu đang mở
        }
        openedPath = usable;
        meta = await invoke("open_document", { path: usable });
      } else {
        // File hỏng (xref/trailer sai) — tự sửa qua QPDF rồi mở lại (Phase 3).
        const usable = await invoke("ensure_openable", { path, password: null });
        if (seq !== documentLoadSeq) {
          if (usable !== path) invoke("edit_cleanup", { paths: [usable] }).catch(() => {});
          return "cancelled";
        }
        if (usable === path) throw e;
        openedPath = usable;
        meta = await invoke("open_document", { path: usable });
      }
    }
    if (seq !== documentLoadSeq) {
      if (openedPath !== path) invoke("edit_cleanup", { paths: [openedPath] }).catch(() => {});
      return "cancelled";
    }
    // Tệp có mật khẩu/hỏng được mở qua bản tạm (giải mã/sửa): giữ đường dẫn
    // GỐC cho tên mặc định khi Tách/Bates/Lưu… và dọn bản tạm của tài liệu
    // trước (bản giải mã là bản RÕ — không được để lại trong %TEMP%).
    const prevTemp = state.tempPath;
    state.origPath = path;
    state.tempPath = openedPath !== path ? openedPath : null;
    if (prevTemp && prevTemp !== openedPath) invoke("edit_cleanup", { paths: [prevTemp] }).catch(() => {});
    state.path = openedPath;
    state.textLayers = {};
    state.hits = [];
    state.hitIdx = -1;
    state.current = 0;
    // Ô sửa text box, thanh định dạng và popup ghi chú/màu gắn vào <body> hoặc
    // lớp trang cũ: dựng lại trang KHÔNG gỡ được chúng → treo lơ lửng trên tài
    // liệu mới (popup ghi chú còn đẩy một bước undo của tài liệu cũ vào stack
    // của tài liệu mới). Phải gọi TRƯỚC khi xoá annotSpecs/pages cũ vì
    // finishEditing còn tra spec và hình học trang của tài liệu cũ.
    finishEditing();
    closeNotePopup();
    closeColorPopover();
    state.annotSpecs = [];
    // Chú thích có sẵn mang id theo VỊ TRÍ ("x:<trang>:<chỉ số>") nên id cũ vẫn
    // khớp một chú thích THẬT của tài liệu mới: không xoá thì tài liệu vừa mở
    // hiện sẵn một vùng chọn và phím Delete xoá nhầm chú thích của nó.
    state.selectedId = null;
    state.undoStack = [];
    state.redoStack = [];
    state.redactMarks = [];
    updateRedactButtons();
    state.formFields = [];
    updateUndoRedoButtons();
    setTool(null);
    updateAnnotCount();
    if (window.AnnotExt) AnnotExt.onDocLoaded(); // đọc chú thích có sẵn trong file
    buildComments();
    // Hộp thoại mở cho tài liệu TRƯỚC (Thuộc tính, Đính kèm…) chỉ còn dữ liệu
    // cũ và nút Lưu của nó tự im lặng bỏ qua → đóng hẳn thay vì để treo trên
    // tài liệu mới. Hộp thoại mở TRONG chính lượt nạp này (hỏi mật khẩu) có
    // cùng docSeq nên không bị đụng tới.
    // Trừ hộp thoại không gắn với tài liệu nào (dataset.global: Cài đặt AI…) —
    // đóng nó là mất khoá API người dùng đang gõ dở mà chẳng có lý do.
    if (!$("modalOverlay").classList.contains("hidden") &&
        $("modalOverlay").dataset.global !== "1" &&
        Number($("modalOverlay").dataset.docSeq) !== seq) closeModal();
    $("searchBox").value = "";
    $("searchCount").textContent = "—";

    state.pages = meta.pages;
    loaded = true;
    buildPages();
    buildThumbnails();
    state.outline = meta.outline || [];
    buildOutline(state.outline);
    $("status").textContent = t("viewer.docInfo", { n: meta.pageCount, name: shortName(path) });
    updatePageTotal();
    updateCurrentPage();
    updateZoomLabel();
    if (window.Shell) Shell.onDocLoaded(path, meta);

    // Khởi tạo plan mặc định ngay (tất cả trang theo thứ tự gốc).
    // Load plan thực tế ở background để không block UI khi mở file.
    // Cùng dạng khe với organize_identity_plan (buildOrganizeGrid/organize_apply dùng).
    const tmpPlan = state.pages.map((p) => ({
      kind: "existing", source: null, srcIndex: p.index,
      widthPt: null, heightPt: null, rotationDelta: 0, crop: null,
    }));
    const tmpJson = JSON.stringify(tmpPlan);
    state.pagePlan = tmpPlan;
    invoke("organize_identity_plan", { path: openedPath, password: null })
      .then((plan) => {
        // Chỉ thay khi vẫn là tài liệu này và plan tạm chưa bị người dùng sửa.
        if (seq !== documentLoadSeq || state.path !== openedPath || JSON.stringify(state.pagePlan) !== tmpJson) return;
        state.pagePlan = plan;
        if (state.organizeMode && JSON.stringify(plan) !== tmpJson) buildOrganizeGrid();
      })
      .catch(() => {});
    state.orgSelected = new Set();
    state.orgAnchor = null;
    state.orgThumbs = new Map();
    if (state.organizeMode) buildOrganizeGrid();
    if (state.formMode) refreshFormCount();
    return "ok";
  } catch (e) {
    if (seq !== documentLoadSeq) return "cancelled";
    if (!loaded) state.path = prevPath;
    $("status").textContent = !loaded && isNotFoundError(e)
      ? t("viewer.errNotFound", { name: shortName(path) })
      : t("viewer.errOpen", { e });
    return loaded ? "ok" : isNotFoundError(e) ? "missing" : "error";
  }
}

async function boot() {
  // Cửa sổ được tạo ẨN (tauri.conf.json visible:false) để user không thấy
  // khung trắng ĐƠ trong lúc WebView khởi tạo — hiện NGAY khi UI chạy tới
  // đây (đã tương tác được), splash che nốt phần nạp tài liệu đầu tiên.
  try {
    const w = window.__TAURI__.window.getCurrentWindow();
    await w.show();
    await w.setFocus();
  } catch (_) { /* chạy ngoài Tauri (harness test) */ }
  // Nếu app được mở qua "Open with FoFreeXit" / double-click file PDF trong
  // Explorer, Windows truyền đường dẫn file qua command-line — ưu tiên mở nó.
  const [fromExplorer, sample] = await Promise.all([
    invoke("initial_file").catch(() => null),
    invoke("default_pdf").catch(() => null), // chỉ bản dev mới có file mẫu
  ]);
  const splash = $("bootSplash");
  if (splash) {
    splash.classList.add("hide");
    setTimeout(() => splash.remove(), 400);
  }
  const first = fromExplorer || sample;
  if (!first) { showStartScreen(); return; }
  const r = await loadDocument(first);
  if (r !== "ok" && !state.path) showStartScreen(true);
}

// ---------- Màn hình Bắt đầu (chưa mở tài liệu) ----------
// Mở app không kèm tệp (bản portable) → như Foxit: nút Mở tệp + Tệp gần đây,
// thay vì báo lỗi "không tìm thấy tệp mẫu" và hiện 0 trang.
function readRecentFiles() {
  try {
    const v = JSON.parse(localStorage.getItem("ff.recent") || "[]");
    return Array.isArray(v) ? v.filter((p) => typeof p === "string" && p).slice(0, 8) : [];
  } catch (_) { return []; }
}
function showStartScreen(keepStatus = false) {
  if (state.path) return;
  const box = $("pages");
  const recent = readRecentFiles();
  box.innerHTML = `
    <div class="start-screen">
      <div class="start-card">
        <svg class="start-mark" viewBox="0 0 24 24" aria-hidden="true">
          <rect x="3" y="2" width="18" height="20" rx="4" fill="var(--accent)"/>
          <path d="M8.5 7.5h7M8.5 11.5h5M8.5 7.5v9" stroke="#fff" stroke-width="2" stroke-linecap="round" fill="none"/>
        </svg>
        <h2>${t("viewer.startTitle")}</h2>
        <button class="primary start-open"><i data-icon="folder-open"></i>${t("viewer.startOpen")}</button>
        <p class="muted">${t("viewer.startDrop")}</p>
        ${recent.length ? `<div class="start-recent">
          <div class="start-recent-h">${t("viewer.startRecent")}</div>
          ${recent.map((p) => `<button class="start-recent-item" data-path="${escapeHtml(p)}" title="${escapeHtml(p)}">
            <i data-icon="file-pdf"></i><span>${escapeHtml(shortName(p))}</span></button>`).join("")}
        </div>` : ""}
      </div>
    </div>`;
  if (typeof applyIcons === "function") applyIcons(box);
  box.querySelector(".start-open").addEventListener("click", () => $("openBtn").click());
  box.querySelectorAll(".start-recent-item").forEach((b) => {
    b.addEventListener("click", async () => {
      const path = b.dataset.path;
      const r = await loadDocument(path);
      if (r === "missing") {
        try {
          const list = JSON.parse(localStorage.getItem("ff.recent") || "[]");
          localStorage.setItem("ff.recent", JSON.stringify(
            list.filter((p) => String(p).toLowerCase() !== path.toLowerCase())));
        } catch (_) {}
        showStartScreen(true);
      }
    });
  });
  $("pageTotal").textContent = "—";
  if (!keepStatus) $("status").textContent = t("viewer.startStatus");
}

async function openFile() {
  try {
    const path = await invoke("pick_pdf");
    if (path) loadDocument(path);
  } catch (e) {
    $("status").textContent = t("viewer.errPick", { e });
  }
}

let pageObserver;

function buildPages() {
  const container = $("pages");
  container.innerHTML = "";
  state.slots = [];
  state.visible.clear();
  paintedPages.clear();

  for (const p of state.pages) {
    const slot = document.createElement("div");
    slot.className = "page-slot";
    slot.dataset.index = p.index;
    const { w, h } = displaySize(p);
    slot.style.width = w + "px";
    slot.style.height = h + "px";

    const ph = document.createElement("div");
    ph.className = "ph";
    ph.textContent = t("viewer.pageN", { n: p.index + 1 });
    slot.appendChild(ph);

    const overlay = document.createElement("div");
    overlay.className = "overlay";
    slot.appendChild(overlay);

    const annotlayer = document.createElement("div");
    annotlayer.className = "annotlayer";
    slot.appendChild(annotlayer);

    container.appendChild(slot);
    state.slots[p.index] = slot;
  }

  if (pageObserver) pageObserver.disconnect();
  pageObserver = new IntersectionObserver(onIntersect, {
    root: $("viewport"),
    rootMargin: "500px 0px",
    threshold: 0.01,
  });
  for (const slot of state.slots) pageObserver.observe(slot);
  $("viewport").scrollTop = 0;
}

function onIntersect(entries) {
  for (const e of entries) {
    const idx = Number(e.target.dataset.index);
    if (e.isIntersecting) {
      state.visible.add(idx);
      renderSlot(idx);
    } else {
      state.visible.delete(idx);
    }
  }
  updateCurrentPage();
}

function zoomKey() {
  return state.zoom.toFixed(3);
}

// ---------- Hàng đợi render ----------
// Cuộn nhanh qua tài liệu lớn từng bắn HÀNG TRĂM lệnh render cùng lúc (mỗi
// trang lướt qua 1 lệnh) → backend nghẽn, trang đang xem phải chờ hết các
// trang đã lướt qua. Hàng đợi: chạy tối đa RENDER_CONCURRENCY lệnh, ưu tiên
// trang gần trang hiện tại, thumbnail xếp sau; việc đã lỗi thời (trang đã cuộn
// khỏi vùng nhìn, đổi tài liệu/zoom) bị bỏ trước khi gửi xuống backend.
const RENDER_CONCURRENCY = 2;
const RENDER_SKIPPED = Symbol("render-skipped");
const renderQueue = [];
let renderActive = 0;
let renderSeq = 0;
function scheduleRender(prio, alive, run) {
  return new Promise((resolve, reject) => {
    renderQueue.push({ prio, alive, run, resolve, reject, seq: ++renderSeq });
    pumpRender();
  });
}
function pumpRender() {
  while (renderActive < RENDER_CONCURRENCY && renderQueue.length) {
    let best = 0;
    for (let i = 1; i < renderQueue.length; i++) {
      const a = renderQueue[i], b = renderQueue[best];
      if (a.prio() < b.prio() || (a.prio() === b.prio() && a.seq < b.seq)) best = i;
    }
    const job = renderQueue.splice(best, 1)[0];
    if (!job.alive()) { job.resolve(RENDER_SKIPPED); continue; }
    renderActive++;
    Promise.resolve()
      .then(job.run)
      .then(job.resolve, job.reject)
      .finally(() => { renderActive--; pumpRender(); });
  }
}

// <evict-start>
// Giới hạn bộ nhớ: mỗi trang đã vẽ giữ 1 ảnh PNG data URL (~1-2 MB chuỗi base64
// cho trang khổ A4 ở màn HiDPI) + hộp ký tự + hàng trăm <span> lớp text. Không
// giải phóng thì cuộn hết tài liệu 1000 trang là GIỮ LẠI cả nghìn ảnh (hàng GB
// bộ nhớ WebView) và hàng chục nghìn node DOM. Chỉ giữ PAGE_KEEP trang đã vẽ
// gần trang hiện tại nhất (+ mọi trang đang trong vùng nhìn); trang xa bị gỡ
// ảnh/text, quay lại thì render lại (renderedZoom rỗng).
const PAGE_KEEP = 24;
const paintedPages = new Set(); // index các trang đang giữ ảnh đã vẽ

function evictPage(idx) {
  paintedPages.delete(idx);
  const slot = state.slots[idx];
  if (!slot) return;
  slot._renderToken = (slot._renderToken || 0) + 1; // huỷ lần render đang bay
  slot.dataset.renderedZoom = "";
  const img = slot.querySelector("img");
  if (img) img.remove();
  const layer = slot.querySelector(".textlayer");
  if (layer) layer.replaceChildren();
  delete state.textLayers[idx];
  if (!slot.querySelector(".ph")) {
    const ph = document.createElement("div");
    ph.className = "ph";
    ph.textContent = t("viewer.pageN", { n: idx + 1 });
    slot.insertBefore(ph, slot.firstChild);
  }
}

function trimPaintedPages() {
  if (paintedPages.size <= PAGE_KEEP) return;
  const cur = state.current;
  const far = [...paintedPages]
    .filter((i) => !state.visible.has(i))
    .sort((a, b) => Math.abs(b - cur) - Math.abs(a - cur));
  for (const i of far) {
    if (paintedPages.size <= PAGE_KEEP) break;
    evictPage(i);
  }
}
// <evict-end>

async function renderSlot(idx) {
  const slot = state.slots[idx];
  if (!slot) return;
  if (slot.dataset.renderedZoom === zoomKey()) return; // đã render ở zoom này
  const key = zoomKey();
  slot.dataset.renderedZoom = key;
  const docPath = state.path;
  const token = (slot._renderToken = (slot._renderToken || 0) + 1);
  // Lần render mới hơn của cùng trang (zoom/ẩn chú thích đổi) đã thay thế.
  const current = () =>
    state.path === docPath && state.slots[idx] === slot && slot._renderToken === token;

  const p = state.pages[idx];
  const renderWidth = viewerRenderWidth(p, state.zoom, DPR);
  try {
    const dataUrl = await scheduleRender(
      () => Math.abs(idx - state.current),
      () => current() && state.visible.has(idx),
      () => {
        // Chú thích có sẵn đang sửa/xoá: render ẩn chúng (lớp preview vẽ thay).
        const hide = window.AnnotExt ? AnnotExt.hiddenIndices(idx) : [];
        slot.dataset.hideKey = hide.join(",");
        return hide.length
          ? invoke("annot_render_page", { path: docPath, page: idx, width: renderWidth, hide })
          : invoke("render_page", { path: docPath, page: idx, width: renderWidth });
      },
    );
    if (dataUrl === RENDER_SKIPPED) {
      // Trang đã cuộn khỏi vùng nhìn trước khi tới lượt → render lại khi quay lại.
      if (current()) slot.dataset.renderedZoom = "";
      return;
    }
    if (!current()) return; // kết quả lỗi thời — bản render mới hơn sẽ vẽ
    let img = slot.querySelector("img");
    if (!img) {
      img = document.createElement("img");
      img.decoding = "async"; // giải mã PNG ngoài luồng chính → cuộn không giật
      slot.insertBefore(img, slot.firstChild);
    }
    img.src = dataUrl;
    const ph = slot.querySelector(".ph");
    if (ph) ph.remove();
    paintedPages.add(idx);
    trimPaintedPages();
    buildTextLayer(idx);
    drawAnnotsForPage(idx);
  } catch (e) {
    if (!current()) return; // lỗi của tài liệu/lần render cũ — bỏ qua
    slot.dataset.renderedZoom = ""; // cho phép thử lại
    $("status").textContent = t("viewer.errRender", { n: idx + 1, e });
  }
}

// Dựng lớp text trong suốt cho phép chọn & copy text trên ảnh trang.
async function buildTextLayer(idx) {
  const slot = state.slots[idx];
  if (!slot) return;
  const path = state.path;
  const loadSeq = documentLoadSeq;
  let layer = slot.querySelector(".textlayer");
  if (!layer) {
    layer = document.createElement("div");
    layer.className = "textlayer";
    slot.appendChild(layer);
  }
  let boxes = state.textLayers[idx];
  if (!boxes) {
    try {
      boxes = await invoke("page_text_layer", { path, page: idx });
      if (loadSeq !== documentLoadSeq || state.path !== path || state.slots[idx] !== slot) return;
      if (!paintedPages.has(idx)) return; // trang đã bị gỡ ảnh trong lúc chờ → đừng dựng lại text
      state.textLayers[idx] = boxes;
    } catch {
      return;
    }
  }
  const p = state.pages[idx];
  const scale = PT_PER_PX * state.zoom;
  const rot = pageGeom(p).rot;
  layer.innerHTML = "";
  const frag = document.createDocumentFragment();

  // Gom ký tự thành "từ" (mỗi từ = 1 span) để double-click chọn cả từ,
  // kéo/Shift+Click chọn dải, và copy giữ khoảng trắng (chèn text node " ").
  // Gom trong không gian PDF CHƯA xoay (dòng chữ nằm ngang ở đó kể cả khi
  // trang có /Rotate); span dựng theo khung chưa xoay rồi xoay theo trang.
  let word = null;
  const flush = () => {
    if (word && word.text) {
      const w = (word.right - word.left) * scale;
      const h = (word.top - word.bottom) * scale;
      const v = pdfRectToView(p, word);
      const span = document.createElement("span");
      span.textContent = word.text;
      if (rot === 0) {
        span.style.left = v.x * scale + "px";
        span.style.top = v.y * scale + "px";
      } else {
        // transform-origin 0 0 (CSS): chọn góc neo sao cho khung sau khi
        // xoay (chiều kim đồng hồ, như /Rotate) phủ đúng rect view của từ.
        const X = v.x * scale, Y = v.y * scale, VW = v.w * scale, VH = v.h * scale;
        span.style.left = (rot === 270 ? X : X + VW) + "px";
        span.style.top = (rot === 90 ? Y : Y + VH) + "px";
        span.style.transform = `rotate(${rot}deg)`;
      }
      span.style.width = Math.max(w, 1) + "px";
      span.style.height = h + "px";
      span.style.fontSize = h * 0.82 + "px";
      span.style.lineHeight = h + "px";
      frag.appendChild(span);
    }
    word = null;
  };

  for (const b of boxes) {
    const isWs = !b.ch || /\s/.test(b.ch);
    if (isWs) {
      flush();
      frag.appendChild(document.createTextNode(b.ch && /\n/.test(b.ch) ? "\n" : " "));
      continue;
    }
    const h = b.top - b.bottom;
    if (h <= 0) continue;
    if (word) {
      const sameLine = Math.abs(b.bottom - word.bottom) <= 0.6 * (word.top - word.bottom);
      const gap = b.left - word.right;
      if (!sameLine || gap > 0.3 * (word.top - word.bottom)) {
        flush();
        frag.appendChild(document.createTextNode(" "));
      }
    }
    if (!word) {
      word = { text: b.ch, left: b.left, right: b.right, top: b.top, bottom: b.bottom };
    } else {
      word.text += b.ch;
      word.left = Math.min(word.left, b.left);
      word.right = Math.max(word.right, b.right);
      word.top = Math.max(word.top, b.top);
      word.bottom = Math.min(word.bottom, b.bottom);
    }
  }
  flush();
  layer.appendChild(frag);
}

function updateCurrentPage() {
  const vp = $("viewport");
  // Viewer đang ẩn (tab Trang / chế độ sửa): offsetTop của slot vô nghĩa →
  // giữ nguyên trang hiện tại thay vì nhảy về trang cuối.
  if (vp.classList.contains("hidden") || vp.offsetParent === null) return;
  const probe = vp.scrollTop + vp.clientHeight * 0.35;
  let cur = 0;
  for (const slot of state.slots) {
    if (!slot) continue;
    if (slot.offsetTop <= probe) cur = Number(slot.dataset.index);
    else break;
  }
  if (cur !== state.current) {
    state.current = cur;
    if (document.activeElement !== $("pageInput")) $("pageInput").value = cur + 1;
    document.querySelectorAll(".thumb").forEach((t) => {
      t.classList.toggle("active", Number(t.dataset.index) === cur);
    });
  }
}

function updatePageTotal() {
  $("pageTotal").textContent = state.pages.length || "—";
  $("pageInput").value = state.pages.length ? state.current + 1 : "";
}

function goToPageInput() {
  const n = parseInt($("pageInput").value, 10);
  if (!Number.isFinite(n)) { $("pageInput").value = currentPageIndex() + 1; return; }
  const idx = Math.max(0, Math.min(state.pages.length - 1, n - 1));
  goToPage(idx);
  $("pageInput").value = idx + 1;
}

function currentPageIndex() { return state.editMode ? state.editPage : state.current; }
function gotoPrevPage() { goToPage(Math.max(0, currentPageIndex() - 1)); }
function gotoNextPage() { goToPage(Math.min(state.pages.length - 1, currentPageIndex() + 1)); }

// ---------- Thumbnails ----------

let thumbObserver;
const THUMB_W = 130;
const THUMB_BLANK = "data:image/gif;base64,R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7";

function buildThumbnails() {
  const box = $("thumbs");
  box.innerHTML = "";
  if (thumbObserver) thumbObserver.disconnect();
  // Lazy: chỉ render thumbnail khi cuộn tới (quan trọng với file 1000+ trang).
  thumbObserver = new IntersectionObserver(onThumbIntersect, {
    root: box,
    rootMargin: "400px 0px",
    threshold: 0.01,
  });
  for (const p of state.pages) {
    const el = document.createElement("div");
    el.className = "thumb";
    el.dataset.index = p.index;
    // Giữ chỗ đúng tỉ lệ để placeholder có chiều cao (observer hoạt động đúng).
    const thumbH = Math.round(THUMB_W * (p.heightPt / p.widthPt));
    el.style.minHeight = thumbH + 18 + "px";
    // Ảnh giữ chỗ trong suốt 1×1 (nền trắng từ CSS): <img> chưa có src hiện
    // icon "ảnh hỏng" + chữ alt ("t0", "t1"…) trong lúc chờ render.
    el.innerHTML = `<img src="${THUMB_BLANK}" alt="${escapeHtml(t("viewer.pageAlt", { n: p.index + 1 }))}" style="height:${thumbH}px"/><div class="n">${p.index + 1}</div>`;
    el.addEventListener("click", () => goToPage(p.index));
    box.appendChild(el);
    thumbObserver.observe(el);
  }
}

function onThumbIntersect(entries) {
  for (const e of entries) {
    const el = e.target;
    el._inView = e.isIntersecting;
    if (!e.isIntersecting) continue;
    if (el.dataset.loaded) continue;
    el.dataset.loaded = "1";
    const idx = Number(el.dataset.index);
    const docPath = state.path;
    // Thumbnail xếp SAU trang chính trong hàng đợi render; đã cuộn khỏi khung
    // trước khi tới lượt thì bỏ (render lại khi cuộn tới lần nữa).
    scheduleRender(
      () => 1e6 + Math.abs(idx - state.current),
      () => state.path === docPath && el.isConnected && el._inView,
      () => invoke("render_page", { path: docPath, page: idx, width: 150 }),
    )
      .then((url) => {
        if (url === RENDER_SKIPPED || state.path !== docPath) { el.dataset.loaded = ""; return; }
        const img = el.querySelector("img");
        img.decoding = "async";
        img.src = url;
        img.style.height = ""; // trả lại auto theo tỉ lệ
        el.style.minHeight = "";
      })
      .catch(() => { el.dataset.loaded = ""; });
  }
}

// ---------- Outline ----------

function buildOutline(items) {
  const box = $("outline");
  box.innerHTML = "";
  if (!items.length) {
    box.innerHTML = `<div class="oitem muted">${t("viewer.noOutline")}</div>`;
    return;
  }
  for (const it of items) {
    const el = document.createElement("div");
    el.className = "oitem";
    el.style.paddingLeft = 6 + it.level * 14 + "px";
    el.textContent = it.title || t("viewer.untitled");
    el.title = el.textContent; // mục dài bị cắt "…" → rê chuột xem đủ
    if (it.pageIndex != null) {
      el.addEventListener("click", () => goToPage(it.pageIndex));
    } else {
      el.classList.add("muted");
    }
    box.appendChild(el);
  }
}

// ---------- Điều hướng ----------

function goToPage(idx) {
  // Chế độ Sửa nội dung: chuyển trang = nạp trang khác của editBase.
  if (state.editMode) { switchEditPage(idx); return; }
  const slot = state.slots[idx];
  if (slot) slot.scrollIntoView({ behavior: "smooth", block: "start" });
}

// Chuyển trang ACTIVE trong chế độ Sửa nội dung (undo/redo dùng chung
// editBase nên vẫn giữ nguyên các thay đổi đã áp ở trang khác).
// `scrollBlock`: "start" (nav nút/outline), "nearest" (đúp tại chỗ — không
// giật màn hình), null (người dùng đang tự cuộn — không cuộn hộ).
function switchEditPage(idx, scrollBlock) {
  const i = Math.max(0, Math.min(state.pages.length - 1, idx));
  if (i === state.editPage) {
    // Vẫn cuộn về trang active (gõ lại số trang sau khi đã cuộn đi xa).
    const slot = (state.editSlots || [])[i];
    if (slot && scrollBlock !== null) {
      slot.scrollIntoView({ block: scrollBlock || "start", behavior: "smooth" });
    }
    return;
  }
  const ce = $("editOverlay").querySelector(".edit-inline");
  if (ce) ce.remove(); // đóng ô sửa đang mở, không lưu
  state.editPage = i;
  state.editSel = null;
  selectEditObject(-1);
  $("pageInput").value = i + 1;
  loadEditPage();
  const slot = (state.editSlots || [])[i];
  if (slot && scrollBlock !== null) {
    slot.scrollIntoView({ block: scrollBlock || "start", behavior: "smooth" });
  }
}

// ---------- Chế độ sửa NHIỀU TRANG ----------
// Cột đủ mọi trang như viewer: trang active = #editPageWrap (img + overlay
// sửa được), trang khác render ảnh read-only LƯỜI khi cuộn tới. Đúp vào
// trang read-only → trang đó thành active + mở ô sửa ngay tại điểm đúp.

let editWrapEl = null; // #editPageWrap — giữ tham chiếu sống khi dựng lại cột
let editRoObserver = null;
const editVisibleRo = new Set(); // index các slot read-only đang trong khung nhìn

// Ảnh read-only hợp lệ khi CẢ editBase lẫn zoom chưa đổi từ lúc render.
function editRoStamp() {
  return state.editBase + "|" + state.editZoom.toFixed(3);
}

function sizeEditSlot(slot, p) {
  const w = editStageWidth(p);
  const h = Math.round((w * p.heightPt) / p.widthPt);
  slot.style.width = w + "px";
  slot.style.height = h + "px";
  // Slot active cao theo ảnh thật (CSS :has cho height auto) — nhưng lúc ảnh
  // CHƯA load mà để cao 0 thì cuộn ban đầu lệch cả cột và listener cuộn tự
  // chuyển nhầm trang active → luôn giữ tối thiểu chiều cao ước tính.
  slot.style.minHeight = h + "px";
}

function buildEditColumn() {
  const col = $("editPagesCol");
  editWrapEl = editWrapEl || $("editPageWrap");
  if (editWrapEl.parentElement) editWrapEl.remove(); // tách ra trước khi xoá cột
  col.innerHTML = "";
  editVisibleRo.clear();
  if (editRoObserver) editRoObserver.disconnect();
  state.editSlots = [];
  for (const p of state.pages) {
    const slot = document.createElement("div");
    slot.className = "edit-slot";
    slot.dataset.page = String(p.index);
    sizeEditSlot(slot, p);
    col.appendChild(slot);
    state.editSlots.push(slot);
  }
  placeEditWrap();
  editRoObserver = new IntersectionObserver(
    (entries) => {
      for (const en of entries) {
        const idx = Number(en.target.dataset.page);
        if (en.isIntersecting) {
          editVisibleRo.add(idx);
          fillRoSlot(idx);
        } else {
          editVisibleRo.delete(idx);
        }
      }
    },
    { root: $("editStage"), rootMargin: "300px" }
  );
  for (const slot of state.editSlots) editRoObserver.observe(slot);
}

// Đặt wrap sửa được vào slot của trang active; slot cũ quay về ảnh read-only.
function placeEditWrap() {
  const slot = (state.editSlots || [])[state.editPage];
  if (!slot || slot.contains(editWrapEl)) return;
  const old = editWrapEl.parentElement;
  const ro = slot.querySelector("img.edit-ro");
  if (ro) ro.remove();
  slot.dataset.rendered = ""; // slot này giờ hiển thị bằng wrap
  slot.appendChild(editWrapEl);
  if (old && old.classList && old.classList.contains("edit-slot")) {
    old.dataset.rendered = "";
    fillRoSlot(Number(old.dataset.page));
  }
}

// Render ảnh read-only cho 1 trang không-active nếu đang thấy và ảnh cũ đã
// stale; stamp chống render trùng khi observer + refresh gọi chồng nhau.
async function fillRoSlot(idx) {
  if (idx === state.editPage) return;
  const slot = (state.editSlots || [])[idx];
  if (!slot || !editVisibleRo.has(idx)) return;
  const stamp = editRoStamp();
  if (slot.dataset.rendered === stamp) return;
  slot.dataset.rendered = stamp;
  try {
    const url = await invoke("render_page", {
      path: state.editBase, page: idx, width: editStageWidth(state.pages[idx]),
    });
    // Trong lúc render: trang này thành active / có lượt mới hơn → bỏ kết quả.
    if (idx === state.editPage || slot.dataset.rendered !== stamp) return;
    let img = slot.querySelector("img.edit-ro");
    if (!img) {
      img = document.createElement("img");
      img.className = "edit-ro";
      img.alt = t("viewer.pageAlt", { n: idx + 1 });
      slot.appendChild(img);
    }
    img.src = url;
  } catch (_) {
    slot.dataset.rendered = ""; // để lần cuộn/refresh sau thử lại
  }
}

// Sau mỗi op/undo/redo/zoom: các trang read-only đang thấy render lại nếu cần
// (stamp đổi theo editBase + zoom nên gọi thoải mái, không render thừa).
function refreshRoSlots() {
  for (const idx of editVisibleRo) fillRoSlot(idx);
}

// ---------- Zoom ----------

// Bề rộng px của stage sửa theo mức zoom hiện tại (1.0 = 100% như viewer).
function editStageWidth(p) {
  return Math.max(200, Math.round(p.widthPt * PT_PER_PX * state.editZoom));
}

// Zoom chế độ Sửa nội dung: co giãn ảnh + overlay NGAY (mượt), render nét
// bằng PDFium sau khi ngừng thao tác.
function setEditZoom(z) {
  state.editZoom = Math.max(0.25, Math.min(4, z));
  const p = state.pages[state.editPage];
  if (!p) return;
  const w = editStageWidth(p);
  state.editScale = w / p.widthPt;
  $("editImg").style.width = w + "px";
  // Mọi slot trong cột co giãn theo ngay (ảnh cũ scale CSS, render nét sau).
  if (state.editSlots) {
    for (const pg of state.pages) sizeEditSlot(state.editSlots[pg.index], pg);
  }
  buildEditOverlay();
  updateZoomLabel();
  scheduleEditSharpRender();
}

let editSharpTimer = null;
function scheduleEditSharpRender() {
  clearTimeout(editSharpTimer);
  editSharpTimer = setTimeout(async () => {
    try {
      const seq = editLoadSeq;
      const p = state.pages[state.editPage];
      const url = await invoke("render_page", {
        path: state.editBase, page: state.editPage, width: editStageWidth(p),
      });
      if (seq !== editLoadSeq) return; // trang/file đã đổi trong lúc render
      $("editImg").src = url;
    } catch (_) { /* giữ ảnh cũ (đã co giãn CSS) */ }
    refreshRoSlots(); // các trang read-only đang thấy cũng render nét ở zoom mới
  }, 220);
}

function setZoom(z) {
  if (state.editMode) { setEditZoom(z); return; }
  finishEditing();
  closeNotePopup();
  closeColorPopover();
  state.zoom = Math.max(0.25, Math.min(5, z));
  // Phản hồi tức thì & mượt: chỉ đổi kích thước slot → ảnh sẵn có co giãn theo.
  for (const p of state.pages) {
    const slot = state.slots[p.index];
    if (!slot) continue;
    const { w, h } = displaySize(p);
    slot.style.width = w + "px";
    slot.style.height = h + "px";
  }
  // Overlay/annotation rẻ → vẽ lại ngay để bám theo.
  drawHighlightsForVisible();
  for (const idx of state.visible) drawAnnotsForPage(idx);
  updateZoomLabel();
  // Render NÉT bằng PDFium chỉ sau khi ngừng zoom (tránh flood gây lag/crash).
  scheduleSharpRerender();
}

let sharpTimer = null;
function scheduleSharpRerender() {
  clearTimeout(sharpTimer);
  sharpTimer = setTimeout(() => {
    for (const idx of state.visible) {
      const slot = state.slots[idx];
      if (slot) {
        slot.dataset.renderedZoom = ""; // buộc render lại ở zoom mới
        clearOverlay(slot);
      }
      renderSlot(idx);
    }
    drawHighlightsForVisible();
    for (const idx of state.visible) drawAnnotsForPage(idx);
  }, 180);
}

const ZOOM_PRESETS = [50, 75, 100, 125, 150, 200, 300, 400];
function buildZoomSelect() {
  const sel = $("zoomSelect");
  sel.innerHTML = "";
  for (const pct of ZOOM_PRESETS) {
    const o = document.createElement("option");
    o.value = pct; o.textContent = pct + "%";
    sel.appendChild(o);
  }
}
function updateZoomLabel() {
  const sel = $("zoomSelect");
  const pct = Math.round((state.editMode ? state.editZoom : state.zoom) * 100);
  let custom = sel.querySelector('option[data-custom="1"]');
  const matchesPreset = ZOOM_PRESETS.includes(pct);
  if (matchesPreset) {
    if (custom) custom.remove();
    sel.value = String(pct);
  } else {
    if (!custom) {
      custom = document.createElement("option");
      custom.dataset.custom = "1";
      sel.appendChild(custom);
    }
    custom.value = String(pct);
    custom.textContent = pct + "%";
    sel.value = String(pct);
  }
}

// Zoom giữ nguyên điểm dưới con trỏ chuột (Ctrl + lăn chuột).
function zoomAtPoint(newZoom, clientX, clientY) {
  const vp = $("viewport");
  const rect = vp.getBoundingClientRect();
  const px = clientX - rect.left;
  const py = clientY - rect.top;
  const cx = vp.scrollLeft + px;
  const cy = vp.scrollTop + py;
  const old = state.zoom;
  setZoom(newZoom);
  const f = state.zoom / old;
  vp.scrollLeft = cx * f - px;
  vp.scrollTop = cy * f - py;
}

function fitWidth() {
  if (!state.pages.length) return;
  if (state.editMode) {
    const p = state.pages[state.editPage];
    setEditZoom(($("editStage").clientWidth - 48) / (p.widthPt * PT_PER_PX));
    return;
  }
  const avail = $("viewport").clientWidth - 48;
  const p = state.pages[state.current] || state.pages[0];
  setZoom(avail / (p.widthPt * PT_PER_PX));
}

function fitPage() {
  if (!state.pages.length) return;
  if (state.editMode) {
    const st = $("editStage");
    const p = state.pages[state.editPage];
    setEditZoom(Math.min(
      (st.clientWidth - 48) / (p.widthPt * PT_PER_PX),
      (st.clientHeight - 48) / (p.heightPt * PT_PER_PX)
    ));
    return;
  }
  const vp = $("viewport");
  const availW = vp.clientWidth - 48;
  const availH = vp.clientHeight - 48;
  const p = state.pages[state.current] || state.pages[0];
  const zw = availW / (p.widthPt * PT_PER_PX);
  const zh = availH / (p.heightPt * PT_PER_PX);
  setZoom(Math.min(zw, zh));
}

// ---------- Tìm kiếm ----------

let searchTimer;
let searchSeq = 0;
async function runSearch() {
  const seq = ++searchSeq;
  const path = state.path;
  const loadSeq = documentLoadSeq;
  const q = $("searchBox").value.trim();
  clearAllHighlights();
  state.hits = [];
  state.hitIdx = -1;
  if (!q) { $("searchCount").textContent = "—"; return; }
  try {
    const hits = await invoke("search_document", {
      path,
      query: q,
      caseSensitive: $("searchCase").checked,
    });
    if (seq !== searchSeq || loadSeq !== documentLoadSeq || state.path !== path) return;
    state.hits = hits;
    $("searchCount").textContent = hits.length ? `0/${hits.length}` : "0";
    if (hits.length) gotoHit(0);
    drawHighlightsForVisible();
  } catch (e) {
    if (seq !== searchSeq || loadSeq !== documentLoadSeq || state.path !== path) return;
    $("searchCount").textContent = t("viewer.searchErrShort");
    $("status").textContent = t("viewer.errSearch", { e });
  }
}

function gotoHit(i) {
  if (!state.hits.length) return;
  state.hitIdx = (i + state.hits.length) % state.hits.length;
  const hit = state.hits[state.hitIdx];
  $("searchCount").textContent = `${state.hitIdx + 1}/${state.hits.length}`;
  goToPage(hit.pageIndex);
  // chờ cuộn rồi vẽ highlight
  setTimeout(() => { drawHighlightsForVisible(); }, 120);
}

function clearOverlay(slot) {
  const ov = slot.querySelector(".overlay");
  if (ov) ov.innerHTML = "";
}
function clearAllHighlights() {
  for (const slot of state.slots) if (slot) clearOverlay(slot);
}

function drawHighlightsForVisible() {
  clearAllHighlights();
  for (const idx of state.visible) drawHighlightsForPage(idx);
  // luôn vẽ trang chứa hit hiện tại (nếu chưa vẽ ở vòng trên — tránh vẽ trùng)
  if (state.hitIdx >= 0) {
    const pg = state.hits[state.hitIdx].pageIndex;
    if (!state.visible.has(pg)) drawHighlightsForPage(pg);
  }
}

function drawHighlightsForPage(pageIdx) {
  const slot = state.slots[pageIdx];
  if (!slot) return;
  const p = state.pages[pageIdx];
  const ov = slot.querySelector(".overlay");
  if (!ov) return;
  const scale = PT_PER_PX * state.zoom;
  state.hits.forEach((h, i) => {
    if (h.pageIndex !== pageIdx || !h.rect) return;
    const v = pdfRectToView(p, h.rect);
    const div = document.createElement("div");
    div.className = "hl" + (i === state.hitIdx ? " current" : "");
    div.style.left = v.x * scale + "px";
    div.style.top = v.y * scale + "px";
    div.style.width = v.w * scale + "px";
    div.style.height = v.h * scale + "px";
    ov.appendChild(div);
  });
}

// ---------- Chú thích (annotations) ----------

function hexToRgb(hex) {
  const n = parseInt(hex.slice(1), 16);
  return [(n >> 16) & 255, (n >> 8) & 255, n & 255];
}
function rgbCss(c) { return `rgb(${c[0]},${c[1]},${c[2]})`; }
function escapeHtml(s) {
  // Cả dấu nháy kép/đơn (dùng được trong thuộc tính value=…/title=… — PDF thù địch có thể
  // chèn onfocus=…) và ép kiểu chuỗi để null/số không làm ném lỗi. Thực thể số cho mọi ký tự.
  return String(s ?? "").replace(/[&<>\u0022\u0027]/g, (c) => "&#" + c.charCodeAt(0) + ";");
}

// Highlight/Underline/Strikeout bám theo TEXT đã chọn (như Foxit), không phải
// 1 rectangle tự do — khác với Square/FreeText/Note (vẽ/đặt tự do trên trang).
function isTextMarkupTool(tool) {
  return tool === "highlight" || tool === "underline" || tool === "strikeout";
}

function setTool(tool) {
  state.tool = state.tool === tool ? null : tool;
  document.querySelectorAll(".atool").forEach((b) =>
    b.classList.toggle("active", b.dataset.tool === state.tool)
  );
  document.body.classList.toggle("tool-active", !!state.tool);
  document.body.classList.toggle("tool-mark", isTextMarkupTool(state.tool));
  $("annotHint").textContent = state.tool
    ? state.tool === "note"
      ? t("viewer.hintNote")
      : state.tool === "redact"
        ? t("viewer.hintRedact")
        : isTextMarkupTool(state.tool)
          ? t("viewer.hintMarkup")
          : t("viewer.hintDraw")
    : "";
}

function updateAnnotCount() {
  $("annotCount").textContent = state.annotSpecs.length;
  $("saveAnnots").disabled = state.annotSpecs.length === 0;
}

// ===== Undo/Redo TOÀN CỤC (Ctrl+Z / Ctrl+Y) =====
// Snapshot {annotSpecs, pagePlan} trước mỗi hành động thay đổi (tạo/xoá/sửa
// chú thích, chèn/xoá/xoay/đảo/crop trang...) — đơn giản & an toàn cho quy mô
// dữ liệu của 1 tài liệu, không cần theo dõi diff từng trường. 1 stack DUY
// NHẤT cho cả Annotate và Organize → Ctrl+Z hoạt động xuyên cả 2 chế độ.
function snapshot() {
  // annotExisting: chú thích CÓ SẴN trong file (sửa/xoá) — features/annot.js.
  return JSON.parse(JSON.stringify({ annotSpecs: state.annotSpecs, pagePlan: state.pagePlan, annotExisting: state.annotExisting }));
}
function pushUndo(snap) {
  state.undoStack.push(snap || snapshot());
  if (state.undoStack.length > UNDO_LIMIT) state.undoStack.shift();
  state.redoStack = [];
  updateUndoRedoButtons();
}
function updateUndoRedoButtons() {
  $("undoBtn").disabled = state.undoStack.length === 0;
  $("redoBtn").disabled = state.redoStack.length === 0;
}
function redrawAllAnnotPages() {
  for (const slot of state.slots) {
    if (slot) drawAnnotsForPage(Number(slot.dataset.index));
  }
}
function applySnapshot(snap) {
  finishEditing();
  closeNotePopup();
  state.annotSpecs = snap.annotSpecs;
  state.pagePlan = snap.pagePlan;
  if (snap.annotExisting) state.annotExisting = snap.annotExisting;
  state.selectedId = null;
  state.orgSelected = new Set();
  redrawAllAnnotPages();
  updateAnnotCount();
  updateUndoRedoButtons();
  buildComments();
  if (state.organizeMode) buildOrganizeGrid();
}
function undo() {
  // Chốt ô sửa text box / popup ghi chú đang mở TRƯỚC (có thể ghi thêm 1 bước
  // undo cho thay đổi vừa gõ) rồi mới lùi.
  finishEditing();
  closeNotePopup();
  if (!state.undoStack.length) return;
  const prev = state.undoStack.pop();
  state.redoStack.push(snapshot());
  applySnapshot(prev);
}
function redo() {
  finishEditing();
  closeNotePopup();
  if (!state.redoStack.length) return;
  const next = state.redoStack.pop();
  state.undoStack.push(snapshot());
  applySnapshot(next);
}

// Vẽ preview toàn bộ chú thích chưa lưu của 1 trang.
function drawAnnotsForPage(idx) {
  const slot = state.slots[idx];
  if (!slot) return;
  const layer = slot.querySelector(".annotlayer");
  if (!layer) return;
  // Giữ ô sửa text box đang mở (nằm cùng layer) qua lần vẽ lại.
  const keepEd = editing && editing.el && editing.el.parentNode === layer ? editing.el : null;
  const edFocused = keepEd && document.activeElement === keepEd;
  layer.innerHTML = "";
  const p = state.pages[idx];
  const scale = PT_PER_PX * state.zoom;
  const isMarkup = (k) => k === "highlight" || k === "underline" || k === "strikeout";

  for (const s of state.annotSpecs) {
    if (s.pageIndex !== idx) continue;
    if (s.ext) continue; // hình vẽ/con dấu: features/annot.js tự vẽ
    if (editing && editing.id === s.id) continue; // đang sửa thì bỏ qua preview
    const col = rgbCss(s.color);

    if (isMarkup(s.kind)) {
      // Mỗi quad (= 1 dòng text đã chọn) vẽ riêng — không phải 1 khối phủ cả
      // khoảng trắng giữa các dòng (đúng như Foxit).
      const quads = s.quads && s.quads.length ? s.quads : [{ left: s.left, bottom: s.bottom, right: s.right, top: s.top }];
      const rot = pageGeom(p).rot;
      quads.forEach((q, qi) => {
        const qv = pdfRectToView(p, q);
        const left = qv.x * scale;
        const top = qv.y * scale;
        const w = qv.w * scale;
        const h = qv.h * scale;
        const el = document.createElement("div");
        el.dataset.id = s.id;
        if (s.kind === "highlight") {
          el.className = "a-hl a-sel";
          el.style.background = `rgba(${s.color[0]},${s.color[1]},${s.color[2]},.4)`;
          Object.assign(el.style, { left: left + "px", top: top + "px", width: w + "px", height: h + "px" });
        } else if (rot !== 0) {
          // Trang xoay: gạch chân (đáy glyph) / gạch ngang (giữa glyph) lấy theo
          // không gian PDF rồi chiếu sang view — 90/270 thành vạch DỌC.
          el.className = "a-line a-sel";
          const uy = s.kind === "underline" ? q.bottom : (q.bottom + q.top) / 2;
          const pt = pdfToView(p, (q.left + q.right) / 2, uy);
          if (rot === 180) {
            el.style.borderTopColor = col;
            Object.assign(el.style, { left: left + "px", top: pt.y * scale + "px", width: w + "px", height: "4px" });
          } else {
            Object.assign(el.style, {
              left: pt.x * scale - 1 + "px", top: top + "px", width: "4px", height: h + "px",
              minHeight: "0", borderTop: "0", borderLeft: `2px solid ${col}`,
            });
          }
        } else if (s.kind === "underline") {
          el.className = "a-line a-sel";
          el.style.borderTopColor = col;
          Object.assign(el.style, { left: left + "px", top: top + h - 2 + "px", width: w + "px", height: "4px" });
        } else {
          el.className = "a-line a-sel";
          el.style.borderTopColor = col;
          Object.assign(el.style, { left: left + "px", top: top + h / 2 + "px", width: w + "px", height: "4px" });
        }
        el.addEventListener("click", (ev) => { ev.stopPropagation(); selectAnnot(s.id); });
        if (s.id === state.selectedId) {
          el.classList.add("selected");
          if (qi === quads.length - 1) {
            const del = document.createElement("div");
            del.className = "a-del";
            del.textContent = "✕";
            del.title = t("viewer.deleteTip");
            del.addEventListener("click", (ev) => { ev.stopPropagation(); deleteSpec(s.id); });
            el.appendChild(del);
          }
        }
        layer.appendChild(el);
      });
      continue;
    }

    const sv = pdfRectToView(p, s);
    const left = sv.x * scale;
    const top = sv.y * scale;
    const w = sv.w * scale;
    const h = sv.h * scale;
    const el = document.createElement("div");
    el.dataset.id = s.id;
    if (s.kind === "square") {
      el.className = "a-box a-sel";
      el.style.borderColor = col;
      Object.assign(el.style, { left: left + "px", top: top + "px", width: w + "px", height: h + "px" });
    } else if (s.kind === "freetext") {
      el.className = "a-text a-sel";
      el.style.borderColor = col;
      el.style.color = col;
      el.style.fontSize = (s.fontSize || 14) * scale + "px";
      el.style.fontWeight = s.bold ? "bold" : "normal";
      el.style.fontStyle = s.italic ? "italic" : "normal";
      el.style.textDecoration = s.underline ? "underline" : "none";
      el.textContent = s.contents || t("viewer.textPlaceholder");
      Object.assign(el.style, { left: left + "px", top: top + "px", width: Math.max(w, 40) + "px", minHeight: h + "px" });
      el.addEventListener("dblclick", (ev) => { ev.stopPropagation(); editTextBox(s); });
    } else if (s.kind === "note") {
      el.className = "a-note a-sel";
      el.textContent = "📝";
      el.style.background = `rgb(${s.color[0]},${s.color[1]},${s.color[2]})`;
      Object.assign(el.style, { left: left + "px", top: top + "px" });
      el.addEventListener("click", (ev) => { ev.stopPropagation(); openNotePopup(s); });
    }
    if (s.kind !== "note") {
      el.addEventListener("click", (ev) => { ev.stopPropagation(); selectAnnot(s.id); });
    }
    if (s.id === state.selectedId) {
      el.classList.add("selected");
      const del = document.createElement("div");
      del.className = "a-del";
      del.textContent = "✕";
      del.title = t("viewer.deleteTip");
      del.addEventListener("click", (ev) => { ev.stopPropagation(); deleteSpec(s.id); });
      el.appendChild(del);
    }
    layer.appendChild(el);
  }

  // Đánh dấu redact (Phase 5) — vẽ cùng layer để sống sót qua mọi lần redraw.
  for (const m of state.redactMarks) {
    if (m.page !== idx) continue;
    const el = document.createElement("div");
    el.className = "redact-mark";
    const mv = pdfRectToView(p, m.rect);
    Object.assign(el.style, {
      left: mv.x * scale + "px",
      top: mv.y * scale + "px",
      width: mv.w * scale + "px",
      height: mv.h * scale + "px",
    });
    el.title = t("viewer.redactMarkTip");
    el.addEventListener("click", (ev) => {
      ev.stopPropagation();
      const i = state.redactMarks.indexOf(m);
      if (i >= 0) state.redactMarks.splice(i, 1);
      drawAnnotsForPage(idx);
      updateRedactButtons();
    });
    layer.appendChild(el);
  }
  if (keepEd) {
    layer.appendChild(keepEd);
    if (edFocused) keepEd.focus();
  }
}

function selectAnnot(id) {
  state.selectedId = id;
  finishEditing();
  redrawVisibleAnnots();
}
function deselectAnnot() {
  if (state.selectedId == null) return;
  state.selectedId = null;
  redrawVisibleAnnots();
}
function redrawVisibleAnnots() {
  for (const idx of state.visible) drawAnnotsForPage(idx);
}
function deleteSpec(id) {
  const i = state.annotSpecs.findIndex((s) => s.id === id);
  if (i < 0) return;
  pushUndo();
  const pg = state.annotSpecs[i].pageIndex;
  state.annotSpecs.splice(i, 1);
  if (state.selectedId === id) state.selectedId = null;
  drawAnnotsForPage(pg);
  updateAnnotCount();
  buildComments();
}

// Điểm CSS px (từ góc trên-trái slot trang) → điểm PDF chưa xoay {x,y}.
// features/annot.js cũng dùng hàm này.
function cssToPdf(idx, cssX, cssY) {
  const p = state.pages[idx];
  const scale = PT_PER_PX * state.zoom;
  const u = viewToPdf(p, cssX / scale, cssY / scale);
  return { x: u.ux, y: u.uy };
}

// ===== Sửa Text box tại chỗ (in-place) + thanh Format =====
let editing = null; // { id, el, bar }

// Các trường của text box mà 1 lượt sửa có thể đổi (so sánh để quyết định ghi undo).
const TEXTBOX_FIELDS = ["contents", "fontSize", "bold", "italic", "underline", "color", "bottom"];
const textBoxKey = (s) => JSON.stringify([s.contents || "", s.fontSize || 14, !!s.bold, !!s.italic, !!s.underline, s.color]);

// `fresh`: text box VỪA tạo (bước undo đã ghi lúc tạo) → không ghi thêm.
function editTextBox(spec, fresh) {
  finishEditing();
  state.selectedId = null;
  state.tool = null;
  document.querySelectorAll(".atool").forEach((b) => b.classList.remove("active"));
  document.body.classList.remove("tool-active");

  const slot = state.slots[spec.pageIndex];
  const layer = slot.querySelector(".annotlayer");
  const scale = PT_PER_PX * state.zoom;
  const sv = pdfRectToView(state.pages[spec.pageIndex], spec);
  const left = sv.x * scale;
  const top = sv.y * scale;
  const w = Math.max(sv.w * scale, 60);
  const h = Math.max(sv.h * scale, 20);

  const ed = document.createElement("div");
  ed.className = "a-editor";
  ed.contentEditable = "true";
  ed.textContent = spec.contents || "";
  Object.assign(ed.style, {
    left: left + "px", top: top + "px", width: w + "px", minHeight: h + "px",
    color: rgbCss(spec.color),
    fontSize: (spec.fontSize || 14) * scale + "px",
    fontWeight: spec.bold ? "bold" : "normal",
    fontStyle: spec.italic ? "italic" : "normal",
    textDecoration: spec.underline ? "underline" : "none",
  });
  // Đặt `editing` rồi vẽ lại TRƯỚC (ẩn preview của spec đang sửa), sau đó mới
  // gắn editor — vẽ lại xoá sạch layer nên gắn trước sẽ bị xoá mất.
  const orig = JSON.parse(JSON.stringify(TEXTBOX_FIELDS.reduce((o, k) => ((o[k] = spec[k] === undefined ? null : spec[k]), o), {})));
  editing = { id: spec.id, el: ed, fresh: !!fresh, orig, origKey: textBoxKey(spec) };
  drawAnnotsForPage(spec.pageIndex);
  layer.appendChild(ed);
  showFmtBar(spec, ed);
  ed.focus();
  // đặt con trỏ cuối
  const sel = window.getSelection();
  sel.selectAllChildren(ed);
  sel.collapseToEnd();

  ed.addEventListener("keydown", (e) => {
    if (e.key === "Escape") { e.preventDefault(); finishEditing(); }
  });
}

function finishEditing() {
  if (!editing) return;
  const ctx = editing;
  const spec = state.annotSpecs.find((s) => s.id === ctx.id);
  const ed = ctx.el;
  if (spec && ed) {
    spec.contents = ed.innerText.trim();
    // mở rộng rect theo chiều cao thực tế của editor
    const scale = PT_PER_PX * state.zoom;
    const realH = Math.max(ed.offsetHeight / scale, 14);
    const pm = state.pages[spec.pageIndex];
    if (pageGeom(pm).rot === 0) {
      spec.bottom = spec.top - realH;
    } else {
      // Trang xoay: nở theo chiều cao VIEW (mép trên view đứng yên) rồi đổi ngược.
      const sv = pdfRectToView(pm, spec);
      Object.assign(spec, viewRectToPdf(pm, sv.x, sv.y, sv.x + sv.w, sv.y + realH));
    }
    // Sửa text box có sẵn: chỉ ghi undo khi nội dung/định dạng thực sự đổi —
    // snapshot hiện tại với text box được trả về giá trị trước khi sửa.
    if (!ctx.fresh && ctx.origKey !== textBoxKey(spec)) {
      const snap = snapshot();
      const s0 = snap.annotSpecs.find((s) => s.id === spec.id);
      if (s0) Object.assign(s0, ctx.orig);
      pushUndo(snap);
    }
  }
  if (ed && ed.parentNode) ed.remove();
  if (ctx.bar && ctx.bar.parentNode) ctx.bar.remove();
  const pg = spec ? spec.pageIndex : null;
  editing = null;
  // Xoá text box rỗng (không nhập gì).
  if (spec && spec.kind === "freetext" && !spec.contents) {
    const i = state.annotSpecs.indexOf(spec);
    if (i >= 0) state.annotSpecs.splice(i, 1);
  }
  if (pg != null) drawAnnotsForPage(pg);
  updateAnnotCount();
  buildComments();
}

// Thanh định dạng nổi cho text box (size, B, I, U, màu)
function showFmtBar(spec, editorEl) {
  const bar = document.createElement("div");
  bar.className = "fmtbar";
  const r = editorEl.getBoundingClientRect();
  bar.style.left = r.left + "px";
  bar.style.top = r.top - 40 + "px";

  const sizes = [8, 10, 12, 14, 18, 24, 32, 48];
  const sizeSel = document.createElement("select");
  sizeSel.title = t("annot.fontSize");
  for (const s of sizes) {
    const o = document.createElement("option");
    o.value = s; o.textContent = s;
    if (s === (spec.fontSize || 14)) o.selected = true;
    sizeSel.appendChild(o);
  }
  sizeSel.addEventListener("change", () => {
    spec.fontSize = Number(sizeSel.value);
    editorEl.style.fontSize = spec.fontSize * PT_PER_PX * state.zoom + "px";
    editorEl.focus();
  });

  const mkToggle = (label, prop, cssApply) => {
    const b = document.createElement("button");
    b.textContent = label;
    b.className = "fmtbtn" + (spec[prop] ? " on" : "");
    b.addEventListener("mousedown", (e) => e.preventDefault());
    b.addEventListener("click", () => {
      spec[prop] = !spec[prop];
      b.classList.toggle("on", spec[prop]);
      cssApply(spec[prop]);
      editorEl.focus();
    });
    return b;
  };

  bar.appendChild(sizeSel);
  bar.appendChild(mkToggle("B", "bold", (on) => editorEl.style.fontWeight = on ? "bold" : "normal"));
  const it = mkToggle("I", "italic", (on) => editorEl.style.fontStyle = on ? "italic" : "normal");
  it.style.fontStyle = "italic";
  bar.appendChild(it);
  const un = mkToggle("U", "underline", (on) => editorEl.style.textDecoration = on ? "underline" : "none");
  un.style.textDecoration = "underline";
  bar.appendChild(un);

  const colorBtn = document.createElement("button");
  colorBtn.className = "fmtbtn fmt-color";
  colorBtn.innerHTML = `<span class="sw" style="background:${rgbCss(spec.color)}"></span>A`;
  colorBtn.addEventListener("mousedown", (e) => e.preventDefault());
  colorBtn.addEventListener("click", () => {
    openColorPopover(colorBtn, spec.color, (rgb) => {
      spec.color = rgb;
      editorEl.style.color = rgbCss(rgb);
      colorBtn.querySelector(".sw").style.background = rgbCss(rgb);
      editorEl.focus();
    });
  });
  bar.appendChild(colorBtn);

  document.body.appendChild(bar);
  editing.bar = bar;
}

// ===== Note popup (xem/sửa/đổi màu/xoá) =====
let notePopupEl = null;
function openNotePopup(spec) {
  closeNotePopup();
  // Chỉ ghi undo ở thay đổi THỰC SỰ đầu tiên (mở xem rồi đóng không tạo bước
  // undo rỗng): snapshot lúc đó với ghi chú được trả về giá trị lúc mở.
  const orig = { contents: spec.contents, color: spec.color.slice() };
  let recorded = false;
  const recordUndo = () => {
    if (recorded) return;
    recorded = true;
    const snap = snapshot();
    const s0 = snap.annotSpecs.find((s) => s.id === spec.id);
    if (s0) { s0.contents = orig.contents; s0.color = orig.color.slice(); }
    pushUndo(snap);
  };
  const slot = state.slots[spec.pageIndex];
  const layer = slot.querySelector(".annotlayer");
  const icon = layer.querySelector(`.a-note[data-id="${spec.id}"]`);
  const r = (icon || slot).getBoundingClientRect();

  const pop = document.createElement("div");
  pop.className = "notepop";
  pop.style.left = r.right + 6 + "px";
  pop.style.top = r.top + "px";
  pop.innerHTML = `
    <div class="np-head"><span>${t("annot.note")}</span><span class="np-close">✕</span></div>
    <textarea class="np-text" placeholder="${t("annot.notePlaceholder")}">${escapeHtml(spec.contents || "")}</textarea>
    <div class="np-foot">
      <button class="np-color"><span class="sw" style="background:${rgbCss(spec.color)}"></span>${t("common.color")}</button>
      <button class="np-del"><i data-icon="trash"></i>${t("common.delete")}</button>
    </div>`;
  document.body.appendChild(pop);
  applyIcons(pop);
  notePopupEl = pop;

  const ta = pop.querySelector(".np-text");
  ta.addEventListener("input", () => {
    if (ta.value === (spec.contents || "")) return;
    recordUndo();
    spec.contents = ta.value;
    buildComments();
  });
  pop.querySelector(".np-close").addEventListener("click", closeNotePopup);
  pop.querySelector(".np-del").addEventListener("click", () => {
    closeNotePopup();
    deleteSpec(spec.id);
  });
  pop.querySelector(".np-color").addEventListener("click", (e) => {
    openColorPopover(e.currentTarget, spec.color, (rgb) => {
      if (rgb[0] === spec.color[0] && rgb[1] === spec.color[1] && rgb[2] === spec.color[2]) return;
      recordUndo();
      spec.color = rgb;
      pop.querySelector(".np-color .sw").style.background = rgbCss(rgb);
      drawAnnotsForPage(spec.pageIndex);
    });
  });
  ta.focus();
}
function closeNotePopup() {
  if (notePopupEl) { notePopupEl.remove(); notePopupEl = null; }
}

// ===== Color popover (preset + gần đây + tuỳ chọn) =====
let colorPopEl = null;
function openColorPopover(anchor, currentRgb, onPick) {
  closeColorPopover();
  const r = anchor.getBoundingClientRect();
  const pop = document.createElement("div");
  pop.className = "colorpop";
  pop.style.left = r.left + "px";
  pop.style.top = r.bottom + 4 + "px";

  const addSwatch = (rgb, container) => {
    const s = document.createElement("div");
    s.className = "cs";
    s.style.background = rgbCss(rgb);
    if (rgb[0] === currentRgb[0] && rgb[1] === currentRgb[1] && rgb[2] === currentRgb[2]) s.classList.add("cur");
    s.addEventListener("click", () => {
      pushRecentColor(rgb);
      onPick(rgb.slice());
      closeColorPopover();
    });
    container.appendChild(s);
  };

  const grid = document.createElement("div");
  grid.className = "cgrid";
  for (const c of PRESET_COLORS) addSwatch(c, grid);
  pop.appendChild(grid);

  if (state.recentColors.length) {
    const lbl = document.createElement("div");
    lbl.className = "clbl"; lbl.textContent = t("annot.recentColors");
    pop.appendChild(lbl);
    const rg = document.createElement("div");
    rg.className = "cgrid";
    for (const c of state.recentColors) addSwatch(c, rg);
    pop.appendChild(rg);
  }

  const custom = document.createElement("label");
  custom.className = "ccustom";
  custom.innerHTML = `${t("annot.customColor")} <input type="color" value="${rgbToHex(currentRgb)}">`;
  custom.querySelector("input").addEventListener("input", (e) => {
    const rgb = hexToRgb(e.target.value);
    pushRecentColor(rgb);
    onPick(rgb);
  });
  custom.querySelector("input").addEventListener("change", closeColorPopover);
  pop.appendChild(custom);

  document.body.appendChild(pop);
  colorPopEl = pop;
}
function closeColorPopover() {
  if (colorPopEl) { colorPopEl.remove(); colorPopEl = null; }
}
function pushRecentColor(rgb) {
  state.recentColors = state.recentColors.filter((c) => !(c[0] === rgb[0] && c[1] === rgb[1] && c[2] === rgb[2]));
  state.recentColors.unshift(rgb.slice());
  state.recentColors = state.recentColors.slice(0, 8);
}
function rgbToHex(c) {
  return "#" + c.map((v) => v.toString(16).padStart(2, "0")).join("");
}

let drag = null;
function onPagesMouseDown(e) {
  if (!state.tool) {
    // click vùng trống: bỏ chọn + đóng popup + kết thúc sửa
    if (!e.target.closest(".a-editor")) {
      finishEditing();
      closeNotePopup();
      closeColorPopover();
      if (!e.target.dataset || e.target.dataset.id == null) deselectAnnot();
    }
    return;
  }
  // Highlight/Underline/Strikeout: để trình duyệt tự xử lý chọn text (textlayer
  // pointer-events đã mở qua .tool-mark) — tạo annotation ở mouseup từ Selection.
  if (isTextMarkupTool(state.tool)) return;
  const slot = e.target.closest && e.target.closest(".page-slot");
  if (!slot) return;
  e.preventDefault();
  const r = slot.getBoundingClientRect();
  drag = {
    idx: Number(slot.dataset.index),
    x0: e.clientX - r.left,
    y0: e.clientY - r.top,
    x1: e.clientX - r.left,
    y1: e.clientY - r.top,
  };
}
function onPagesMouseMove(e) {
  if (!drag) return;
  const slot = state.slots[drag.idx];
  const r = slot.getBoundingClientRect();
  drag.x1 = e.clientX - r.left;
  drag.y1 = e.clientY - r.top;
  const layer = slot.querySelector(".annotlayer");
  let prev = layer.querySelector(".a-preview");
  if (!prev) {
    prev = document.createElement("div");
    prev.className = "a-hl a-preview";
    layer.appendChild(prev);
  }
  const l = Math.min(drag.x0, drag.x1);
  const t = Math.min(drag.y0, drag.y1);
  prev.style.cssText =
    `left:${l}px;top:${t}px;width:${Math.abs(drag.x1 - drag.x0)}px;height:${Math.abs(drag.y1 - drag.y0)}px;` +
    `background:rgba(${state.color[0]},${state.color[1]},${state.color[2]},.3)`;
}

// Mỗi "từ" trong text layer là 1 <span> định vị tuyệt đối riêng (để bám đúng
// pixel PDFium) — vì vậy Range.getClientRects() trả về 1 rect/TỪ, không phải
// 1 rect/DÒNG như với text chảy bình thường. Gộp các rect chồng lấp theo
// chiều dọc (cùng 1 dòng) thành 1 rect duy nhất, để highlight 1 cụm từ liền
// mạch chứ không bị đứt từng từ với khoảng trắng hở giữa.
function mergeRectsIntoLines(rects) {
  const sorted = rects.slice().sort((a, b) => a.top - b.top);
  const lines = [];
  for (const r of sorted) {
    const line = lines.find((l) => {
      const overlap = Math.min(l.bottom, r.bottom) - Math.max(l.top, r.top);
      return overlap > 0.5 * Math.min(l.bottom - l.top, r.bottom - r.top);
    });
    if (line) {
      line.left = Math.min(line.left, r.left);
      line.right = Math.max(line.right, r.right);
      line.top = Math.min(line.top, r.top);
      line.bottom = Math.max(line.bottom, r.bottom);
    } else {
      lines.push({ left: r.left, right: r.right, top: r.top, bottom: r.bottom });
    }
  }
  return lines;
}

// Tạo Highlight/Underline/Strikeout từ vùng TEXT người dùng vừa chọn (Selection
// API) — bám đúng từng dòng như Foxit, không phải 1 rectangle tự do.
function createMarkupFromSelection() {
  const sel = window.getSelection();
  if (!sel || sel.isCollapsed || sel.rangeCount === 0) return;
  const range = sel.getRangeAt(0);
  const anchorNode = range.commonAncestorContainer;
  const anchorEl = anchorNode.nodeType === 1 ? anchorNode : anchorNode.parentElement;
  const slot = anchorEl && anchorEl.closest(".page-slot");
  if (!slot) { sel.removeAllRanges(); return; }

  const idx = Number(slot.dataset.index);
  const slotRect = slot.getBoundingClientRect();
  const rawRects = Array.from(range.getClientRects()).filter((r) => r.width > 0.5 && r.height > 0.5);
  sel.removeAllRanges();
  if (!rawRects.length) return;

  // Đổi từng rect (1/từ) sang PDF chưa xoay TRƯỚC rồi mới gộp dòng: trên trang
  // xoay 90/270 dòng chữ chạy dọc trên màn hình nhưng vẫn nằm ngang trong
  // không gian PDF. Lật dấu y để mergeRectsIntoLines (quy ước top < bottom) dùng lại được.
  const pdfRects = rawRects.map((r) => {
    const a = cssToPdf(idx, r.left - slotRect.left, r.top - slotRect.top);
    const b = cssToPdf(idx, r.right - slotRect.left, r.bottom - slotRect.top);
    return {
      left: Math.min(a.x, b.x), right: Math.max(a.x, b.x),
      top: -Math.max(a.y, b.y), bottom: -Math.min(a.y, b.y),
    };
  });
  const quads = mergeRectsIntoLines(pdfRects).map((l) => ({
    left: l.left, right: l.right, bottom: -l.bottom, top: -l.top,
  }));
  const bounds = quads.reduce(
    (acc, q) => acc ? {
      left: Math.min(acc.left, q.left), right: Math.max(acc.right, q.right),
      bottom: Math.min(acc.bottom, q.bottom), top: Math.max(acc.top, q.top),
    } : { ...q },
    null
  );

  const spec = {
    id: annotIdSeq++,
    kind: state.tool,
    pageIndex: idx,
    left: bounds.left, bottom: bounds.bottom, right: bounds.right, top: bounds.top,
    quads,
    color: [...state.color],
    contents: "",
    fontSize: 14,
    bold: false,
    italic: false,
    underline: false,
  };
  pushUndo();
  state.annotSpecs.push(spec);
  pushRecentColor(state.color);
  // Giữ tool active để tô tiếp liên tục (như Foxit) — bấm lại nút hoặc Esc để tắt.
  drawAnnotsForPage(idx);
  updateAnnotCount();
  buildComments();
}

function onPagesMouseUp() {
  if (state.tool && isTextMarkupTool(state.tool)) {
    createMarkupFromSelection();
    return;
  }
  if (!drag) return;
  const d = drag;
  drag = null;
  const slot = state.slots[d.idx];
  const prev = slot.querySelector(".a-preview");
  if (prev) prev.remove();

  // Khung kéo theo view (pt từ góc trên-trái trang hiển thị); Note/Text box
  // chỉnh kích thước mặc định trong view rồi mới đổi sang PDF chưa xoay.
  const tool = state.tool;
  const scale = PT_PER_PX * state.zoom;
  const pg = state.pages[d.idx];
  const vx0 = Math.min(d.x0, d.x1) / scale, vx1 = Math.max(d.x0, d.x1) / scale;
  const vy0 = Math.min(d.y0, d.y1) / scale, vy1 = Math.max(d.y0, d.y1) / scale;
  const tiny = vx1 - vx0 < 2 || vy1 - vy0 < 2;
  let rect = viewRectToPdf(pg, vx0, vy0, vx1, vy1);

  if (tool === "crop") {
    if (tiny) return;
    openCropDialog(d.idx, rect);
    return;
  }
  if (tool === "redact") {
    if (tiny) return;
    state.redactMarks.push({ page: d.idx, rect });
    drawAnnotsForPage(d.idx);
    updateRedactButtons();
    return; // giữ tool để quét tiếp nhiều vùng (như Foxit Mark for Redaction)
  }
  if (tool === "note") {
    // Biểu tượng 18px neo góc trên-trái điểm bấm.
    const sz = 18 / scale;
    rect = viewRectToPdf(pg, vx0, vy0, vx0 + sz, vy0 + sz);
  } else if (tool === "freetext") {
    if (tiny) {
      // Khung mặc định 160×24px, neo góc dưới-trái (như trước).
      rect = viewRectToPdf(pg, vx0, vy1 - 24 / scale, vx0 + 160 / scale, vy1);
    }
  } else if (tiny) {
    return;
  }

  const spec = {
    id: annotIdSeq++,
    kind: tool,
    pageIndex: d.idx,
    left: rect.left,
    bottom: rect.bottom,
    right: rect.right,
    top: rect.top,
    color: [...state.color],
    contents: "",
    fontSize: 14,
    bold: false,
    italic: false,
    underline: false,
  };
  pushUndo();
  state.annotSpecs.push(spec);
  pushRecentColor(state.color);

  // FreeText/Note: gõ ngay → về chế độ chọn (như Foxit). Square: giữ tool active
  // để vẽ tiếp liên tục.
  if (tool === "freetext" || tool === "note") setTool(null);
  drawAnnotsForPage(d.idx);
  updateAnnotCount();
  buildComments();

  if (tool === "freetext") editTextBox(spec, true);
  else if (tool === "note") openNotePopup(spec);
}

async function saveAnnots() {
  if (window.AnnotExt) return AnnotExt.save(); // lưu gộp cả hình vẽ + sửa/xoá chú thích có sẵn
  if (!state.annotSpecs.length) return;
  finishEditing();
  const out = await invoke("pick_save_pdf");
  if (!out) return;
  try {
    const specs = state.annotSpecs.map((s) => ({
      kind: s.kind,
      pageIndex: s.pageIndex,
      left: s.left, bottom: s.bottom, right: s.right, top: s.top,
      quads: s.quads || [],
      color: [s.color[0], s.color[1], s.color[2], 255],
      contents: s.contents || null,
      fontSize: s.fontSize || 14,
      bold: !!s.bold,
      italic: !!s.italic,
      underline: !!s.underline,
    }));
    await invoke("apply_annotations", { input: state.path, output: out, specs });
    const n = state.annotSpecs.length;
    state.annotSpecs = [];
    updateAnnotCount();
    $("status").textContent = t("annot.saved", { n, file: shortName(out) });
    loadDocument(out);
  } catch (e) {
    $("status").textContent = t("annot.saveErr", { e });
  }
}

function buildComments() {
  const box = $("comments");
  box.innerHTML = "";
  if (!state.annotSpecs.length) {
    box.innerHTML = `<div class="empty">${t("annot.emptyList")}</div>`;
    return;
  }
  const labels = {
    highlight: t("annot.kind.highlight"), underline: t("annot.kind.underline"), strikeout: t("annot.kind.strikeout"),
    square: t("annot.kind.square"), freetext: t("annot.kind.freetext"), note: t("annot.kind.note"),
  };
  for (const s of state.annotSpecs) {
    const el = document.createElement("div");
    el.className = "citem";
    el.innerHTML =
      `<span class="cdel">✕</span>` +
      `<span class="csw" style="background:${rgbCss(s.color)}"></span>` +
      `<span class="ckind">${labels[s.kind] || s.kind}</span> · ${t("annot.onPage", { n: s.pageIndex + 1 })}` +
      (s.contents ? `<br><span class="ctxt">${escapeHtml(s.contents)}</span>` : "");
    el.addEventListener("click", (ev) => {
      if (ev.target.classList.contains("cdel")) {
        deleteSpec(s.id);
      } else {
        goToPage(s.pageIndex);
        selectAnnot(s.id);
        if (s.kind === "note") openNotePopup(s);
      }
    });
    box.appendChild(el);
  }
}

// ---------- Copy ----------

async function copyCurrentPage() {
  if (!state.path || !state.pages.length) { $("status").textContent = t("x.noDoc"); return; }
  try {
    const txt = await invoke("page_text", { path: state.path, page: state.current });
    await navigator.clipboard.writeText(txt);
    $("status").textContent = t("annot.copied", { n: state.current + 1, chars: txt.length });
  } catch (e) {
    $("status").textContent = t("annot.copyErr", { e });
  }
}

// ---------- Phase 3: Tổ chức trang ----------

// Hộp thoại đang mở bị đóng (Esc / bấm nền / nút Đóng) HOẶC bị một hộp thoại
// khác thay thế → chạy callback đã đăng ký. Nhờ vậy hộp thoại trả Promise
// (confirmModal…) luôn kết thúc, không để lời gọi `await` treo vĩnh viễn.
let modalDismiss = null;
let modalOpener = null; // phần tử có focus trước khi hộp thoại mở
function onModalDismiss(fn) { modalDismiss = fn; }
function flushModalDismiss() {
  const fn = modalDismiss;
  modalDismiss = null;
  if (fn) { try { fn(); } catch (e) { console.error(e); } }
}
function openModal(title, bodyHtml, opts) {
  flushModalDismiss(); // hộp thoại cũ (nếu có) coi như bị huỷ
  // Nút/ô đang có focus lúc MỞ hộp thoại đầu tiên: đóng xong trả focus về đó
  // (hộp thoại thứ 2 đè lên hộp thoại thứ 1 thì vẫn giữ nút gốc).
  if ($("modalOverlay").classList.contains("hidden")) {
    const a = document.activeElement;
    modalOpener = a && a !== document.body ? a : null;
  }
  const mb = $("modalBox");
  mb.innerHTML = `<h3 id="modalTitle">${title}</h3>${bodyHtml}`;
  // Trình đọc màn hình phải biết đây là hộp thoại modal (không đọc trang phía
  // sau); tabindex=-1 để trap focus có chỗ đặt focus khi hộp thoại không có
  // điều khiển nào (vd. chỉ có chữ).
  mb.setAttribute("role", "dialog");
  mb.setAttribute("aria-modal", "true");
  mb.setAttribute("aria-labelledby", "modalTitle");
  mb.setAttribute("tabindex", "-1");
  applyIcons(mb);
  // Hộp thoại thuộc về TÀI LIỆU nào: mở tài liệu khác → nội dung trong hộp
  // thoại đã cũ, loadDocument đóng nó đi (xem loadDocument). Hộp thoại không
  // gắn với tài liệu (vd. Cài đặt AI: khoá API người dùng vừa gõ) đánh dấu
  // opts.global → mở tài liệu khác KHÔNG được đóng nó (mất nội dung đang gõ).
  $("modalOverlay").dataset.docSeq = String(documentLoadSeq);
  if (opts && opts.global) $("modalOverlay").dataset.global = "1";
  else delete $("modalOverlay").dataset.global;
  $("modalOverlay").classList.remove("hidden");
  // Focus vào ô nhập đầu tiên (hoặc nút chính) để dùng bàn phím ngay.
  setTimeout(() => {
    const f = $("modalBox").querySelector("input:not([type=hidden]):not(:disabled), select, textarea, .foot .primary");
    if (f) f.focus();
  }, 0);
  return $("modalBox");
}
// Bẫy focus: Tab / Shift+Tab chỉ xoay vòng TRONG hộp thoại. Trước đây Tab ở
// nút cuối nhảy ra thanh công cụ / tài liệu phía sau — Enter/Space ở đó vẫn
// kích hoạt nút (xoá, lưu…) khi người dùng đang nhìn một hộp thoại khác.
const MODAL_FOCUSABLE = 'a[href], button, input:not([type=hidden]), select, textarea, [tabindex]:not([tabindex="-1"])';
function trapModalTab(e) {
  if (e.key !== "Tab" || $("modalOverlay").classList.contains("hidden")) return;
  const box = $("modalBox");
  // Bỏ điều khiển bị khoá / nằm trong tab đang ẩn (getClientRects rỗng) —
  // nếu không, "điều khiển cuối" có thể là thứ không thể focus và bẫy hỏng.
  const items = Array.from(box.querySelectorAll(MODAL_FOCUSABLE)).filter((el) =>
    !el.disabled && !el.hidden && (typeof el.getClientRects !== "function" || el.getClientRects().length > 0));
  if (!items.length) { e.preventDefault(); box.focus(); return; }
  const first = items[0];
  const last = items[items.length - 1];
  const active = document.activeElement;
  if (!box.contains(active) || active === box) {
    e.preventDefault();
    (e.shiftKey ? last : first).focus();
  } else if (e.shiftKey && active === first) {
    e.preventDefault(); last.focus();
  } else if (!e.shiftKey && active === last) {
    e.preventDefault(); first.focus();
  }
}
function closeModal() {
  $("modalOverlay").classList.add("hidden");
  $("modalBox").innerHTML = "";
  // Trả focus về nơi đã mở hộp thoại; nếu nút đó không còn (tài liệu vừa đổi,
  // panel vừa dựng lại) thì thôi — tránh focus vào phần tử đã rời khỏi DOM.
  const opener = modalOpener;
  modalOpener = null;
  if (opener && opener.isConnected && !opener.disabled && typeof opener.focus === "function") {
    try { opener.focus(); } catch (_) {}
  }
  flushModalDismiss();
}

/// Hộp xác nhận chuyên nghiệp thay cho confirm() của trình duyệt.
/// Trả Promise<boolean>: true = người dùng bấm nút chính.
function confirmModal(title, message, okLabel) {
  return new Promise((resolve) => {
    const box = openModal(escapeHtml(title), `
      <p style="white-space:pre-line">${escapeHtml(message)}</p>
      <div class="foot"><button id="cfmCancel">${t("common.cancel")}</button><button id="cfmOk" class="primary">${escapeHtml(okLabel || t("common.ok"))}</button></div>
    `);
    const done = (v) => { modalDismiss = null; closeModal(); resolve(v); };
    // Esc / bấm nền / hộp thoại khác đè lên = Huỷ (trước đây Promise treo mãi
    // → thao tác đang chờ nó im lặng không bao giờ chạy tiếp).
    onModalDismiss(() => resolve(false));
    box.querySelector("#cfmCancel").addEventListener("click", () => done(false));
    box.querySelector("#cfmOk").addEventListener("click", () => done(true));
    setTimeout(() => box.querySelector("#cfmOk").focus(), 0);
  });
}

/// Parse "1-3,5" (1-based, kiểu người dùng nhập) → mảng index 0-based hợp lệ.
function parsePageRange(str, count) {
  const out = [];
  for (const part of str.split(",")) {
    const t = part.trim();
    if (!t) continue;
    const m = t.match(/^(\d+)(?:-(\d+))?$/);
    if (!m) continue;
    const a = Number(m[1]);
    const b = m[2] ? Number(m[2]) : a;
    for (let n = Math.min(a, b); n <= Math.max(a, b); n++) {
      if (n >= 1 && n <= count) out.push(n - 1);
    }
  }
  return out;
}

function enterOrganizeMode() {
  state.organizeMode = true;
  $("annobar").classList.add("hidden");
  $("organizeBar").classList.remove("hidden");
  $("viewport").classList.add("hidden");
  $("organizeGrid").classList.remove("hidden");
  $("sidebar").classList.add("hidden");
  $("organizeModeBtn").classList.add("active");
  setTool(null);
  buildOrganizeGrid();
}
function exitOrganizeMode() {
  state.organizeMode = false;
  disconnectOrgThumbObserver();
  $("annobar").classList.remove("hidden");
  $("organizeBar").classList.add("hidden");
  $("viewport").classList.remove("hidden");
  $("organizeGrid").classList.add("hidden");
  $("sidebar").classList.remove("hidden");
  $("organizeModeBtn").classList.remove("active");
}
function toggleOrganizeMode() {
  if (state.organizeMode) exitOrganizeMode();
  else enterOrganizeMode();
}

function orgSelectCard(i, e) {
  if (e.shiftKey && state.orgAnchor != null) {
    const a = Math.min(state.orgAnchor, i);
    const b = Math.max(state.orgAnchor, i);
    state.orgSelected = new Set();
    for (let k = a; k <= b; k++) state.orgSelected.add(k);
  } else if (e.ctrlKey || e.metaKey) {
    if (state.orgSelected.has(i)) state.orgSelected.delete(i);
    else state.orgSelected.add(i);
    state.orgAnchor = i;
  } else {
    state.orgSelected = new Set([i]);
    state.orgAnchor = i;
  }
  // Chỉ đổi class — KHÔNG dựng lại lưới (tránh render lại toàn bộ thumbnail).
  refreshOrgSelection();
}

// Chỉ cập nhật trạng thái chọn (viền xanh) trên các card hiện có — không đụng
// tới thumbnail. Tách khỏi buildOrganizeGrid để click chọn không gây render lại.
function refreshOrgSelection() {
  const cards = $("organizeGrid").children;
  for (let i = 0; i < cards.length; i++) {
    cards[i].classList.toggle("selected", state.orgSelected.has(i));
  }
}

// pagePlan có khác trạng thái gốc của file đang mở không (đã chèn/xoá/đảo/xoay/
// crop)? Watermark/Header-Footer cần biết để áp đúng lên trạng thái đang xem,
// không phải file gốc còn trên đĩa (xem materializeBaseInput).
// Chấp nhận cả dạng plan tạm {page, rotate} (dựng ngay khi mở file, trước khi
// organize_identity_plan trả về) lẫn dạng đầy đủ {kind, source, srcIndex, ...}.
function planIsDirty() {
  if (state.pagePlan.length !== state.pages.length) return true;
  return state.pagePlan.some((e, i) => {
    const kind = e.kind || "existing";
    const src = e.srcIndex != null ? e.srcIndex : e.page;
    const rot = e.rotationDelta != null ? e.rotationDelta : (e.rotate || 0);
    return kind !== "existing" || !!e.source || src !== i || (rot % 360) !== 0 || !!e.crop;
  });
}

// Nút Lưu (Page) chỉ bật khi plan thật sự khác trạng thái gốc của file đang
// mở — mở xong / lưu xong / undo về gốc → tắt (Ctrl+S báo "không có gì để lưu").
function updateOrgSaveState() {
  const btn = $("orgSave");
  if (btn) btn.disabled = !state.pagePlan.length || !planIsDirty();
}

// Trả về đường dẫn file nên dùng làm "input" cho Watermark/Header-Footer:
// nếu pagePlan đang giữ nguyên trạng thái gốc → dùng thẳng state.path; nếu
// đang có thay đổi tổ chức trang chưa lưu (chèn/xoá/đảo/xoay/crop) → dựng tạm
// 1 file theo ĐÚNG trạng thái đang xem trên lưới (qua organize_materialize,
// dùng lại build_document đã có) rồi dùng file đó — để watermark/đánh số thấy
// đúng những gì người dùng đang thấy, không cần ép họ lưu rồi mở lại.
async function materializeBaseInput() {
  if (!planIsDirty()) return { path: state.path, isTemp: false, pageCount: state.pagePlan.length };
  const path = await invoke("organize_materialize", {
    mainInput: state.path, plan: state.pagePlan, password: null,
  });
  return { path, isTemp: true, pageCount: state.pagePlan.length };
}
// Object có toString() thay vì chuỗi cố định: chèn vào template `${...}` sẽ gọi
// t() lúc render → đổi ngôn ngữ trực tiếp vẫn đúng.
const MATERIALIZED_NOTE = {
  toString: () => `<p class="status">${t("org.materializedNote")}</p>`,
};

function orgMovePage(from, to) {
  if (from === to) return;
  pushUndo();
  const [moved] = state.pagePlan.splice(from, 1);
  state.pagePlan.splice(to, 0, moved);
  state.orgSelected = new Set();
  state.orgAnchor = null;
  buildOrganizeGrid();
}

// Khoá cache thumbnail: 1 ảnh render chỉ phụ thuộc nguồn + trang gốc (rotation
// áp bằng CSS transform, crop chỉ là dấu chấm — đều không cần render lại).
function orgThumbKey(entry) {
  return `${entry.source || ""}#${entry.srcIndex}`;
}

// Dựng lại toàn bộ lưới (chỉ gọi khi CẤU TRÚC plan đổi: chèn/xoá/đảo). Thumbnail
// lấy từ cache nếu có; chỉ render trang chưa từng render → click chọn/xoay không
// còn kéo theo render lại toàn bộ.
// Thumbnail lưới nạp LƯỜI: chỉ render card gần khung nhìn (IntersectionObserver
// gốc là #organizeGrid) — file 1000 trang không còn bắn cả nghìn render_page
// một lúc. Cache vẫn theo "source#srcIndex"; request đang chạy được dùng chung.
let orgThumbObserver = null;
let orgThumbPending = new Map(); // key → Promise<dataURL> (của đúng cache hiện tại)
let orgThumbPendingCache = null;
function disconnectOrgThumbObserver() {
  if (orgThumbObserver) { orgThumbObserver.disconnect(); orgThumbObserver = null; }
}
function loadOrgThumb(img) {
  const key = img.dataset.thumbKey;
  if (key == null || img.dataset.thumbLoaded) return;
  img.dataset.thumbLoaded = "1";
  const cache = state.orgThumbs;
  const cached = cache.get(key);
  if (cached) { img.src = cached; return; }
  if (orgThumbPendingCache !== cache) { orgThumbPending = new Map(); orgThumbPendingCache = cache; }
  let pr = orgThumbPending.get(key);
  if (!pr) {
    pr = invoke("render_page", { path: img.dataset.thumbPath, page: Number(img.dataset.thumbPage), width: 160 })
      .then((url) => { cache.set(key, url); return url; })
      .finally(() => { if (orgThumbPendingCache === cache) orgThumbPending.delete(key); });
    orgThumbPending.set(key, pr);
  }
  pr.then((url) => { img.src = url; }).catch(() => { delete img.dataset.thumbLoaded; });
}

function buildOrganizeGrid() {
  const box = $("organizeGrid");
  disconnectOrgThumbObserver();
  // Plan tạm {page, rotate} (organize_identity_plan chưa về) → chuẩn hoá sang
  // dạng đầy đủ để thumbnail/lưu dùng được ngay.
  state.pagePlan = state.pagePlan.map((e) => (e && !e.kind && e.page != null)
    ? { kind: "existing", source: null, srcIndex: e.page, rotationDelta: e.rotate || 0, crop: null }
    : e);
  box.innerHTML = "";
  const observer = typeof IntersectionObserver === "function"
    ? new IntersectionObserver((entries) => {
      for (const en of entries) {
        if (!en.isIntersecting) continue;
        observer.unobserve(en.target);
        const im = en.target.querySelector("img");
        if (im) loadOrgThumb(im);
      }
    }, { root: box, rootMargin: "600px 0px" })
    : null;
  orgThumbObserver = observer;
  state.pagePlan.forEach((entry, i) => {
    const dims = (!entry.source && state.pages[entry.srcIndex])
      ? state.pages[entry.srcIndex]
      : { widthPt: entry.widthPt || 612, heightPt: entry.heightPt || 792 };
    const card = document.createElement("div");
    card.className = "org-card" + (state.orgSelected.has(i) ? " selected" : "");
    card.draggable = true;
    card.dataset.index = String(i);
    const wrapH = Math.round(160 * (dims.heightPt / dims.widthPt));
    card.innerHTML =
      `<div class="org-thumb-wrap" style="height:${wrapH}px">` +
      (entry.kind === "blank"
        ? `<div style="width:100%;height:100%;background:#fff"></div>`
        : `<img alt="p${i}"/>`) +
      (entry.crop ? `<div class="org-crop-mark"></div>` : "") +
      `</div><div class="org-n">${i + 1}</div>`;
    const img = card.querySelector("img");
    if (img) {
      const rot = entry.rotationDelta || 0;
      if (rot) img.style.transform = `rotate(${rot}deg)`;
      img.dataset.thumbKey = orgThumbKey(entry);
      img.dataset.thumbPath = entry.source || state.path;
      img.dataset.thumbPage = String(entry.srcIndex);
      if (state.orgThumbs.has(img.dataset.thumbKey) || !observer) loadOrgThumb(img);
      else observer.observe(card);
    }
    card.addEventListener("click", (e) => orgSelectCard(i, e));
    card.addEventListener("dragstart", (e) => e.dataTransfer.setData("text/plain", String(i)));
    card.addEventListener("dragover", (e) => { e.preventDefault(); card.classList.add("drag-over"); });
    card.addEventListener("dragleave", () => card.classList.remove("drag-over"));
    card.addEventListener("drop", (e) => {
      e.preventDefault();
      card.classList.remove("drag-over");
      const from = Number(e.dataTransfer.getData("text/plain"));
      orgMovePage(from, i);
    });
    box.appendChild(card);
  });
  updateOrgSaveState();
}

function orgDeleteSelected() {
  if (!state.orgSelected.size) { $("organizeHint").textContent = t("org.noSelDelete"); return; }
  if (state.orgSelected.size >= state.pagePlan.length) { $("organizeHint").textContent = t("org.cannotDeleteAll"); return; }
  pushUndo();
  state.pagePlan = state.pagePlan.filter((_, i) => !state.orgSelected.has(i));
  state.orgSelected = new Set();
  $("organizeHint").textContent = "";
  buildOrganizeGrid();
}

function orgRotateSelected(delta) {
  if (!state.pagePlan.length) return;
  pushUndo();
  const targets = state.orgSelected.size ? state.orgSelected : new Set(state.pagePlan.map((_, i) => i));
  const cards = $("organizeGrid").children;
  for (const i of targets) {
    const entry = state.pagePlan[i];
    entry.rotationDelta = ((entry.rotationDelta || 0) + delta + 360) % 360;
    // Chỉ xoay ảnh bằng CSS — KHÔNG render lại trang.
    const img = cards[i] && cards[i].querySelector("img");
    if (img) img.style.transform = entry.rotationDelta ? `rotate(${entry.rotationDelta}deg)` : "";
  }
  updateOrgSaveState();
}

async function orgSaveChanges() {
  const snap = docSnap();
  const out = await invoke("pick_save_pdf");
  if (!out || docSnapStale(snap)) return;
  try {
    await invoke("organize_apply", { mainInput: state.path, plan: state.pagePlan, output: out, password: null });
    $("status").textContent = t("org.savedTo", { name: shortName(out) });
    $("orgSave").disabled = true; // đã lưu — plan của file mới là trạng thái gốc
    exitOrganizeMode();
    loadDocument(out);
  } catch (e) {
    $("organizeHint").textContent = t("org.saveErr", { e });
  }
}

function openInsertDialog() {
  const box = openModal(t("org.insertTitle"), `
    <div class="radiorow">
      <label><input type="radio" name="insKind" value="blank" checked> ${t("org.blankPage")}</label>
      <label><input type="radio" name="insKind" value="file"> ${t("org.fromFile")}</label>
    </div>
    <div id="insBlankOpts">
      <label>${t("org.paperSize")}</label>
      <select id="insPaper">
        <option value="same">${t("pagex.insSameSize")}</option>
        <option value="595x842">A4</option>
        <option value="612x792">Letter</option>
        <option value="612x1008">Legal</option>
        <option value="420x595">A5</option>
        <option value="842x1191">A3</option>
        <option value="custom">${t("org.customSize")}</option>
      </select>
      <div class="row" id="insCustomSize" style="display:none">
        <div><label>${t("org.widthPt")}</label><input type="number" id="insW" value="612"></div>
        <div><label>${t("org.heightPt")}</label><input type="number" id="insH" value="792"></div>
      </div>
      <div class="radiorow" id="insOrient" style="display:none">
        <label><input type="radio" name="insOrient" value="portrait" checked> ${t("pagex.portrait")}</label>
        <label><input type="radio" name="insOrient" value="landscape"> ${t("pagex.landscape")}</label>
      </div>
      <div class="row"><div><label>${t("pagex.insCount")}</label><input type="number" id="insCount" value="1" min="1" max="500"></div><div></div></div>
    </div>
    <div id="insFileOpts" style="display:none">
      <label>${t("org.sourceFile")}</label>
      <button id="insPickFile" type="button"><i data-icon="folder-open"></i>${t("org.pickFile")}</button>
      <span id="insFileName" class="status"></span>
      <label>${t("org.rangeLabel")}</label>
      <input type="text" id="insRange" placeholder="${t("org.rangeAllPh")}">
    </div>
    <label>${t("common.position")}</label>
    <div class="radiorow">
      <label><input type="radio" name="insPos" value="before" ${state.orgSelected.size ? "" : "disabled"}> ${t("org.posBefore")}</label>
      <label><input type="radio" name="insPos" value="after" ${state.orgSelected.size ? "checked" : "disabled"}> ${t("org.posAfter")}</label>
      <label><input type="radio" name="insPos" value="end" ${state.orgSelected.size ? "" : "checked"}> ${t("org.posEnd")}</label>
    </div>
    <div class="err" id="insErr"></div>
    <div class="foot"><button id="insCancel">${t("common.cancel")}</button><button id="insOk" class="primary">${t("org.insertBtn")}</button></div>
  `);
  let insertFile = null;
  box.querySelectorAll('input[name=insKind]').forEach((r) => r.addEventListener("change", () => {
    const isFile = box.querySelector('input[name=insKind]:checked').value === "file";
    box.querySelector("#insBlankOpts").style.display = isFile ? "none" : "";
    box.querySelector("#insFileOpts").style.display = isFile ? "" : "none";
  }));
  box.querySelector("#insPaper").addEventListener("change", (e) => {
    box.querySelector("#insCustomSize").style.display = e.target.value === "custom" ? "flex" : "none";
    box.querySelector("#insOrient").style.display = ["custom", "same"].includes(e.target.value) ? "none" : "";
  });
  box.querySelector("#insPickFile").addEventListener("click", async () => {
    const p = await invoke("pick_pdf");
    if (p) { insertFile = p; box.querySelector("#insFileName").textContent = shortName(p); }
  });
  box.querySelector("#insCancel").addEventListener("click", closeModal);
  box.querySelector("#insOk").addEventListener("click", async () => {
    const kind = box.querySelector('input[name=insKind]:checked').value;
    const pos = box.querySelector('input[name=insPos]:checked').value;
    let newEntries = [];
    if (kind === "blank") {
      let w = 612, h = 792;
      const paper = box.querySelector("#insPaper").value;
      if (paper === "custom") {
        w = Number(box.querySelector("#insW").value) || 612;
        h = Number(box.querySelector("#insH").value) || 792;
      } else if (paper === "same") {
        // Cùng cỡ trang đang chọn (hoặc trang hiện tại) — mặc định của Foxit.
        const ref = state.pagePlan[state.orgSelected.size ? Math.min(...state.orgSelected) : Math.min(state.current || 0, state.pagePlan.length - 1)];
        const d = ref && ref.kind === "blank" ? ref : (ref && !ref.source && state.pages[ref.srcIndex]) || { widthPt: 612, heightPt: 792 };
        [w, h] = [d.widthPt, d.heightPt];
        if (ref && ((ref.rotationDelta || 0) % 180) !== 0) [w, h] = [h, w];
      } else {
        [w, h] = paper.split("x").map(Number);
      }
      // Hướng giấy: đổi chiều nếu cần (không áp khi tự nhập kích thước).
      if (paper !== "custom" && paper !== "same") {
        const land = box.querySelector('input[name=insOrient]:checked').value === "landscape";
        if (land !== (w > h)) [w, h] = [h, w];
      }
      const count = Math.max(1, Math.min(500, Number(box.querySelector("#insCount").value) || 1));
      newEntries = Array.from({ length: count }, () => ({ kind: "blank", widthPt: w, heightPt: h, rotationDelta: 0, crop: null }));
    } else {
      if (!insertFile) { box.querySelector("#insErr").textContent = t("org.needSource"); return; }
      let count;
      try {
        const meta = await invoke("open_document", { path: insertFile });
        count = meta.pageCount;
      } catch (e) {
        box.querySelector("#insErr").textContent = t("org.openErr", { e });
        return;
      }
      const rangeStr = box.querySelector("#insRange").value.trim();
      const indices = rangeStr ? parsePageRange(rangeStr, count) : Array.from({ length: count }, (_, i) => i);
      if (!indices.length) { box.querySelector("#insErr").textContent = t("org.badRange"); return; }
      newEntries = indices.map((idx) => ({ kind: "existing", source: insertFile, srcIndex: idx, rotationDelta: 0, crop: null }));
    }
    let at = state.pagePlan.length;
    if (pos === "before") at = Math.min(...state.orgSelected);
    else if (pos === "after") at = Math.max(...state.orgSelected) + 1;
    pushUndo();
    state.pagePlan.splice(at, 0, ...newEntries);
    state.orgSelected = new Set();
    buildOrganizeGrid();
    closeModal();
  });
}

function openExtractDialog() {
  if (!state.orgSelected.size) { $("organizeHint").textContent = t("org.noSelExtract"); return; }
  const box = openModal(t("org.extractTitle"), `
    <p>${t("org.extractIntro", { n: state.orgSelected.size })}</p>
    <label><input type="checkbox" id="extDeleteAfter"> ${t("org.extractDeleteAfter")}</label>
    <div class="err" id="extErr"></div>
    <div class="foot"><button id="extCancel">${t("common.cancel")}</button><button id="extOk" class="primary">${t("org.extractBtn")}</button></div>
  `);
  box.querySelector("#extCancel").addEventListener("click", closeModal);
  box.querySelector("#extOk").addEventListener("click", async () => {
    const snap = docSnap();
    const out = await invoke("pick_save_pdf");
    if (!out || docSnapStale(snap)) return;
    const indices = Array.from(state.orgSelected).sort((a, b) => a - b);
    const plan = indices.map((i) => state.pagePlan[i]);
    try {
      await invoke("organize_apply", { mainInput: state.path, plan, output: out, password: null });
      if (box.querySelector("#extDeleteAfter").checked) {
        pushUndo();
        state.pagePlan = state.pagePlan.filter((_, i) => !state.orgSelected.has(i));
        state.orgSelected = new Set();
        buildOrganizeGrid();
      }
      $("organizeHint").textContent = t("org.extractedTo", { name: shortName(out) });
      closeModal();
    } catch (e) {
      box.querySelector("#extErr").textContent = t("org.err", { e });
    }
  });
}

function openReplaceDialog() {
  if (!state.orgSelected.size) { $("organizeHint").textContent = t("org.noSelReplace"); return; }
  const box = openModal(t("org.replaceTitle"), `
    <p>${t("org.replaceIntro", { n: state.orgSelected.size })}</p>
    <label>${t("org.sourceFile")}</label>
    <button id="repPickFile" type="button"><i data-icon="folder-open"></i>${t("org.pickFile")}</button>
    <span id="repFileName" class="status"></span>
    <label>${t("org.srcRangeLabel")}</label>
    <input type="text" id="repRange" placeholder="${t("org.rangeAllPh")}">
    <div class="err" id="repErr"></div>
    <div class="foot"><button id="repCancel">${t("common.cancel")}</button><button id="repOk" class="primary">${t("org.replaceBtn")}</button></div>
  `);
  let file = null;
  box.querySelector("#repPickFile").addEventListener("click", async () => {
    const p = await invoke("pick_pdf");
    if (p) { file = p; box.querySelector("#repFileName").textContent = shortName(p); }
  });
  box.querySelector("#repCancel").addEventListener("click", closeModal);
  box.querySelector("#repOk").addEventListener("click", async () => {
    if (!file) { box.querySelector("#repErr").textContent = t("org.needSource"); return; }
    let count;
    try {
      const meta = await invoke("open_document", { path: file });
      count = meta.pageCount;
    } catch (e) {
      box.querySelector("#repErr").textContent = t("org.openErr", { e });
      return;
    }
    const rangeStr = box.querySelector("#repRange").value.trim();
    const indices = rangeStr ? parsePageRange(rangeStr, count) : Array.from({ length: count }, (_, i) => i);
    if (!indices.length) { box.querySelector("#repErr").textContent = t("org.badRange"); return; }
    const newEntries = indices.map((idx) => ({ kind: "existing", source: file, srcIndex: idx, rotationDelta: 0, crop: null }));
    const sorted = Array.from(state.orgSelected).sort((a, b) => a - b);
    const at = sorted[0];
    pushUndo();
    state.pagePlan = state.pagePlan.filter((_, i) => !state.orgSelected.has(i));
    state.pagePlan.splice(Math.min(at, state.pagePlan.length), 0, ...newEntries);
    state.orgSelected = new Set();
    buildOrganizeGrid();
    closeModal();
  });
}

function openMergeDialog() {
  let files = [];
  const box = openModal(t("orgx.mergeTitle"), `
    <button id="mrgAdd" type="button">➕ ${t("orgx.addFile")}</button>
    <div id="mrgList" style="margin-top:8px;"></div>
    <div class="err" id="mrgErr"></div>
    <div class="foot"><button id="mrgCancel">${t("common.cancel")}</button><button id="mrgOk" class="primary">${t("orgx.mergeOk")}</button></div>
  `);
  function renderList() {
    box.querySelector("#mrgList").innerHTML = files.map((f, i) =>
      `<div class="row" style="margin-bottom:4px;align-items:center;">` +
      `<span style="flex:3">${i + 1}. ${shortName(f)}</span>` +
      `<button data-up="${i}" type="button" title="${t("orgx.moveUp")}" ${i === 0 ? "disabled" : ""}>↑</button>` +
      `<button data-down="${i}" type="button" title="${t("orgx.moveDown")}" ${i === files.length - 1 ? "disabled" : ""}>↓</button>` +
      `<button data-rm="${i}" type="button" title="${t("orgx.remove")}">✕</button></div>`
    ).join("");
  }
  box.querySelector("#mrgAdd").addEventListener("click", async () => {
    const p = await invoke("pick_pdf");
    if (p) { files.push(p); renderList(); }
  });
  box.querySelector("#mrgList").addEventListener("click", (e) => {
    const t = e.target;
    if (t.dataset.up != null) {
      const i = Number(t.dataset.up);
      [files[i - 1], files[i]] = [files[i], files[i - 1]];
      renderList();
    } else if (t.dataset.down != null) {
      const i = Number(t.dataset.down);
      [files[i + 1], files[i]] = [files[i], files[i + 1]];
      renderList();
    } else if (t.dataset.rm != null) {
      files.splice(Number(t.dataset.rm), 1);
      renderList();
    }
  });
  box.querySelector("#mrgCancel").addEventListener("click", closeModal);
  box.querySelector("#mrgOk").addEventListener("click", async () => {
    if (files.length < 1) { box.querySelector("#mrgErr").textContent = t("orgx.mergeNeedFile"); return; }
    const out = await invoke("pick_save_pdf");
    if (!out) return;
    try {
      await invoke("organize_merge", { files, output: out });
      $("status").textContent = t("orgx.mergeDone", { n: files.length, name: shortName(out) });
      closeModal();
    } catch (e) {
      box.querySelector("#mrgErr").textContent = t("orgx.err", { e });
    }
  });
  renderList();
}

function openSplitDialog() {
  // Hộp thoại nhiều chế độ (số trang / dung lượng / bookmark / dải trang) — features/bookmarks.js.
  if (typeof openSplitDialogEx === "function") return openSplitDialogEx();
  const box = openModal(t("orgx.splitTitle"), `
    <label>${t("orgx.splitPerFile")}</label>
    <input type="number" id="splitN" value="1" min="1">
    <div class="err" id="splitErr"></div>
    <div class="foot"><button id="splitCancel">${t("common.cancel")}</button><button id="splitOk" class="primary">${t("orgx.splitOk")}</button></div>
  `);
  box.querySelector("#splitCancel").addEventListener("click", closeModal);
  box.querySelector("#splitOk").addEventListener("click", async () => {
    const n = Math.max(1, Number(box.querySelector("#splitN").value) || 1);
    const outDir = await invoke("pick_dir");
    if (!outDir) return;
    try {
      // Tên gốc người dùng mở (không phải file tạm ff_repaired_*.pdf sau khi sửa lỗi).
      const base = shortName(state.origPath || state.path).replace(/(\.pdf)+$/i, "");
      const outs = await invoke("organize_split", {
        input: state.path, pagesPerFile: n, outDir, baseName: base, password: null,
      });
      $("status").textContent = t("orgx.splitDone", { n: outs.length, dir: outDir });
      closeModal();
    } catch (e) {
      box.querySelector("#splitErr").textContent = t("orgx.err", { e });
    }
  });
}

// Crop: tái dùng cơ chế kéo-vẽ hình chữ nhật đã có cho tool "square" — xem
// nhánh `tool === "crop"` trong onPagesMouseUp. Tìm theo `srcIndex` (không
// theo vị trí trong pagePlan) vì viewer luôn hiển thị trang theo số trang GỐC
// của file đang mở, bất kể pagePlan đã bị đảo/chèn/xoá hay chưa.
function openCropDialog(pageIdx, rectPdf) {
  const p = state.pages[pageIdx];
  // Lề Trái/Phải/Trên/Dưới tính theo trang ĐANG HIỂN THỊ (đã xoay/crop);
  // crop box ghi xuống engine ở không gian PDF chưa xoay (viewRectToPdf).
  const mv = pdfRectToView(p, rectPdf);
  const m = {
    left: mv.x,
    bottom: p.heightPt - (mv.y + mv.h),
    right: p.widthPt - (mv.x + mv.w),
    top: mv.y,
  };
  const box = openModal(t("orgx.cropTitle"), `
    <div class="row">
      <div><label>${t("orgx.cropL")}</label><input type="number" id="cropL" value="${m.left.toFixed(1)}"></div>
      <div><label>${t("orgx.cropR")}</label><input type="number" id="cropR" value="${m.right.toFixed(1)}"></div>
    </div>
    <div class="row">
      <div><label>${t("orgx.cropT")}</label><input type="number" id="cropT" value="${m.top.toFixed(1)}"></div>
      <div><label>${t("orgx.cropB")}</label><input type="number" id="cropB" value="${m.bottom.toFixed(1)}"></div>
    </div>
    <div class="radiorow">
      <label><input type="radio" name="cropScope" value="this" checked> ${t("orgx.cropThis")}</label>
      <label><input type="radio" name="cropScope" value="all"> ${t("orgx.cropAll")}</label>
    </div>
    <p class="status">${t("orgx.cropNote")}</p>
    <div class="foot"><button id="cropCancel">${t("common.cancel")}</button><button id="cropOk" class="primary">${t("common.apply")}</button></div>
  `);
  box.querySelector("#cropCancel").addEventListener("click", () => {
    closeModal();
    drawAnnotsForPage(pageIdx);
  });
  box.querySelector("#cropOk").addEventListener("click", () => {
    const l = Number(box.querySelector("#cropL").value) || 0;
    const r = Number(box.querySelector("#cropR").value) || 0;
    const t = Number(box.querySelector("#cropT").value) || 0;
    const b = Number(box.querySelector("#cropB").value) || 0;
    const scope = box.querySelector('input[name=cropScope]:checked').value;
    pushUndo();
    for (const entry of state.pagePlan) {
      const isThis = !entry.source && entry.srcIndex === pageIdx;
      if (scope === "all" || isThis) {
        const dims = (!entry.source && state.pages[entry.srcIndex]) ? state.pages[entry.srcIndex] : p;
        entry.crop = viewRectToPdf(dims, l, t, dims.widthPt - r, dims.heightPt - b);
      }
    }
    closeModal();
    setTool(null);
    drawAnnotsForPage(pageIdx);
    updateOrgSaveState();
    $("status").textContent = window.t("orgx.cropDone");
  });
}

// ---------- Phase 4: Sửa nội dung (Edit) ----------
// Mô hình "materialize tức thì": mỗi thao tác (sửa text / xoá / thêm / di
// chuyển) được áp NGAY vào 1 file tạm mới (editBase) qua edit_apply, rồi đọc
// lại object + render ảnh từ file đó. Nhờ vậy: index object luôn khớp ảnh đang
// hiện (WYSIWYG thật), không phải tự suy đoán; undo = quay lại file tạm trước.

const EDIT_STAGE_W = 820; // px bề rộng ảnh trang khi sửa

function enterEditMode(pageIndex) {
  if (!state.path) { $("status").textContent = t("edit.openFirst"); return; }
  if (state.organizeMode) exitOrganizeMode();
  state.editMode = true;
  state.editPage = Number.isInteger(pageIndex) ? pageIndex : state.current;
  // Kế thừa mức zoom đang xem để không "giật" cỡ hiển thị khi vào chế độ sửa.
  state.editZoom = Math.max(0.25, Math.min(4, state.zoom));
  state.editBase = state.path;
  state.editUndo = [];
  state.editRedo = [];
  state.editTemps = [];
  state.editSel = null;
  state.editArm = null;
  state.editPendingImage = null;
  $("annobar").classList.add("hidden");
  $("editBar").classList.remove("hidden");
  $("viewport").classList.add("hidden");
  $("editStage").classList.remove("hidden");
  $("sidebar").classList.add("hidden");
  $("editModeBtn").classList.add("active");
  setTool(null);
  updateEditUndoButtons(); // stack sửa rỗng → 2 nút chung phải tối ngay, không đợi loadEditPage
  resetDocFonts(); // font nhúng nạp theo phiên sửa (subset mỗi file khác nhau)
  buildEditColumn();
  // Đứng ngay tại trang vào sửa (không smooth — vừa mở chế độ, chưa có ngữ cảnh cuộn).
  const slot0 = state.editSlots[state.editPage];
  if (slot0) slot0.scrollIntoView({ block: "start", behavior: "instant" });
  loadEditPage();
}
// Dọn mọi file làm việc tạm của phiên sửa (backend chỉ xoá đúng ff_edit_*.pdf
// trong thư mục temp nên gọi thoải mái).
function cleanupEditTemps() {
  if (state.editTemps.length) {
    invoke("edit_cleanup", { paths: state.editTemps.slice() }).catch(() => {});
    state.editTemps = [];
  }
}

function exitEditMode() {
  cleanupEditTemps();
  state.editMode = false;
  // Stack sửa nội dung trỏ tới các file tạm VỪA bị xoá ở trên → bỏ luôn, và
  // trả 2 nút Hoàn tác/Làm lại (dùng chung) về stack chú thích/tổ chức trang.
  // Thiếu bước này: sau khi hoàn tác hết trong chế độ Sửa rồi thoát ra, nút
  // Hoàn tác vẫn TỐI dù còn chú thích chưa hoàn tác (và ngược lại).
  state.editUndo = [];
  state.editRedo = [];
  $("annobar").classList.remove("hidden");
  $("editBar").classList.add("hidden");
  $("viewport").classList.remove("hidden");
  $("editStage").classList.add("hidden");
  $("sidebar").classList.remove("hidden");
  $("editModeBtn").classList.remove("active");
  $("editOverlay").innerHTML = "";
  updateUndoRedoButtons();
}
function toggleEditMode() {
  if (state.editMode) exitEditMode();
  else enterEditMode();
}

// Đúp chuột vào CHỮ trên viewer thường (chuẩn Foxit Editor): tự vào chế độ
// Sửa nội dung đúng trang + mở ngay ô sửa tại đoạn vừa đúp. Đúp vùng trống
// hoặc đang cầm công cụ chú thích thì không làm gì.
async function onViewerDblClick(e) {
  if (state.editMode || state.organizeMode || state.tool) return;
  // Chú thích có handler đúp riêng (freetext) hoặc là element tương tác — bỏ qua.
  if (e.target.closest(".a-editor, .a-hl, .a-box, .a-text, .a-note, .redact-mark")) return;
  const slot = e.target.closest(".page-slot");
  if (!slot) return;
  const idx = Number(slot.dataset.index);
  const r = slot.getBoundingClientRect();
  const p = cssToPdf(idx, e.clientX - r.left, e.clientY - r.top);

  let objs;
  try {
    objs = await invoke("edit_list_objects", { path: state.path, page: idx, password: null });
  } catch (_) {
    return; // trang không đọc được object → giữ nguyên viewer
  }
  if (!pickTextAt(objs, p.x, p.y)) return; // đúp vùng trống: như Foxit, không làm gì

  // Bỏ selection từ đúp chuột (browser tự bôi 1 từ trong text layer).
  const sel = window.getSelection();
  if (sel) sel.removeAllRanges();
  state.editPendingPoint = { x: p.x, y: p.y };
  enterEditMode(idx);
}

// Đọc lại object + render ảnh trang hiện tại từ editBase, dựng overlay box.
// Guard số thứ tự: chuyển trang/zoom nhanh tạo nhiều lượt nạp song song —
// chỉ lượt MỚI NHẤT được ghi vào DOM/state (lượt chậm về sau bị bỏ).
let editLoadSeq = 0;
async function loadEditPage() {
  const mySeq = ++editLoadSeq;
  const p = state.pages[state.editPage];
  const stageW = editStageWidth(p);
  state.editScale = stageW / p.widthPt;
  try {
    const [url, objs] = await Promise.all([
      invoke("render_page", { path: state.editBase, page: state.editPage, width: stageW }),
      invoke("edit_list_objects", { path: state.editBase, page: state.editPage, password: null }),
    ]);
    if (mySeq !== editLoadSeq) return; // đã có lượt nạp mới hơn — bỏ lượt này
    placeEditWrap(); // wrap sửa được nằm đúng slot của trang active
    // Object nằm TRONG Form XObject (file Canva/Illustrator): sửa/xoá text
    // được xử lý bằng PHẪU THUẬT stream ở engine (trong suốt với UI) — không
    // cần mở gói trang.
    const img = $("editImg");
    img.src = url;
    img.style.width = stageW + "px";
    state.editObjects = objs;
    // Nạp trước font nhúng của mọi run text (dedup theo tên font) + font Noto
    // đóng gói cùng phân loại — đến lúc đúp mở ô sửa mọi face đã sẵn.
    for (const o of objs) {
      if (o.kind !== "text") continue;
      ensureDocFont(o, state.editBase, state.editPage);
      ensureAppFont(fontClassOf(o.fontFamily), o.fontBold, o.fontItalic);
      if (hasCjk(o.text)) ensureAppFont("cjk", o.fontBold, false);
    }
    buildEditOverlay();
    $("pageInput").value = state.editPage + 1;
    updateZoomLabel();
    // Đang "armed" (Thêm chữ/ảnh) → giữ gợi ý "bấm lên trang để đặt", không ghi đè.
    $("editHint").textContent = editArmedHint() || t("edit.pageInfo", { page: state.editPage + 1, count: objs.length });
  } catch (e) {
    $("editHint").textContent = t("edit.errLoadPage", { e });
  }
  $("edSave").disabled = state.editBase === state.path; // chưa có thay đổi nào
  $("edDiscard").disabled = state.editBase === state.path;
  updateEditUndoButtons();
  refreshRoSlots(); // editBase có thể vừa đổi (op/undo/redo) → trang khác render lại

  // Đúp chuột từ viewer thường (kiểu Foxit): vào thẳng ô sửa tại điểm đã đúp.
  const pending = state.editPendingPoint;
  if (pending) {
    state.editPendingPoint = null;
    const o = pickTextAt(state.editObjects, pending.x, pending.y);
    if (o) {
      selectEditObject(o.index);
      // Chờ ảnh trang decode xong để mọi phép đo theo ảnh (ô sửa, con trỏ) đúng.
      const img = $("editImg");
      if (img.decode) { try { await img.decode(); } catch (_) {} }
      // Toạ độ chuột giả lập từ điểm PDF đã đúp → con trỏ đặt đúng chỗ đó.
      const ir = img.getBoundingClientRect();
      const v = pdfToView(p, pending.x, pending.y);
      startTextEdit(o, {
        clientX: ir.left + v.x * state.editScale,
        clientY: ir.top + v.y * state.editScale,
      });
    }
  }
}

// Text object dưới điểm (x,y) điểm PDF: ưu tiên box CHỨA điểm (nới 3pt, chọn
// box nhỏ nhất khi chồng nhau), fallback box gần nhất trong 12pt.
function pickTextAt(objs, x, y) {
  const texts = objs.filter((o) => o.kind === "text");
  const pad = 3;
  const containing = texts.filter(
    (o) => x >= o.rect.left - pad && x <= o.rect.right + pad && y >= o.rect.bottom - pad && y <= o.rect.top + pad
  );
  if (containing.length) {
    containing.sort(
      (a, b) =>
        (a.rect.right - a.rect.left) * (a.rect.top - a.rect.bottom) -
        (b.rect.right - b.rect.left) * (b.rect.top - b.rect.bottom)
    );
    return containing[0];
  }
  let best = null;
  let bestD = 12;
  for (const o of texts) {
    const dx = Math.max(o.rect.left - x, 0, x - o.rect.right);
    const dy = Math.max(o.rect.bottom - y, 0, y - o.rect.top);
    const d = Math.hypot(dx, dy);
    if (d < bestD) { bestD = d; best = o; }
  }
  return best;
}

function editBoxStyle(rect) {
  const s = state.editScale;
  const v = pdfRectToView(state.pages[state.editPage], rect);
  return {
    left: v.x * s + "px",
    top: v.y * s + "px",
    width: Math.max(2, v.w * s) + "px",
    height: Math.max(2, v.h * s) + "px",
  };
}

function buildEditOverlay() {
  const ov = $("editOverlay");
  ov.innerHTML = "";
  ov.classList.toggle("armed", !!state.editArm);

  // TEXT: 1 khung mỗi DÒNG thị giác (như Foxit) — không vẽ ô chi chít từng
  // run khi PDF cắt dòng thành từng từ/ký tự. Chọn/kéo/xoá tác động CẢ DÒNG.
  const lines = clusterTextLines(state.editObjects);
  lines.forEach((line) => {
    const box = document.createElement("div");
    box.className = "edit-box kind-text";
    // Đại diện dòng: ưu tiên run chữ thật (không phải bullet) để đúp mở đúng đoạn.
    const rep =
      line.runs.find((r) => (r.text || "").trim() && !isMarkerRun(r, line.runs)) ||
      line.runs.find((r) => (r.text || "").trim()) ||
      line.runs[0];
    box.dataset.index = String(rep.index);
    box.dataset.runs = JSON.stringify(line.runs.map((r) => r.index));
    Object.assign(box.style, editBoxStyle(line.rect));
    box.title = composeLineText(line.runs);
    box.addEventListener("mousedown", (e) => onEditBoxMouseDown(e, rep, line.runs));
    box.addEventListener("click", (e) => {
      if (state.editArm) return;
      e.stopPropagation();
      selectEditObject(rep.index, line.runs.map((r) => r.index));
    });
    box.addEventListener("dblclick", (e) => { e.stopPropagation(); startTextEdit(rep, e); });
    ov.appendChild(box);
  });

  // Ảnh/form: khung theo từng object như cũ (có resize).
  state.editObjects.forEach((o) => {
    if (o.kind !== "image" && o.kind !== "form") return;
    // Form đã liệt kê con riêng (file Canva gói cả trang vào form): khung của
    // form phủ kín trang sẽ che hết con → bỏ. Ảnh/form TRONG form: chưa sửa
    // được (di chuyển/thay cần địa chỉ lồng) → cũng bỏ khung.
    if (o.expanded || o.nested) return;
    const box = document.createElement("div");
    box.className = "edit-box kind-" + o.kind;
    box.dataset.index = String(o.index);
    Object.assign(box.style, editBoxStyle(o.rect));
    box.title = o.kind;
    box.addEventListener("mousedown", (e) => onEditBoxMouseDown(e, o, [o.index]));
    box.addEventListener("click", (e) => {
      if (state.editArm) return;
      e.stopPropagation();
      selectEditObject(o.index, [o.index]);
    });
    ov.appendChild(box);
  });
  if (window.editx) editx.decorateOverlay(ov); // khung hình vẽ (path) — features/editx.js
  refreshEditSelection();
}

// Cập nhật trạng thái chọn TẠI CHỖ (không dựng lại overlay) — quan trọng để
// double-click không bị mất element giữa 2 lần click.
function refreshEditSelection() {
  const ov = $("editOverlay");
  ov.querySelectorAll(".edit-box").forEach((box) => {
    const isSel = Number(box.dataset.index) === state.editSel ||
      !!(window.editx && editx.isSelected(Number(box.dataset.index)));
    box.classList.toggle("selected", isSel);
    const existing = box.querySelector(".ed-handle");
    const o = state.editObjects.find((x) => x.index === Number(box.dataset.index));
    const resizable = o && (o.kind === "image" || o.kind === "form" || o.kind === "path");
    if (isSel && resizable && !existing) {
      const h = document.createElement("div");
      h.className = "ed-handle";
      h.addEventListener("mousedown", (e) => onEditResizeMouseDown(e, o));
      box.appendChild(h);
    } else if ((!isSel || !resizable) && existing) {
      existing.remove();
    }
  });
}

// Chọn 1 khung. `runIndices`: mọi run thuộc khung (dòng text = nhiều run) —
// thao tác xoá/kéo/đổi thuộc tính áp cho TẤT CẢ.
// Gợi ý của công cụ đang "armed" (null nếu không armed).
function editArmedHint() {
  if (state.editArm === "image") return t("edit.clickToPlaceImage");
  if (state.editArm === "text") return t("ev.addTextHint");
  return null;
}

function selectEditObject(index, runIndices) {
  if (window.editx && editx.beforeSelect(index, runIndices)) return; // Shift+click: chọn nhiều
  state.editSel = index != null && index >= 0 ? index : null;
  state.editSelRuns = state.editSel != null ? (runIndices || [state.editSel]) : [];
  const o = state.editObjects.find((x) => x.index === state.editSel);
  const isText = o && o.kind === "text";
  const isImage = o && o.kind === "image";
  $("edDelete").disabled = !o;
  $("edReplaceImage").disabled = !isImage;
  $("edFontSize").disabled = !isText;
  $("edColorBtn").disabled = !isText;
  $("edFontFamily").disabled = !isText;
  $("edBold").disabled = !isText;
  $("edItalic").disabled = !isText;
  if (isText) {
    $("edFontSize").value = Math.round(o.fontSize || 12);
    if (o.color) { state.editColor = o.color.slice(0, 3); $("edSw").style.background = rgbCss(state.editColor); }
    // Ô font: mặc định "(giữ nguyên: <family gốc>)" — chỉ đổi khi người dùng chọn khác.
    $("edFontFamily").options[0].textContent = o.fontFamily
      ? t("edit.fontKeepNamed", { font: o.fontFamily })
      : t("edit.fontKeep");
    $("edFontFamily").value = "";
    $("edBold").classList.toggle("on", !!o.fontBold);
    $("edItalic").classList.toggle("on", !!o.fontItalic);
    const emb = o.fontEmbedded == null ? "" : o.fontEmbedded ? " · " + t("edit.fontEmbedded") : " · " + t("edit.fontSystem");
    $("editHint").textContent = editArmedHint() ||
      `${o.fontFamily || o.fontName || "?"} · ${Math.round(o.fontSize || 0)}pt${emb}`;
  } else {
    $("edFontFamily").options[0].textContent = t("edit.fontKeep");
    $("edBold").classList.remove("on");
    $("edItalic").classList.remove("on");
  }
  if (window.editx) editx.afterSelect(o);
  refreshEditSelection();
}

function updateEditUndoButtons() {
  // Dùng chung 2 nút Hoàn tác/Làm lại toàn cục khi đang ở chế độ sửa.
  if (!state.editMode) return;
  $("undoBtn").disabled = state.editUndo.length === 0;
  $("redoBtn").disabled = state.editRedo.length === 0;
}

// Áp 1 nhóm op (1 thao tác người dùng): lưu editBase cũ vào stack undo,
// materialize ra file tạm mới, ghi nhận file tạm để dọn khi thoát.
async function stageEditOps(ops) {
  // Đếm thao tác đang áp dụng dở — shell hỏi xác nhận trước khi rời chế độ sửa.
  state.editPending = (state.editPending || 0) + 1;
  try {
    const out = await invoke("edit_apply_to_temp", {
      input: state.editBase, page: state.editPage, ops, password: null,
    });
    state.editTemps.push(out);
    state.editUndo.push(state.editBase);
    state.editRedo = [];
    state.editBase = out;
    state.editSel = null;
    selectEditObject(-1);
    await loadEditPage();
  } catch (e) {
    $("editHint").textContent = t("edit.err", { e });
  } finally {
    state.editPending--;
  }
}

function stageEditOp(op) {
  return stageEditOps([op]);
}

function editUndo() {
  if (!state.editUndo.length) return;
  state.editRedo.push(state.editBase);
  state.editBase = state.editUndo.pop();
  state.editSel = null;
  loadEditPage();
}
function editRedo() {
  if (!state.editRedo.length) return;
  state.editUndo.push(state.editBase);
  state.editBase = state.editRedo.pop();
  state.editSel = null;
  loadEditPage();
}

// CSS font-family xấp xỉ cho family PDF (để ô sửa hiển thị đúng dáng chữ).
// Tên family từ engine là dạng PostScript CamelCase KHÔNG dấu cách
// ("TimesNewRoman", "SegoeUI", "OpenSans") — không khớp tên font cài trên máy
// nên CSS rơi về serif/sans-serif mặc định (ô sửa sai font). Map alias phổ biến
// + tự tách CamelCase thành tên có dấu cách.
const FONT_CSS_ALIASES = {
  helvetica: "Arial",
  helveticaneue: "Arial",
  arial: "Arial",
  arialmt: "Arial",
  times: "Times New Roman",
  timesroman: "Times New Roman",
  timesnewroman: "Times New Roman",
  timesnewromanps: "Times New Roman",
  courier: "Courier New",
  couriernew: "Courier New",
  couriernewps: "Courier New",
  segoeui: "Segoe UI",
};
// ---------- Font NHÚNG của tài liệu cho ô sửa ----------
// Máy người dùng thường KHÔNG cài font của PDF: WebView thay bằng font hệ
// thống gần giống (NotoSansMono-Bold → Consolas-Bold nét mảnh — user thấy
// như "mất in đậm"; NotoSans → Arial). Nạp bytes font nhúng từ engine vào
// WebView (FontFace) rồi đặt family đó LÊN ĐẦU stack của ô sửa → chữ trong ô
// đúng font thật của tài liệu. Glyph thiếu trong subset tự rơi xuống stack cũ.
let docFontSeq = 0; // đổi phiên sửa = bỏ face cũ (subset khác coverage)
const docFonts = new Map(); // fontName -> family đã nạp | null (lỗi) | Promise
const docFontFaces = [];

function resetDocFonts() {
  docFontSeq++;
  for (const f of docFontFaces) { try { document.fonts.delete(f); } catch (_) {} }
  docFontFaces.length = 0;
  docFonts.clear();
}

// Nạp lười theo TÊN font (NotoSansMono-Bold...): mỗi tên chỉ đọc bytes 1 lần,
// dùng 1 run đại diện để lấy dữ liệu. Lỗi (font không nhúng, không parse
// được) → đánh dấu null, ô sửa dùng stack hệ thống như cũ.
function ensureDocFont(run, path, page) {
  const name = run && run.fontName;
  if (!name || docFonts.has(name)) return;
  const fam = "ff-doc-" + docFontSeq + "-" + name.replace(/[^A-Za-z0-9_-]/g, "");
  const p = (async () => {
    try {
      const b64 = await invoke("edit_font_data", { path, page, index: run.index, password: null });
      const bytes = Uint8Array.from(atob(b64), (c) => c.charCodeAt(0));
      const face = new FontFace(fam, bytes.buffer, {
        weight: run.fontBold ? "700" : "400",
        style: run.fontItalic ? "italic" : "normal",
      });
      await face.load();
      document.fonts.add(face);
      docFontFaces.push(face);
      docFonts.set(name, fam);
      return fam;
    } catch (_) {
      docFonts.set(name, null);
      return null;
    }
  })();
  docFonts.set(name, p);
}

// ---- Tầng đỡ: bộ font ĐÓNG GÓI theo app (Noto, phủ tiếng Việt) ----
// Glyph không có trong subset nhúng (ký tự MỚI gõ vào), font không nhúng hay
// không vá được → rơi xuống font Noto đóng gói — GIỐNG NHAU trên mọi máy,
// không rơi về font hệ điều hành "gần giống".
const appFonts = new Map(); // kind -> true | false | Promise (bền theo app)

function appFontKind(cls, bold, italic) {
  // mono/cjk không có biến thể italic riêng — trình duyệt tự nghiêng.
  if (cls === "mono" || cls === "cjk") return cls + "-" + (bold ? "bold" : "regular");
  const style = bold && italic ? "bolditalic" : bold ? "bold" : italic ? "italic" : "regular";
  return cls + "-" + style;
}

// Text có ký tự CJK (Hoa/Nhật/Hàn)? — nạp thêm gói CJK tuỳ chọn nếu app kèm.
function hasCjk(text) {
  return /[぀-ヿ㐀-䶿一-鿿가-힯]/.test(text || "");
}

// Phân loại serif/sans/mono theo stack CSS đã suy cho family của run.
function fontClassOf(family) {
  const stack = cssFontStack(family).toLowerCase();
  if (stack.endsWith("monospace")) return "mono";
  if (/[^-]serif$/.test(stack)) return "serif";
  return "sans";
}

function ensureAppFont(cls, bold, italic) {
  const kind = appFontKind(cls, !!bold, !!italic);
  if (appFonts.has(kind)) return;
  const p = (async () => {
    try {
      const b64 = await invoke("app_font_data", { kind });
      const bytes = Uint8Array.from(atob(b64), (c) => c.charCodeAt(0));
      const face = new FontFace("ff-app-" + cls, bytes.buffer, {
        weight: bold ? "700" : "400",
        style: cls !== "mono" && italic ? "italic" : "normal",
      });
      await face.load();
      document.fonts.add(face);
      appFonts.set(kind, true);
      return true;
    } catch (_) {
      appFonts.set(kind, false); // bản build không kèm fonts/ → stack cũ
      return false;
    }
  })();
  appFonts.set(kind, p);
}

// Stack font cho 1 run trong ô sửa: font NHÚNG của tài liệu đứng đầu → font
// Noto đóng gói theo app (+CJK nếu chữ CJK) → stack hệ thống (lưới cuối).
function editFontStack(run, fallbackFamily) {
  const base = cssFontStack(fallbackFamily);
  let mid = '"ff-app-' + fontClassOf(fallbackFamily) + '", ';
  if (run && hasCjk(run.text)) mid += '"ff-app-cjk", ';
  const fam = run && run.fontName ? docFonts.get(run.fontName) : null;
  const head = typeof fam === "string" && fam ? '"' + fam + '", ' : "";
  return head + mid + base;
}

function cssFontStack(family) {
  if (!family) return "sans-serif";
  const k = family.toLowerCase().replace(/[^a-z0-9]/g, "");
  const generic = /times|georgia|garamond|palatino|cambria|book|serif/.test(k)
    ? "serif"
    : /courier|consolas|mono/.test(k)
      ? "monospace"
      : "sans-serif";
  const parts = [`"${family}"`];
  const spaced = family.replace(/([a-z0-9])([A-Z])/g, "$1 $2");
  if (spaced !== family) parts.push(`"${spaced}"`);
  const alias = FONT_CSS_ALIASES[k];
  if (alias && alias !== family && alias !== spaced) parts.push(`"${alias}"`);
  parts.push(generic);
  return parts.join(", ");
}

// Ghép nội dung 1 dòng từ các run: chèn khoảng trắng khi 2 run hở nhau rõ.
function composeLineText(runs) {
  let s = "";
  for (let i = 0; i < runs.length; i++) {
    const t = runs[i].text || "";
    if (i > 0) {
      const gap = runs[i].rect.left - runs[i - 1].rect.right;
      const em = (runs[i].fontSize || 12) * 0.28;
      if (gap > em && !s.endsWith(" ") && !t.startsWith(" ")) s += " ";
    }
    s += t;
  }
  return s;
}

// Gom TOÀN BỘ text run của trang thành các DÒNG thị giác. PDF từ Word hay cắt
// 1 dòng thành run theo TỪNG TỪ/KÝ TỰ xen run rỗng, bbox chữ có dấu (Ạ, Ợ)
// tụt thấp hơn hẳn — nên cluster theo GIAO DỌC (≥50% chiều cao nhỏ hơn) thay
// vì so baseline, rồi tách cột theo khoảng hở ngang lớn. Trả mảng dòng
// {runs (trái→phải, gồm cả run rỗng trong tầm), rect (union), fs (cỡ lớn nhất)}.
function clusterTextLines(objs) {
  const texts = objs.filter((o) => o.kind === "text");
  const real = texts.filter((o) => o.rect.top - o.rect.bottom > 0.5 && o.rect.right - o.rect.left > 0.1);
  const degenerate = texts.filter((o) => !real.includes(o)); // run rỗng/điểm

  // (1) Cụm theo giao dọc.
  const bands = [];
  for (const r of real.slice().sort((a, b) => b.rect.bottom - a.rect.bottom)) {
    const h = r.rect.top - r.rect.bottom;
    const band = bands.find((bd) => {
      const ov = Math.min(bd.top, r.rect.top) - Math.max(bd.bottom, r.rect.bottom);
      return ov > 0.5 * Math.min(bd.top - bd.bottom, h);
    });
    if (band) {
      band.runs.push(r);
      band.top = Math.max(band.top, r.rect.top);
      band.bottom = Math.min(band.bottom, r.rect.bottom);
    } else {
      bands.push({ top: r.rect.top, bottom: r.rect.bottom, runs: [r] });
    }
  }

  // (2) Trong mỗi cụm dọc: xếp trái→phải, tách dòng/cột khi hở quá lớn.
  const lines = [];
  for (const band of bands) {
    band.runs.sort((a, b) => a.rect.left - b.rect.left);
    let cur = null;
    for (const r of band.runs) {
      const fs = r.fontSize || 12;
      const gapMax = Math.max(fs * 1.7, 10);
      if (cur && r.rect.left - cur.rect.right <= gapMax) {
        cur.runs.push(r);
        cur.rect.right = Math.max(cur.rect.right, r.rect.right);
        cur.rect.top = Math.max(cur.rect.top, r.rect.top);
        cur.rect.bottom = Math.min(cur.rect.bottom, r.rect.bottom);
        cur.fs = Math.max(cur.fs, fs);
      } else {
        cur = { runs: [r], fs, rect: { left: r.rect.left, right: r.rect.right, top: r.rect.top, bottom: r.rect.bottom } };
        lines.push(cur);
      }
    }
  }

  // (3) Gắn run rỗng vào dòng chứa nó (để khi sửa xoá sạch, không sót).
  for (const d of degenerate) {
    const line = lines.find(
      (l) =>
        d.rect.bottom >= l.rect.bottom - 3 &&
        d.rect.bottom <= l.rect.top + 3 &&
        d.rect.left >= l.rect.left - 6 &&
        d.rect.left <= l.rect.right + 6
    );
    if (line) line.runs.push(d);
  }
  for (const l of lines) l.runs.sort((a, b) => a.rect.left - b.rect.left);
  return lines;
}

// Run "marker" đầu dòng (bullet/dấu gạch danh sách): Word/LibreOffice xuất
// bullet bằng font Symbol/Wingdings với mã PUA (U+F0B7…) — DOM không render
// được (hiện ô vuông □) và Foxit cũng KHÔNG cho sửa bullet như chữ thường.
// Nhận diện để LOẠI khỏi ô sửa + commit (bullet giữ nguyên trên trang).
const BULLET_CHARS = new Set([..."•◦▪▫‣·∙●○■□◆♦►▶➢➤§–—"]);
function isMarkerRun(run, lineRuns) {
  const t = (run.text || "").trim();
  if (!t || [...t].length > 2) return false;
  // Phải là run có chữ TRÁI NHẤT của dòng.
  const firstReal = lineRuns.find((r) => (r.text || "").trim());
  if (firstReal !== run) return false;
  const chars = [...t];
  const puaOrBullet = chars.every((ch) => {
    const c = ch.codePointAt(0);
    return (c >= 0xe000 && c <= 0xf8ff) || BULLET_CHARS.has(ch);
  });
  if (puaOrBullet) return true;
  if (/symbol|wingding|dingbat|marlett|webding/i.test(run.fontFamily || "")) return true;
  // Bullet ASCII mơ hồ ("-", "*", "o"): chỉ nhận khi có KHOẢNG HỞ rõ với chữ sau.
  if (chars.length === 1 && "-*o".includes(t)) {
    const next = lineRuns.find((r) => r !== run && (r.text || "").trim());
    if (next) {
      const gap = next.rect.left - run.rect.right;
      return gap > (run.fontSize || 12) * 0.4;
    }
  }
  return false;
}

// Bỏ marker khỏi 1 dòng cluster: runs còn lại + rect/fs tính lại từ phần chữ
// thật (để ô sửa, thụt lề, so-format không dính bbox của bullet).
function stripLineMarkers(line) {
  const marker = line.runs.find((r) => isMarkerRun(r, line.runs));
  if (!marker) return line;
  const runs = line.runs.filter((r) => r !== marker);
  const real = runs.filter((r) => (r.text || "").trim() && r.rect.top - r.rect.bottom > 0.5);
  if (!real.length) return { runs, fs: line.fs, rect: { ...line.rect } };
  return {
    runs,
    fs: real.reduce((m, r) => Math.max(m, r.fontSize || 12), 0) || line.fs,
    rect: {
      left: Math.min(...real.map((r) => r.rect.left)),
      right: Math.max(...real.map((r) => r.rect.right)),
      top: Math.max(...real.map((r) => r.rect.top)),
      bottom: Math.min(...real.map((r) => r.rect.bottom)),
    },
  };
}

// Khoá style của 1 run (gom span trong ô sửa + so trùng style).
function styleKeyOf(r) {
  return [
    (r.fontFamily || "").toLowerCase(),
    !!r.fontBold,
    !!r.fontItalic,
    Math.round(Math.abs(r.fontSize || 12) * 10),
    (r.color || [0, 0, 0]).slice(0, 3).join(","),
  ].join("|");
}

// Nhóm các run LIỀN KỀ cùng style của 1 dòng thành đoạn văn bản (giữ logic
// chèn khoảng trắng theo khoảng hở như composeLineText) — để dòng lẫn chữ
// thường + đậm hiện đúng từng phần trong ô sửa.
function styleGroupsOfLine(runs) {
  const groups = [];
  let prev = null;
  for (const r of runs) {
    const t = r.text || "";
    if (!t.trim()) continue;
    let sep = "";
    if (prev && groups.length) {
      const gap = r.rect.left - prev.rect.right;
      const em = Math.abs(r.fontSize || 12) * 0.28;
      const prevText = groups[groups.length - 1].text;
      if (gap > em && !prevText.endsWith(" ") && !t.startsWith(" ")) sep = " ";
    }
    const key = styleKeyOf(r);
    const last = groups[groups.length - 1];
    if (last && last.key === key) {
      last.text += sep + t;
      last.right = Math.max(last.right, r.rect.right);
    } else {
      if (last && sep) last.text += " ";
      // left/right: quãng chiếm chỗ THẬT của nhóm trên trang (pt) — dùng bù
      // bề rộng khi ô sửa phải thay font (metrics khác font gốc).
      groups.push({ key, rep: r, text: t, left: r.rect.left, right: r.rect.right });
    }
    prev = r;
  }
  return groups;
}

// Format đại diện của 1 dòng (từ run có chữ đầu tiên) — để so "cùng đoạn".
function lineFormat(l) {
  const rep = l.runs.find((r) => (r.text || "").trim()) || l.runs[0];
  if (!rep) return null;
  return {
    fam: (rep.fontFamily || "").toLowerCase(),
    bold: !!rep.fontBold,
    italic: !!rep.fontItalic,
    color: (rep.color || [0, 0, 0]).slice(0, 3).join(","),
  };
}

// Gom ĐOẠN VĂN quanh run `o` — CHUẨN FOXIT: mỗi đoạn là 1 khối riêng, chỉ gom
// các dòng kề nhau CÙNG FORMAT (font + đậm/nghiêng + màu, cỡ chênh ≤1.25× —
// tiêu đề 22.5/20pt vẫn 1 đoạn nhưng tiêu đề ≠ thân bài ≠ dòng code), khoảng
// hở ≤1.3× chiều cao dòng, giao ngang ≥30%, nhịp dòng đều ±35%. Bullet đầu
// dòng bị loại khỏi khối (giữ nguyên trên trang). Trả mảng dòng trên→dưới.
function paragraphLines(o) {
  const raw = clusterTextLines(state.editObjects);
  const rawMine = raw.find((l) => l.runs.some((r) => r.index === o.index));
  if (!rawMine) return [ { runs: [o], fs: o.fontSize || 12, rect: { ...o.rect } } ];

  const pairs = raw
    .map((l) => ({ raw: l, s: stripLineMarkers(l) }))
    .filter((p) => p.s.runs.some((r) => (r.text || "").trim()));
  const minePair = pairs.find((p) => p.raw === rawMine);
  if (!minePair) return [rawMine]; // dòng chỉ có mỗi bullet (hiếm) → sửa mình nó
  const all = pairs.map((p) => p.s);
  const mine = minePair.s;

  const hOf = (l) => Math.max(1, l.rect.top - l.rect.bottom);
  const overlaps = (a, b) =>
    Math.min(a.rect.right, b.rect.right) - Math.max(a.rect.left, b.rect.left) >
    0.3 * Math.min(a.rect.right - a.rect.left, b.rect.right - b.rect.left);
  const sizeOk = (a, b) => {
    const r = a.fs / b.fs;
    return r <= 1.25 && r >= 1 / 1.25;
  };
  const myFmt = lineFormat(mine);
  const fmtOk = (l) => {
    const f = lineFormat(l);
    return (
      f && myFmt && f.fam === myFmt.fam && f.bold === myFmt.bold &&
      f.italic === myFmt.italic && f.color === myFmt.color
    );
  };

  const sorted = all.slice().sort((a, b) => b.rect.bottom - a.rect.bottom); // trên→dưới
  const iMine = sorted.indexOf(mine);
  const block = [mine];
  let advance = null;
  // Mở rộng XUỐNG rồi LÊN, khoá nhịp khoảng cách dòng ±35% sau lần đầu.
  const tryDir = (step) => {
    let edge = mine;
    for (let i = iMine + step; i >= 0 && i < sorted.length; i += step) {
      const cand = sorted[i];
      const gap = step > 0 ? edge.rect.bottom - cand.rect.top : cand.rect.bottom - edge.rect.top;
      const maxGap = 1.3 * Math.max(hOf(edge), hOf(cand));
      if (gap < -3 || gap > maxGap) break;
      if (!overlaps(edge, cand) || !sizeOk(edge, cand) || !fmtOk(cand)) break;
      const adv = Math.abs(edge.rect.bottom - cand.rect.bottom);
      if (advance && (adv < advance * 0.65 || adv > advance * 1.35)) break;
      if (advance == null) advance = adv;
      if (step > 0) block.push(cand);
      else block.unshift(cand);
      edge = cand;
    }
  };
  tryDir(+1);
  tryDir(-1);
  return block.map((l) => l); // mỗi phần tử: {runs, fs, rect}
}

// Double-click vào chữ: LUÔN mở ô sửa CẢ ĐOẠN (kể cả đoạn 1 dòng) — một
// đường code duy nhất, giữ nguyên cấu trúc xuống dòng, commit qua reflow.
// `ev` (nếu có) = sự kiện chuột để đặt con trỏ đúng chỗ vừa đúp.
function startTextEdit(o, ev) {
  startBlockTextEdit(o, paragraphLines(o), ev);
}

// Sửa cả đoạn WYSIWYG (chuẩn Foxit Edit Text): contenteditable phủ kín khối,
// MỖI DÒNG GỐC = 1 div giữ ĐÚNG font/cỡ/màu/đậm-nghiêng CỦA DÒNG ĐÓ (tiêu đề
// 22.5/20pt hiện đúng 2 cỡ), khối căn giữa hiện căn giữa — chữ trong ô nằm
// TRÙNG vị trí chữ gốc, không xê dịch. Enter = xuống dòng; click trong ô =
// di chuyển con trỏ; commit → engine reflow (xoá sạch run cũ, giữ font gốc,
// giữ cỡ từng dòng, giữ căn giữa).
function startBlockTextEdit(o, lines, ev) {
  const ov = $("editOverlay");
  const existing = ov.querySelector(".edit-inline");
  if (existing) existing.remove();

  const s = state.editScale;
  const p = state.pages[state.editPage];
  const allRuns = lines.flatMap((l) => l.runs);
  const union = {
    left: Math.min(...lines.map((l) => l.rect.left)),
    right: Math.max(...lines.map((l) => l.rect.right)),
    bottom: Math.min(...lines.map((l) => l.rect.bottom)),
    top: Math.max(...lines.map((l) => l.rect.top)),
  };
  const bw = union.right - union.left;
  const bc = (union.left + union.right) / 2;

  // Căn giữa? — cùng tiêu chí với engine: tâm mọi dòng ≈ tâm khối và có ít
  // nhất 1 dòng thụt vào so với lề trái.
  const tol = Math.max(2, bw * 0.02);
  const centered =
    lines.every((l) => Math.abs((l.rect.left + l.rect.right) / 2 - bc) <= tol) &&
    lines.some((l) => l.rect.left - union.left > tol);

  const original = lines.map((l) => composeLineText(l.runs)).join("\n");

  const ce = document.createElement("div");
  ce.className = "edit-inline edit-inline-wys";
  ce.contentEditable = "plaintext-only";
  ce.spellcheck = false;

  // Khung: khối căn giữa nở đều 2 phía (tâm giữ nguyên → chữ không xê dịch);
  // khối thường giữ mép trái, nở sang phải — khớp giới hạn nở 35% của engine.
  // Giới hạn nở = mép hộp trang (PDF chưa xoay; trang crop có gốc ≠ 0).
  // Ô sửa WYSIWYG giả định chữ nằm ngang: trang crop đặt đúng chỗ; trang xoay
  // 90/180/270 ô chỉ neo tại góc (left, top) PDF của khối, không xoay theo trang.
  const pgBox = pageGeom(p);
  const boxL = pgBox.L, boxR = pgBox.L + pgBox.BW;
  let leftPt;
  let widthPt;
  if (centered) {
    const grow = Math.min(bw * 0.175, bc - boxL - 8 - bw / 2, boxR - 8 - bc - bw / 2);
    const g = Math.max(0, grow);
    leftPt = union.left - g;
    widthPt = bw + 2 * g;
  } else {
    leftPt = union.left;
    widthPt = Math.min(bw * 1.35, boxR - union.left - 8);
  }
  // Advance TỪNG DÒNG = khoảng cách baseline dòng này → dòng dưới (xấp xỉ
  // bằng hiệu mép DƯỚI 2 bbox — bbox PDF ôm sát glyph nên bottom bám baseline).
  // KHÔNG dùng khoảng hở giữa 2 bbox (bottom trên − top dưới ≈ 0/âm) — chính
  // là bug làm các dòng dồn cục 8px.
  const perLineAdvances = [];
  for (let i = 0; i < lines.length; i++) {
    let advPt;
    if (i < lines.length - 1) {
      advPt = lines[i].rect.bottom - lines[i + 1].rect.bottom;
    }
    if (!(advPt > 0)) advPt = (lines[i].fs || 12) * 1.25;
    perLineAdvances.push(Math.max(8, advPt * s));
  }
  const totalHeightPx = perLineAdvances.reduce((a, b) => a + b, 0);
  // Bù lệch dọc: line-box của trình duyệt căn giữa glyph trong line-height,
  // còn bbox PDF ôm sát glyph → đẩy khung lên (line-height − cỡ chữ)/2 cho trùng.
  const fs0 = (lines[0].fs || o.fontSize || 12) * s;
  const anchor = pdfToView(p, leftPt, union.top);
  const topPx = Math.max(0, anchor.y * s - Math.max(0, (perLineAdvances[0] - fs0) / 2));

  Object.assign(ce.style, {
    left: anchor.x * s + "px",
    top: topPx + "px",
    width: widthPt * s + "px",
    minHeight: totalHeightPx + 4 + "px",
    textAlign: centered ? "center" : "left",
  });

  for (let i = 0; i < lines.length; i++) {
    const l = lines[i];
    const rep = l.runs.find((r) => (r.text || "").trim()) || l.runs[0] || o;
    const div = document.createElement("div");
    div.className = "edit-line";
    const divFs = Math.max(6, (l.fs || 12) * s);
    div.style.fontSize = divFs + "px";
    div.style.lineHeight = perLineAdvances[i] + "px";
    div.style.fontFamily = editFontStack(rep, rep.fontFamily || o.fontFamily);
    div.style.fontWeight = (rep.fontBold != null ? rep.fontBold : o.fontBold) ? "bold" : "normal";
    div.style.fontStyle = (rep.fontItalic != null ? rep.fontItalic : o.fontItalic) ? "italic" : "normal";
    if (rep.color || o.color) div.style.color = rgbCss(rep.color || o.color);
    // MỖI NHÓM STYLE = 1 span riêng: dòng lẫn chữ thường + đậm/mono hiện
    // đúng từng phần; dataset.styleRun = run mang style (commit giữ style).
    const groups = styleGroupsOfLine(l.runs);
    if (!groups.length) {
      div.innerHTML = "<br>";
    } else {
      for (const g of groups) {
        const span = document.createElement("span");
        span.textContent = g.text;
        span.dataset.styleRun = String(g.rep.index);
        // Bề rộng nhóm trên trang (pt) — pass bù metrics trong fitEditLinesToPdf.
        if (g.right > g.left) span.dataset.pdfw = String(g.right - g.left);
        span.style.fontFamily = editFontStack(g.rep, g.rep.fontFamily || o.fontFamily);
        span.style.fontWeight = g.rep.fontBold ? "bold" : "normal";
        span.style.fontStyle = g.rep.fontItalic ? "italic" : "normal";
        span.style.fontSize = Math.max(6, Math.abs(g.rep.fontSize || l.fs || 12) * s) + "px";
        if (g.rep.color) span.style.color = rgbCss(g.rep.color);
        div.appendChild(span);
      }
    }
    // Giữ thụt lề từng dòng so với mép khối (dòng đầu đoạn thụt vào…).
    if (!centered) {
      const indent = (l.rect.left - leftPt) * s;
      if (indent > 0.5) div.style.textIndent = indent + "px";
    }
    ce.appendChild(div);
  }
  // Ẩn khung dòng overlay của các run đang sửa — nền ô trong suốt nên khung
  // này lộ qua gây nhiễu; khôi phục khi đóng ô.
  ov.querySelectorAll(".edit-box.kind-text").forEach((b) => {
    const rIdxs = JSON.parse(b.dataset.runs || "[]");
    if (rIdxs.some((i) => allRuns.some((r) => r.index === i))) b.style.display = "none";
  });
  ov.appendChild(ce);
  // WebView không hỗ trợ plaintext-only (hiếm) → contenteditable thường.
  if (!ce.isContentEditable) ce.contentEditable = "true";
  // ĐO chữ vừa render rồi HIỆU CHỈNH cỡ/vị trí từng dòng cho TRÙNG bbox gốc —
  // phải chạy TRƯỚC focus/đặt con trỏ để caretRangeFromPoint trúng layout cuối.
  fitEditLinesToPdf(ce, lines, s, p);
  ce.focus();

  // NỀN TRONG SUỐT chuẩn Foxit: render nền trang ĐÃ ẨN các run đang sửa (áp
  // Delete ra file tạm chỉ để lấy ảnh — commit vẫn tính trên editBase gốc).
  // Trong lúc chờ render giữ nền trắng che chữ cũ, xong mới chuyển trong suốt
  // → thấy nguyên dải màu nền/bullet/kẻ bảng dưới ô sửa.
  const img = $("editImg");
  const prevSrc = img.src;
  let bgSwapped = false;
  (async () => {
    try {
      const tmp = await invoke("edit_apply_to_temp", {
        input: state.editBase,
        page: state.editPage,
        ops: allRuns.map((r) => ({ op: "delete", index: r.index })),
        password: null,
      });
      state.editTemps.push(tmp);
      const url = await invoke("render_page", {
        path: tmp, page: state.editPage, width: editStageWidth(state.pages[state.editPage]),
      });
      if (ce.isConnected) {
        img.src = url;
        bgSwapped = true;
        ce.style.background = "transparent";
      }
    } catch (_) { /* không render được thì giữ nền trắng như cũ */ }
  })();

  // Đặt con trỏ đúng chỗ vừa đúp (như Foxit); không có toạ độ → đầu đoạn.
  let placed = false;
  if (ev && document.caretRangeFromPoint) {
    const r = document.caretRangeFromPoint(ev.clientX, ev.clientY);
    if (r && ce.contains(r.startContainer)) {
      const sel = window.getSelection();
      sel.removeAllRanges();
      sel.addRange(r);
      placed = true;
    }
  }
  if (!placed) {
    const sel = window.getSelection();
    const r = document.createRange();
    r.setStart(ce, 0);
    r.collapse(true);
    sel.removeAllRanges();
    sel.addRange(r);
  }
  ce.scrollIntoView({ block: "center", behavior: "instant" });
  // Trong ô sửa luôn cho phép B/I trên phần bôi đen (chuẩn Word).
  $("edBold").disabled = false;
  $("edItalic").disabled = false;
  $("editHint").textContent =
    t("edit.hintParagraph");

  // Đọc nội dung theo DÒNG từ contenteditable (div/br → \n).
  const readText = () => {
    let t = ce.innerText != null ? ce.innerText : ce.textContent;
    t = t.replace(/\u00a0/g, " ").replace(/\n+$/, "");
    return t;
  };

  // \u0110\u1ecdc theo \u0110O\u1ea0N STYLE: m\u1ed7i d\u00f2ng = [{text, style: index run mang style}].
  // Text node tr\u1ea7n (g\u00f5 \u1edf m\u00e9p d\u00f2ng) m\u01b0\u1ee3n style c\u1ee7a span k\u1ec1 b\u00ean.
  const readRich = () => {
    const lines = [];
    for (const div of ce.querySelectorAll(".edit-line")) {
      const segs = [];
      for (const node of div.childNodes) {
        const txt = (node.textContent || "").replace(/\u00a0/g, " ");
        if (!txt || node.nodeName === "BR") continue;
        let si = null;
        let bold = null;
        let italic = null;
        if (node.nodeType === 1 && node.dataset && node.dataset.styleRun) {
          si = Number(node.dataset.styleRun);
          // Override B/I ng\u01b0\u1eddi d\u00f9ng \u0111\u1eb7t cho ri\u00eang \u0111o\u1ea1n (b\u00f4i \u0111en \u2192 B/I).
          if (node.dataset.boldOverride != null) bold = node.dataset.boldOverride === "1";
          if (node.dataset.italicOverride != null) italic = node.dataset.italicOverride === "1";
        } else {
          const pick = (sib) =>
            sib && sib.nodeType === 1 && sib.dataset && sib.dataset.styleRun
              ? Number(sib.dataset.styleRun)
              : null;
          const p = pick(node.previousSibling);
          si = p != null ? p : pick(node.nextSibling);
        }
        const last = segs[segs.length - 1];
        if (last && last.style === si && last.bold === bold && last.italic === italic) {
          last.text += txt;
        } else {
          segs.push({ text: txt, style: si, bold, italic });
        }
      }
      const known = segs.find((g) => g.style != null);
      for (const g of segs) {
        if (g.style == null) g.style = known ? known.style : allRuns[0].index;
      }
      lines.push(segs);
    }
    return lines;
  };

  let done = false;
  const commit = (save) => {
    if (done) return;
    done = true;
    const text = readText();
    const rich = readRich();
    ce.remove();
    ov.querySelectorAll(".edit-box").forEach((b) => { b.style.display = ""; });
    // "Có thay đổi" gồm cả đổi FORMAT thuần (bôi đen → B/I, chữ giữ nguyên).
    const hasOverride = rich.some((line) => line.some((g) => g.bold != null || g.italic != null));
    const changed = save && text.trim() && (text !== original || hasOverride);
    // LUÔN trả lại ảnh trang gốc ngay (đang hiện bản ẩn run sửa): trong lúc
    // engine áp thay đổi (file phức tạp mất vài giây) người dùng thấy chữ CŨ
    // thay vì khoảng trống — hết cảm giác "chữ biến mất".
    if (bgSwapped) img.src = prevSrc;
    if (changed) {
      $("editHint").textContent = t("edit.applying");
      // Khối có TỪ 2 STYLE trở lên (thường + đậm/mono...) → gửi kèm đoạn
      // style để engine giữ đúng font/màu từng phần; 1 style → đường cũ
      // (ưu tiên dùng lại chính font object gốc).
      const styleCount = new Set(
        rich.flatMap((line) => line.map((g) => styleKeyOf(state.editObjects.find((x) => x.index === g.style) || {})))
      ).size;
      // Có override B/I từng đoạn → bắt buộc đi đường rich dù khối 1 style.
      stageEditOp({
        op: "reflowText",
        indices: allRuns.map((r) => r.index),
        text,
        richLines: styleCount > 1 || hasOverride ? rich : null,
      });
    } else {
      $("editHint").textContent = "";
    }
  };
  ce.addEventListener("keydown", (e) => {
    if (e.key === "Escape") { e.preventDefault(); commit(false); }
    else if (e.key === "Enter" && e.ctrlKey) { e.preventDefault(); commit(true); }
    e.stopPropagation();
  });
  // Dán luôn ở dạng chữ thuần (khi rơi về contenteditable thường).
  ce.addEventListener("paste", (e) => {
    if (ce.contentEditable === "plaintext-only") return;
    e.preventDefault();
    const t = (e.clipboardData || window.clipboardData).getData("text/plain");
    document.execCommand("insertText", false, t);
  });
  // Click/chọn chữ TRONG ô sửa không được lan xuống overlay (gây thoát edit).
  ce.addEventListener("mousedown", (e) => e.stopPropagation());
  ce.addEventListener("click", (e) => e.stopPropagation());
  ce.addEventListener("dblclick", (e) => e.stopPropagation());
  ce.addEventListener("blur", () => commit(true));
}

// ĐO chữ đã render trong ô sửa rồi HIỆU CHỈNH cho trùng khít chữ gốc — vòng
// đo-bù nên đúng với MỌI loại file, không phụ thuộc engine trả cỡ chuẩn hay
// công thức line-height của trình duyệt:
// (1) CỠ CHỮ: chiều cao MỰC của đúng chuỗi đó (canvas actualBoundingBox) phải
//     bằng chiều cao bbox dòng trong PDF (cùng là ink-bbox, gồm cả dấu tiếng
//     Việt) — engine trả cỡ lệch (matrix scale lạ) hay font thay thế lệch
//     metric đều tự sửa; lệch <12% coi như khác biệt metric, giữ nguyên.
// (2) VỊ TRÍ: quy cả 2 phía về MÉP MỰC TRÊN của dòng (DOM: đỉnh em-box của
//     Range + (fontAscent − inkAscent); PDF: rect.top) rồi bù margin-top /
//     text-indent từng dòng. Dòng đầu bù vào chính khung (giữ nền trắng che
//     kín chữ cũ), các dòng sau bù margin (đo tuần tự nên tự cộng dồn đúng).
function fitEditLinesToPdf(ce, lines, s, page) {
  const img = $("editImg");
  if (!img) return;
  const canvas = (fitEditLinesToPdf._c = fitEditLinesToPdf._c || document.createElement("canvas"));
  const ctx = canvas.getContext("2d");
  const divs = Array.from(ce.children);
  const centered = ce.style.textAlign === "center";

  const fontOf = (div, fsOverride) => {
    const fs = parseFloat(div.style.fontSize) || 12;
    const style = div.style.fontStyle === "italic" ? "italic " : "";
    const weight = div.style.fontWeight === "bold" ? "bold " : "";
    return { fs, css: `${style}${weight}${fsOverride || fs}px ${div.style.fontFamily || "sans-serif"}` };
  };

  // (1) Cỡ chữ theo chiều cao mực thật. Đo ở cỡ THAM CHIẾU lớn (100px) rồi
  // suy tuyến tính — đo trực tiếp ở cỡ nhỏ bị hinting làm tròn lệch tới ~5%.
  const REF = 100;
  for (let i = 0; i < divs.length && i < lines.length; i++) {
    const text = (divs[i].textContent || "").trim();
    if (!text) continue;
    const f = fontOf(divs[i], REF);
    ctx.font = f.css;
    const m = ctx.measureText(text);
    const inkPerPx = ((m.actualBoundingBoxAscent || 0) + (m.actualBoundingBoxDescent || 0)) / REF;
    const targetPx = (lines[i].rect.top - lines[i].rect.bottom) * s;
    if (inkPerPx > 0.01 && targetPx > 1) {
      const wantFs = targetPx / inkPerPx;
      const ratio = wantFs / f.fs;
      if (ratio < 0.88 || ratio > 1.12) {
        const k = Math.max(0.3, Math.min(3, ratio));
        divs[i].style.fontSize = f.fs * k + "px";
        // Dòng nhiều style: span có cỡ px riêng → scale theo cùng hệ số.
        divs[i].querySelectorAll("span[data-style-run]").forEach((sp) => {
          const cur = parseFloat(sp.style.fontSize) || f.fs;
          sp.style.fontSize = cur * k + "px";
        });
      }
    }
  }

  // (1b) BỀ RỘNG từng nhóm style — kiểu Adobe Sans MM: khi font trong ô sửa
  // không phải font gốc (thay bằng Noto đóng gói…), bề rộng chữ lệch so với
  // trang → bù bằng letter-spacing để mỗi nhóm chiếm ĐÚNG quãng gốc (chữ nằm
  // trùng chữ, con trỏ đặt đúng chỗ). Font nhúng đúng thì lệch <2%, bỏ qua.
  ce.querySelectorAll("span[data-style-run][data-pdfw]").forEach((sp) => {
    const text = sp.textContent || "";
    if (text.trim().length < 2) return;
    const target = parseFloat(sp.dataset.pdfw) * s;
    if (!(target > 4)) return;
    const range = document.createRange();
    range.selectNodeContents(sp);
    const actual = range.getBoundingClientRect().width;
    if (!(actual > 1)) return;
    const diff = target - actual;
    if (Math.abs(diff) / target <= 0.02) return;
    const fs = parseFloat(sp.style.fontSize) || 12;
    const perChar = diff / text.length;
    // Kẹp ±18% cỡ chữ — lệch quá mức là dữ liệu bất thường, đừng phá layout.
    const ls = Math.max(-0.18 * fs, Math.min(0.18 * fs, perChar));
    if (Math.abs(ls) > 0.05) sp.style.letterSpacing = ls.toFixed(2) + "px";
  });

  // (2) Vị trí từng dòng (đo lại sau khi đã chỉnh cỡ). Trang xoay 90/180/270:
  // ô sửa không xoay theo chữ gốc → bỏ bước căn trùng từng dòng.
  if (pageGeom(page).rot !== 0) return;
  const imgR = img.getBoundingClientRect();
  for (let i = 0; i < divs.length && i < lines.length; i++) {
    const r = firstTextRect(divs[i]);
    if (!r) continue;
    const text = (divs[i].textContent || "").trim();
    const f = fontOf(divs[i]);
    ctx.font = f.css;
    const m = ctx.measureText(text);
    const fontAscent = m.fontBoundingBoxAscent || f.fs * 0.8;
    const inkAscent = m.actualBoundingBoxAscent || fontAscent;
    const curInkTop = r.top + (fontAscent - inkAscent);
    const lv = pdfToView(page, lines[i].rect.left, lines[i].rect.top);
    const dy = imgR.top + lv.y * s - curInkTop;
    if (Math.abs(dy) > 0.5) {
      if (i === 0) ce.style.top = parseFloat(ce.style.top) + dy + "px";
      else divs[i].style.marginTop = (parseFloat(divs[i].style.marginTop) || 0) + dy + "px";
    }
    // Ngang: khối căn trái bù qua ce.left (dòng đầu) / text-indent (dòng sau);
    // khối căn giữa bù mọi dòng qua text-indent (indent cộng thêm vào offset
    // căn giữa nên vẫn dịch được từng dòng mà không phá cơ chế center).
    const dx = imgR.left + lv.x * s - r.left;
    if (Math.abs(dx) > 0.5) {
      if (!centered && i === 0) ce.style.left = parseFloat(ce.style.left) + dx + "px";
      else divs[i].style.textIndent = (parseFloat(divs[i].style.textIndent) || 0) + dx + "px";
    }
  }
}

// Bbox render thật của text trong div — đo bằng Range (chỉ tính chữ, không
// tính line-box nên không dính line-height); null nếu dòng rỗng. Text có
// thể nằm trong SPAN (dòng nhiều style) → tìm text node đầu tiên theo sâu.
function firstTextRect(div) {
  const walker = document.createTreeWalker(div, NodeFilter.SHOW_TEXT);
  let tn = walker.nextNode();
  while (tn && !(tn.textContent || "").trim()) tn = walker.nextNode();
  if (!tn) return null;
  const range = document.createRange();
  range.selectNodeContents(tn);
  const rects = range.getClientRects();
  return rects.length ? rects[0] : null;
}

// ---- Format TỪNG CHỮ trong ô sửa (bôi đen → B/I, chuẩn Word/Foxit) ----
// Tách span[data-style-run] theo vùng chọn; phần được chọn thành span riêng
// mang override (data-bold-override / data-italic-override) — commit gửi
// override từng đoạn để engine lấy font BIẾN THỂ thật (không giả lập đậm).
function toggleInlineFormat(prop) {
  const ce = $("editOverlay").querySelector(".edit-inline");
  if (!ce) return false;
  const sel = window.getSelection();
  if (!sel.rangeCount || sel.isCollapsed) return false;
  const range = sel.getRangeAt(0);
  if (!ce.contains(range.commonAncestorContainer)) return false;
  const walker = document.createTreeWalker(ce, NodeFilter.SHOW_TEXT);
  const parts = [];
  let n;
  while ((n = walker.nextNode())) {
    if (!range.intersectsNode(n)) continue;
    const start = n === range.startContainer ? range.startOffset : 0;
    const end = n === range.endContainer ? range.endOffset : (n.textContent || "").length;
    if (end > start) parts.push({ node: n, start, end });
  }
  const spanOf = (node) =>
    node.parentElement && node.parentElement.closest("span[data-style-run]");
  const targets = parts.filter((p) => spanOf(p.node));
  if (!targets.length) return false;
  const isOn = (sp) =>
    prop === "bold"
      ? sp.style.fontWeight === "bold" || parseInt(sp.style.fontWeight, 10) >= 600
      : sp.style.fontStyle === "italic";
  // Chuẩn Word: tất cả phần chọn đã ở trạng thái đó → tắt; còn lại → bật.
  const turnOn = !targets.every((p) => isOn(spanOf(p.node)));
  for (const p of targets) {
    const sp = spanOf(p.node);
    const whole =
      p.start === 0 && p.end === (p.node.textContent || "").length && sp.childNodes.length === 1;
    if (whole) {
      applyInlineOverride(sp, prop, turnOn);
      continue;
    }
    // Tách text node thành [trước][chọn][sau], mỗi phần bọc span cùng gốc.
    let mid = p.node;
    if (p.start > 0) mid = mid.splitText(p.start);
    if (p.end - p.start < (mid.textContent || "").length) mid.splitText(p.end - p.start);
    const frag = document.createDocumentFragment();
    for (const child of [...sp.childNodes]) {
      const piece = sp.cloneNode(false);
      delete piece.dataset.pdfw; // đã tách — bề rộng gốc không còn ứng với đoạn
      piece.textContent = child.textContent;
      if (child === mid) applyInlineOverride(piece, prop, turnOn);
      frag.appendChild(piece);
    }
    sp.replaceWith(frag);
  }
  sel.removeAllRanges(); // DOM đã đổi — bỏ vùng chọn, giữ focus trong ô
  ce.focus();
  $("editHint").textContent = turnOn
    ? t(prop === "bold" ? "edit.boldOn" : "edit.italicOn")
    : t(prop === "bold" ? "edit.boldOff" : "edit.italicOff");
  return true;
}

function applyInlineOverride(sp, prop, on) {
  if (prop === "bold") {
    sp.style.fontWeight = on ? "bold" : "normal";
    sp.dataset.boldOverride = on ? "1" : "0";
  } else {
    sp.style.fontStyle = on ? "italic" : "normal";
    sp.dataset.italicOverride = on ? "1" : "0";
  }
}

// Đổi thuộc tính chữ cho CẢ DÒNG đang chọn: setText từng run (giữ nội dung
// từng run), `part` chỉ chứa field muốn đổi — field khác null = GIỮ NGUYÊN.
function applyTextPropToSelected(part) {
  const runs = state.editSelRuns
    .map((i) => state.editObjects.find((x) => x.index === i))
    .filter((x) => x && x.kind === "text");
  if (!runs.length) return;
  // Đổi thuộc tính tại chỗ cho run TRONG form chưa hỗ trợ (engine chỉ phẫu
  // thuật được sửa/xoá nội dung) — đúp chuột để sửa cả đoạn thì được.
  if (runs.some((r) => r.nested)) {
    $("editHint").textContent =
      t("edit.nestedNoStyle");
    return;
  }
  stageEditOps(
    runs.map((r) => ({
      op: "setText",
      index: r.index,
      text: r.text || "",
      fontSize: null,
      color: null,
      fontFamily: null,
      bold: null,
      italic: null,
      ...part,
    }))
  );
}

function deleteSelectedEditObject() {
  if (!state.editSelRuns.length) return;
  stageEditOps(state.editSelRuns.map((i) => ({ op: "delete", index: i })));
}

// Click lên trang khi đang "armed" để đặt chữ/ảnh mới.
function onEditStageClick(e) {
  // Click vào ô sửa đang mở (di chuyển con trỏ) — không được đụng overlay.
  if (e.target.closest && e.target.closest(".edit-inline")) return;
  if (!state.editArm) { selectEditObject(-1); state.editSel = null; buildEditOverlay(); return; }
  const img = $("editImg");
  const r = img.getBoundingClientRect();
  const cssX = e.clientX - r.left;
  const cssY = e.clientY - r.top;
  const p = state.pages[state.editPage];
  const u = viewToPdf(p, cssX / state.editScale, cssY / state.editScale);
  const pdfX = u.ux;
  const pdfY = u.uy;
  if (state.editArm === "text") {
    state.editArm = null;
    $("edAddText").classList.remove("armed");
    promptAddText(pdfX, pdfY);
  } else if (state.editArm === "image") {
    const path = state.editPendingImage;
    state.editArm = null;
    state.editPendingImage = null;
    $("edAddImage").classList.remove("armed");
    if (path) {
      // Khung mặc định 150×112pt (4:3) — người dùng kéo handle để chỉnh lại.
      // addImageDisplay: (x,y) là điểm toạ độ-trang của GÓC TRÊN-TRÁI khi hiển thị (đúng thứ
      // viewToPdf trả về) — engine tự xoay theo /Rotate. "addImage" cũ trừ 112 trong không
      // gian trang nên sai chỗ/chiều trên trang xoay.
      stageEditOp({ op: "addImageDisplay", x: pdfX, y: pdfY, widthPt: 150, heightPt: 112, imagePath: path });
    }
  }
  $("editOverlay").classList.remove("armed");
}

function promptAddText(pdfX, pdfY) {
  const ov = $("editOverlay");
  const inp = document.createElement("input");
  inp.className = "edit-inline";
  inp.placeholder = t("edit.typeText");
  const s = state.editScale;
  const p = state.pages[state.editPage];
  const family = $("edFontFamily").value || null; // null = font mặc định
  const size = Number($("edFontSize").value) || 16;
  const v = pdfToView(p, pdfX, pdfY);
  inp.style.left = v.x * s + "px";
  inp.style.top = v.y * s + "px";
  inp.style.minWidth = "120px";
  inp.style.fontSize = Math.max(10, size * s) + "px";
  inp.style.fontFamily = cssFontStack(family);
  inp.style.color = rgbCss(state.editColor);
  if (window.editx) {
    inp.style.fontWeight = editx.addTextStyle.bold ? "700" : "400";
    inp.style.fontStyle = editx.addTextStyle.italic ? "italic" : "normal";
  }
  ov.appendChild(inp);
  inp.focus();
  let done = false;
  const commit = (save) => {
    if (done) return; done = true;
    const text = inp.value;
    inp.remove();
    if (save && text.trim()) {
      stageEditOp({
        op: "addText", x: pdfX, y: pdfY, text,
        fontSize: size, color: [state.editColor[0], state.editColor[1], state.editColor[2], 255],
        fontFamily: family,
        bold: window.editx ? editx.addTextStyle.bold : null,
        italic: window.editx ? editx.addTextStyle.italic : null,
      });
    }
  };
  inp.addEventListener("keydown", (e) => {
    if (e.key === "Enter") { e.preventDefault(); commit(true); }
    else if (e.key === "Escape") { e.preventDefault(); commit(false); }
    e.stopPropagation();
  });
  inp.addEventListener("blur", () => commit(true));
}

// Kéo để di chuyển khung đang chọn (dòng text = kéo CẢ DÒNG) — box đi theo
// con trỏ NGAY (live feedback như Foxit), thả chuột mới commit vào engine.
function onEditBoxMouseDown(e, o, runs) {
  if (state.editArm) return;
  if (e.target.classList.contains("ed-handle")) return;
  const runObjs = runs && runs.length ? runs : [o];
  const runIndices = runObjs.map((r) => (typeof r === "number" ? r : r.index));
  selectEditObject(o.index, runIndices);
  // Run TRONG Form XObject (file Canva...): sửa/xoá text được nhưng chưa hỗ
  // trợ kéo di chuyển/resize — chọn thôi, không bắt đầu drag.
  if (runObjs.some((r) => r && typeof r === "object" && r.nested)) {
    $("editHint").textContent =
      t("edit.nestedNoMove");
    return;
  }
  const box = e.currentTarget;
  // Đang chọn NHIỀU (Shift+click / quét chọn) và bấm vào 1 khung trong nhóm →
  // kéo cả nhóm (editx trả mọi khung + mọi run của nhóm).
  const group = (window.editx && editx.dragGroup(box)) || { boxes: [box], runs: runIndices };
  const startX = e.clientX, startY = e.clientY;
  const pos0 = group.boxes.map((b) => [parseFloat(b.style.left), parseFloat(b.style.top)]);
  let moved = false;
  const onMove = (ev) => {
    const dx = ev.clientX - startX, dy = ev.clientY - startY;
    if (!moved && (Math.abs(dx) > 2 || Math.abs(dy) > 2)) {
      moved = true;
      group.boxes.forEach((b) => b.classList.add("dragging"));
    }
    if (moved) {
      group.boxes.forEach((b, k) => {
        b.style.left = pos0[k][0] + dx + "px";
        b.style.top = pos0[k][1] + dy + "px";
      });
    }
  };
  const onUp = (ev) => {
    window.removeEventListener("mousemove", onMove);
    window.removeEventListener("mouseup", onUp);
    group.boxes.forEach((b) => b.classList.remove("dragging"));
    if (!moved) return;
    // CSS y xuống = PDF y giảm; trang xoay thì trục view ↔ PDF đổi theo /Rotate.
    const { dx, dy } = viewDeltaToPdf(state.pages[state.editPage],
      (ev.clientX - startX) / state.editScale, (ev.clientY - startY) / state.editScale);
    const ops = group.runs.map((i) => ({ op: "transform", index: i, dx, dy, sx: 1, sy: 1 }));
    if (window.editx) editx.stageKeep(ops, dx, dy); else stageEditOps(ops);
  };
  window.addEventListener("mousemove", onMove);
  window.addEventListener("mouseup", onUp);
  e.preventDefault();
}

// Kéo handle góc dưới-phải để resize — khung đổi kích thước live, thả commit.
function onEditResizeMouseDown(e, o) {
  e.stopPropagation();
  e.preventDefault();
  const box = e.target.parentElement;
  const startX = e.clientX, startY = e.clientY;
  const w0 = (o.rect.right - o.rect.left), h0 = (o.rect.top - o.rect.bottom);
  const cssW0 = parseFloat(box.style.width), cssH0 = parseFloat(box.style.height);
  const onMove = (ev) => {
    box.classList.add("dragging");
    box.style.width = Math.max(4, cssW0 + (ev.clientX - startX)) + "px";
    box.style.height = Math.max(4, cssH0 + (ev.clientY - startY)) + "px";
  };
  const onUp = (ev) => {
    window.removeEventListener("mousemove", onMove);
    window.removeEventListener("mouseup", onUp);
    box.classList.remove("dragging");
    const dwPt = (ev.clientX - startX) / state.editScale;
    const dhPt = (ev.clientY - startY) / state.editScale; // kéo xuống = cao hơn (y giảm ở đáy)
    const sx = Math.max(0.1, (w0 + dwPt) / Math.max(1, w0));
    const sy = Math.max(0.1, (h0 + dhPt) / Math.max(1, h0));
    if (Math.abs(sx - 1) > 0.01 || Math.abs(sy - 1) > 0.01) {
      // Engine scale quanh góc DƯỚI-trái; bù dy để neo góc TRÊN-trái đứng yên
      // (khớp handle góc dưới-phải + preview khi kéo, như Foxit).
      stageEditOp({ op: "transform", index: o.index, dx: 0, dy: -(h0 * (sy - 1)), sx, sy });
    } else {
      loadEditPage(); // trả khung về đúng kích thước cũ
    }
  };
  window.addEventListener("mousemove", onMove);
  window.addEventListener("mouseup", onUp);
}

async function armAddImage() {
  const path = await invoke("pick_image");
  if (!path) return;
  state.editPendingImage = path;
  state.editArm = "image";
  $("edAddImage").classList.add("armed");
  $("editOverlay").classList.add("armed");
  $("editHint").textContent = editArmedHint();
}

async function replaceSelectedImage() {
  if (state.editSel == null) return;
  const o = state.editObjects.find((x) => x.index === state.editSel);
  if (!o || o.kind !== "image") return;
  const path = await invoke("pick_image");
  if (!path) return;
  stageEditOp({ op: "replaceImage", index: o.index, imagePath: path });
}

// Huỷ MỌI thay đổi chưa lưu: quay về file gốc, xoá sạch undo/redo + file tạm.
function discardEdits() {
  if (state.editBase === state.path) return; // chưa có gì để huỷ
  const ce = $("editOverlay").querySelector(".edit-inline");
  if (ce) ce.remove();
  cleanupEditTemps(); // editBase cũ nằm trong editTemps — xoá luôn
  state.editBase = state.path;
  state.editUndo = [];
  state.editRedo = [];
  state.editSel = null;
  selectEditObject(-1);
  loadEditPage();
  $("status").textContent = t("edit.discarded");
}

async function saveEdits() {
  const snap = docSnap();
  const out = await invoke("pick_save_pdf");
  if (!out || docSnapStale(snap)) return;
  try {
    // editBase đã gồm mọi thay đổi của trang đang sửa; ghi ra output (ops rỗng = sao chép/lưu lại).
    await invoke("edit_apply", { input: state.editBase, page: state.editPage, ops: [], output: out, password: null });
    $("status").textContent = t("edit.saved", { file: shortName(out) });
    exitEditMode();
    loadDocument(out);
  } catch (e) {
    $("editHint").textContent = t("edit.errSave", { e });
  }
}

// ---------- Phase 7: OCR & Chuyển đổi ----------

// Thông báo kết quả/lỗi của thao tác: ghi vào hint của thanh công cụ riêng VÀ
// thanh trạng thái — thao tác có thể được gọi từ tab khác (Công cụ, menu Tệp)
// khi thanh hint của nó đang ẩn, nên #status luôn phải nhận được thông báo.
function actionMsg(hintId, msg) {
  const h = $(hintId);
  if (h) h.textContent = msg;
  $("status").textContent = msg;
}

// Bật/tắt nút phụ thuộc công cụ ngoài; khi tắt, tooltip giải thích lý do
// (cập nhật cả dataset.i18nTitle để đổi ngôn ngữ vẫn giữ đúng nội dung).
function setConvToolState(id, ok, tipKey, missingKey) {
  const b = $(id);
  b.disabled = !ok;
  b.dataset.i18nTitle = ok ? tipKey : missingKey;
  b.title = t(b.dataset.i18nTitle);
}

async function toggleConvMode() {
  state.convMode = !state.convMode;
  $("convBar").classList.toggle("hidden", !state.convMode);
  $("convModeBtn").classList.toggle("active", state.convMode);
  if (state.convMode) {
    try {
      const st = await invoke("convert_tools_status");
      const miss = [];
      if (!st.tesseract) miss.push(t("conv.toolTesseract"));
      if (!st.soffice) miss.push(t("conv.toolLibreOffice"));
      $("convHint").textContent = miss.length
        ? t("conv.missingTools", { list: miss.join(", ") })
        : "";
      setConvToolState("cvOcr", st.tesseract, "ribbon.convert.ocrTip", "conv.ocrMissingTip");
      setConvToolState("cvOffice", st.soffice, "ribbon.convert.officeTip", "conv.officeMissingTip");
    } catch (_) { /* trạng thái chỉ để gợi ý */ }
  } else {
    $("convHint").textContent = "";
  }
}

// OCR / Xuất / Tạo PDF của tab Chuyển đổi: xem features/create.js.

// ---------- Phase 6: Form (AcroForm) ----------

function toggleFormMode() {
  state.formMode = !state.formMode;
  $("formBar").classList.toggle("hidden", !state.formMode);
  $("formModeBtn").classList.toggle("active", state.formMode);
  $("formHint").textContent = "";
  if (state.formMode) refreshFormCount();
}

async function refreshFormCount() {
  const path = state.path;
  const loadSeq = documentLoadSeq;
  try {
    const fields = await invoke("form_list", { path });
    if (loadSeq !== documentLoadSeq || state.path !== path) return;
    state.formFields = fields;
    $("fmCount").textContent = fields.length;
    $("formHint").textContent = fields.length
      ? t("form.countHint", { n: fields.length })
      : t("form.noFieldsHint");
  } catch (e) {
    if (loadSeq !== documentLoadSeq || state.path !== path) return;
    actionMsg("formHint", t("form.errRead", { e }));
  }
}

// Nhãn hiển thị cho loại field (giá trị gốc gửi backend giữ nguyên).
function formKindLabel(kind) {
  const known = ["text", "checkbox", "radio", "combo", "list", "button", "signature", "unknown"];
  return known.includes(kind) ? t("form.kind." + kind) : kind;
}

// Modal liệt kê field + input để điền, nút Lưu.
async function openFillForm() {
  const path = state.path;
  const loadSeq = documentLoadSeq;
  if (!path) return;
  let fields;
  try {
    fields = await invoke("form_list", { path });
  } catch (e) {
    if (loadSeq !== documentLoadSeq || state.path !== path) return;
    actionMsg("formHint", t("form.errRead", { e }));
    return;
  }
  if (loadSeq !== documentLoadSeq || state.path !== path) return;
  if (!fields.length) {
    openModal(t("form.fillTitle"), `<p class="muted">${t("form.noFieldsModal")}</p>
      <div class="foot"><button id="ffClose" class="primary">${t("common.close")}</button></div>`)
      .querySelector("#ffClose").addEventListener("click", closeModal);
    return;
  }
  const rows = fields
    .map((f, i) => {
      const label = `${escapeHtml(f.name)} <span class="muted">(${formKindLabel(f.kind)}${f.pageIndex != null ? `, ${t("form.pageN", { n: f.pageIndex + 1 })}` : ""})</span>`;
      let input;
      if (f.kind === "checkbox" || f.kind === "radio") {
        const on = f.value && f.value !== "Off";
        input = `<input type="checkbox" id="ffv${i}" ${on ? "checked" : ""} ${f.readOnly ? "disabled" : ""}>`;
      } else if ((f.kind === "combo" || f.kind === "list") && f.options.length) {
        const opts = f.options
          .map((o) => `<option ${o === f.value ? "selected" : ""}>${escapeHtml(o)}</option>`)
          .join("");
        input = `<select id="ffv${i}" ${f.readOnly ? "disabled" : ""}><option value=""></option>${opts}</select>`;
      } else {
        input = `<input type="text" id="ffv${i}" value="${escapeHtml(f.value || "")}" ${f.readOnly ? "disabled" : ""}>`;
      }
      return `<tr><td>${label}</td><td>${input}</td></tr>`;
    })
    .join("");
  const box = openModal(t("form.fillTitle"), `
    <table class="form-table"><tbody>${rows}</tbody></table>
    <div class="err" id="ffErr"></div>
    <div class="foot"><button id="ffCancel">${t("common.cancel")}</button><button id="ffOk" class="primary">${t("form.saveApply")}</button></div>
  `);
  box.querySelector("#ffCancel").addEventListener("click", closeModal);
  box.querySelector("#ffOk").addEventListener("click", async () => {
    if (loadSeq !== documentLoadSeq || state.path !== path) { closeModal(); return; }
    const values = fields.map((f, i) => {
      const el = box.querySelector(`#ffv${i}`);
      let value;
      if (f.kind === "checkbox" || f.kind === "radio") value = el.checked ? "on" : "off";
      else value = el.value;
      return { name: f.name, value };
    });
    const out = await invoke("pick_save_pdf");
    if (!out) return;
    if (loadSeq !== documentLoadSeq || state.path !== path) return;
    try {
      const n = await invoke("form_fill", { input: path, values, output: out });
      if (loadSeq !== documentLoadSeq || state.path !== path) return;
      closeModal();
      $("status").textContent = t("form.fillDone", { n, file: shortName(out) });
      loadDocument(out);
    } catch (e) {
      if (loadSeq !== documentLoadSeq || state.path !== path) return;
      box.querySelector("#ffErr").textContent = t("form.err", { e });
    }
  });
}

function openCreateFieldDialog() {
  const box = openModal(t("form.createTitle"), `
    <label>${t("form.fieldName")}</label>
    <input type="text" id="nfName" placeholder="${esc(t("form.fieldNamePh"))}">
    <label>${t("form.fieldType")}</label>
    <select id="nfKind">
      <option value="text">${t("form.typeTextOpt")}</option>
      <option value="checkbox">${t("form.kind.checkbox")}</option>
      <option value="combo">${t("form.typeComboOpt")}</option>
    </select>
    <div class="row">
      <div><label>${t("common.page")}</label><input type="number" id="nfPage" value="1" min="1"></div>
      <div><label>${t("form.sizeLabel")}</label><input type="text" id="nfSize" value="200x20"></div>
    </div>
    <div class="row">
      <div><label>${t("form.posX")}</label><input type="number" id="nfX" value="80"></div>
      <div><label>${t("form.posY")}</label><input type="number" id="nfY" value="700"></div>
    </div>
    <label id="nfOptLabel" class="hidden">${t("form.optionsLabel")}</label>
    <input type="text" id="nfOpts" class="hidden" placeholder="${t("form.optionsPlaceholder")}">
    <div class="err" id="nfErr"></div>
    <div class="foot"><button id="nfCancel">${t("common.cancel")}</button><button id="nfOk" class="primary">${t("form.createSave")}</button></div>
  `);
  const kindSel = box.querySelector("#nfKind");
  const toggleOpts = () => {
    const isCombo = kindSel.value === "combo";
    box.querySelector("#nfOptLabel").classList.toggle("hidden", !isCombo);
    box.querySelector("#nfOpts").classList.toggle("hidden", !isCombo);
  };
  kindSel.addEventListener("change", toggleOpts);
  box.querySelector("#nfCancel").addEventListener("click", closeModal);
  box.querySelector("#nfOk").addEventListener("click", async () => {
    const name = box.querySelector("#nfName").value.trim();
    const err = box.querySelector("#nfErr");
    if (!name) { err.textContent = t("form.nameRequired"); return; }
    const kind = kindSel.value;
    const page = Math.max(1, Number(box.querySelector("#nfPage").value) || 1) - 1;
    const m = box.querySelector("#nfSize").value.match(/^\s*(\d+)\s*[x×]\s*(\d+)\s*$/);
    if (!m) { err.textContent = t("form.sizeInvalid"); return; }
    const w = Number(m[1]), h = Number(m[2]);
    const x = Number(box.querySelector("#nfX").value) || 0;
    const y = Number(box.querySelector("#nfY").value) || 0;
    const options = kind === "combo"
      ? box.querySelector("#nfOpts").value.split(",").map((s) => s.trim()).filter(Boolean)
      : [];
    const field = { name, kind, pageIndex: page, rect: [x, y, x + w, y + h], value: "", options };
    const snap = docSnap();
    const out = await invoke("pick_save_pdf");
    if (!out || docSnapStale(snap)) return;
    try {
      await invoke("form_create", { input: state.path, fields: [field], output: out });
      closeModal();
      $("status").textContent = t("form.createDone", { name, file: shortName(out) });
      loadDocument(out);
    } catch (e) {
      err.textContent = t("form.err", { e });
    }
  });
}

async function flattenFormAction() {
  const snap = docSnap();
  const out = await invoke("pick_save_pdf");
  if (!out || docSnapStale(snap)) return;
  try {
    await invoke("form_flatten", { input: state.path, output: out, password: null });
    $("status").textContent = t("form.flattenDone", { file: shortName(out) });
    loadDocument(out);
  } catch (e) {
    actionMsg("formHint", t("form.errFlatten", { e }));
  }
}

async function exportFormData(kind) {
  const out = await invoke("pick_save_data");
  if (!out) return;
  // Đảm bảo đúng đuôi theo lựa chọn.
  let target = out;
  if (kind === "csv" && !/\.csv$/i.test(target)) target = target.replace(/\.[^.]*$/, "") + ".csv";
  if (kind === "fdf" && !/\.fdf$/i.test(target)) target = target.replace(/\.[^.]*$/, "") + ".fdf";
  try {
    await invoke("form_export", { input: state.path, output: target });
    actionMsg("formHint", t("form.exportDone", { file: shortName(target) }));
  } catch (e) {
    actionMsg("formHint", t("form.errExport", { e }));
  }
}

async function importFormFdf() {
  const snap = docSnap();
  const fdf = await invoke("pick_fdf");
  if (!fdf || docSnapStale(snap)) return;
  const out = await invoke("pick_save_pdf");
  if (!out || docSnapStale(snap)) return;
  try {
    const n = await invoke("form_import_fdf", { input: state.path, fdf, output: out });
    $("status").textContent = t("form.importDone", { n, file: shortName(out) });
    loadDocument(out);
  } catch (e) {
    actionMsg("formHint", t("form.errImport", { e }));
  }
}

// ---------- Phase 5: Bảo mật (redact / mật khẩu / metadata) ----------

function toggleSecMode() {
  state.secMode = !state.secMode;
  $("secBar").classList.toggle("hidden", !state.secMode);
  $("secModeBtn").classList.toggle("active", state.secMode);
  if (!state.secMode && state.tool === "redact") setTool(null);
  $("secHint").textContent = "";
}

function updateRedactButtons() {
  const n = state.redactMarks.length;
  $("redactCount").textContent = n;
  $("secRedactApply").disabled = n === 0;
  $("secRedactClear").disabled = n === 0;
}

function clearRedactMarks() {
  const pages = [...new Set(state.redactMarks.map((m) => m.page))];
  state.redactMarks = [];
  pages.forEach((p) => drawAnnotsForPage(p));
  updateRedactButtons();
}

// Áp dụng redact: XOÁ THẬT nội dung trong các vùng đã đánh dấu → file mới.
async function applyRedactions() {
  if (!state.redactMarks.length) return;
  const snap = docSnap();
  const out = await invoke("pick_save_pdf");
  if (!out || docSnapStale(snap)) return;
  // Gom theo trang: [{page, rects: [[l,b,r,t], ...], whole}] — whole = che nguyên trang.
  const byPage = new Map();
  for (const m of state.redactMarks) {
    if (!byPage.has(m.page)) byPage.set(m.page, { page: m.page, rects: [], whole: false });
    const e = byPage.get(m.page);
    if (m.whole) e.whole = true;
    else e.rects.push([m.rect.left, m.rect.bottom, m.rect.right, m.rect.top]);
  }
  const areas = [...byPage.values()];
  // Giao diện vùng che (màu, chữ phủ…) do features/docsec.js quản lý.
  const style = window.DocSec ? DocSec.redactStyle() : null;
  try {
    const n = await invoke("redact_apply_styled", { input: state.path, areas, style, output: out, password: null });
    clearRedactMarks();
    setTool(null);
    $("status").textContent = t("sec.redactDone", { n, file: shortName(out) });
    loadDocument(out);
  } catch (e) {
    actionMsg("secHint", t("sec.errRedact", { e }));
  }
}

function openEncryptDialog() {
  const box = openModal(t("sec.encTitle"), `
    <label>${t("sec.encUserPw")}</label>
    <input type="password" id="secPw1" autocomplete="new-password">
    <label>${t("sec.encUserPw2")}</label>
    <input type="password" id="secPw2" autocomplete="new-password">
    <label>${t("sec.encOwnerPw")}</label>
    <input type="password" id="secPwOwner" autocomplete="new-password">
    <label>${t("sec.encPerms")}</label>
    <div class="row">
      <label><input type="checkbox" id="secPermPrint" checked> ${t("sec.permPrint")}</label>
      <label><input type="checkbox" id="secPermModify" checked> ${t("sec.permModify")}</label>
    </div>
    <div class="row">
      <label><input type="checkbox" id="secPermExtract" checked> ${t("sec.permExtract")}</label>
      <label><input type="checkbox" id="secPermAnnotate" checked> ${t("sec.permAnnotate")}</label>
    </div>
    <div class="err" id="secEncErr"></div>
    <div class="foot"><button id="secEncCancel">${t("common.cancel")}</button><button id="secEncOk" class="primary">${t("sec.encOk")}</button></div>
  `);
  box.querySelector("#secEncCancel").addEventListener("click", closeModal);
  box.querySelector("#secEncOk").addEventListener("click", async () => {
    const p1 = box.querySelector("#secPw1").value;
    const p2 = box.querySelector("#secPw2").value;
    const err = box.querySelector("#secEncErr");
    if (!p1) { err.textContent = t("sec.errPwEmpty"); return; }
    if (p1 !== p2) { err.textContent = t("sec.errPwMismatch"); return; }
    const snap = docSnap();
    const out = await invoke("pick_save_pdf");
    if (!out || docSnapStale(snap)) return;
    try {
      await invoke("security_encrypt", {
        input: state.path,
        output: out,
        userPassword: p1,
        ownerPassword: box.querySelector("#secPwOwner").value,
        allowPrint: box.querySelector("#secPermPrint").checked,
        allowModify: box.querySelector("#secPermModify").checked,
        allowExtract: box.querySelector("#secPermExtract").checked,
        allowAnnotate: box.querySelector("#secPermAnnotate").checked,
      });
      closeModal();
      $("status").textContent = t("sec.encDone", { file: shortName(out) });
      $("secHint").textContent = t("sec.encSavedSeparately");
    } catch (e) {
      err.textContent = t("sec.err", { e });
    }
  });
}

function openDecryptDialog() {
  const box = openModal(t("sec.decTitle"), `
    <p class="muted">${t("sec.decIntro")}</p>
    <label>${t("sec.decCurrentPw")}</label>
    <input type="password" id="secDecPw" autocomplete="current-password">
    <div class="err" id="secDecErr"></div>
    <div class="foot"><button id="secDecCancel">${t("common.cancel")}</button><button id="secDecOk" class="primary">${t("sec.decOk")}</button></div>
  `);
  box.querySelector("#secDecCancel").addEventListener("click", closeModal);
  box.querySelector("#secDecOk").addEventListener("click", async () => {
    const pw = box.querySelector("#secDecPw").value;
    const err = box.querySelector("#secDecErr");
    if (!pw) { err.textContent = t("sec.errDecPwEmpty"); return; }
    const inp = await invoke("pick_pdf");
    if (!inp) return;
    const out = await invoke("pick_save_pdf");
    if (!out) return;
    try {
      await invoke("security_decrypt", { input: inp, password: pw, output: out });
      closeModal();
      $("status").textContent = t("sec.decDone", { file: shortName(out) });
      loadDocument(out);
    } catch (e) {
      err.textContent = t("sec.errDec", { e });
    }
  });
}

async function stripMetadataAction() {
  const snap = docSnap();
  const out = await invoke("pick_save_pdf");
  if (!out || docSnapStale(snap)) return;
  try {
    await invoke("security_strip_metadata", { input: state.path, output: out });
    $("status").textContent = t("sec.stripDone", { file: shortName(out) });
    loadDocument(out);
  } catch (e) {
    actionMsg("secHint", t("sec.errStrip", { e }));
  }
}

async function optimizeSaveAction() {
  const snap = docSnap();
  const out = await invoke("pick_save_pdf");
  if (!out || docSnapStale(snap)) return;
  try {
    await invoke("security_optimize", { input: state.path, output: out });
    $("status").textContent = t("sec.optimizeDone", { file: shortName(out) });
    loadDocument(out);
  } catch (e) {
    actionMsg("secHint", t("sec.errOptimize", { e }));
  }
}

// --- Chữ ký số (Phase 5 iteration 2) ---

function openCreateIdDialog() {
  const box = openModal(t("sig.idTitle"), `
    <p class="muted">${t("sig.idIntro")}</p>
    <label>${t("sig.idCnLabel")}</label>
    <input type="text" id="idCn" placeholder="${t("sig.namePlaceholder")}">
    <div class="err" id="idErr"></div>
    <div class="foot"><button id="idCancel">${t("common.cancel")}</button><button id="idOk" class="primary">${t("sig.idOk")}</button></div>
  `);
  box.querySelector("#idCancel").addEventListener("click", closeModal);
  box.querySelector("#idOk").addEventListener("click", async () => {
    const cn = box.querySelector("#idCn").value.trim();
    if (!cn) { box.querySelector("#idErr").textContent = t("sig.errIdName"); return; }
    const out = await invoke("pick_save_pem");
    if (!out) return;
    try {
      await invoke("sig_create_id", { commonName: cn, output: out });
      closeModal();
      actionMsg("secHint", t("sig.idDone", { file: shortName(out) }));
    } catch (e) {
      box.querySelector("#idErr").textContent = t("sig.err", { e });
    }
  });
}

function openSignDialog() {
  const box = openModal(t("sig.signTitle"), `
    <label>${t("sig.signerLabel")}</label>
    <input type="text" id="sgName" placeholder="${t("sig.namePlaceholder")}">
    <label>${t("sig.reasonLabel")}</label>
    <input type="text" id="sgReason" value="${t("sig.defaultReason")}">
    <label>${t("sig.idFileLabel")}</label>
    <div class="row">
      <input type="text" id="sgId" readonly placeholder="${t("sig.idNotChosen")}">
      <button id="sgPickId">${t("common.browse")}</button>
    </div>
    <div class="err" id="sgErr"></div>
    <div class="foot"><button id="sgCancel">${t("common.cancel")}</button><button id="sgOk" class="primary">${t("sig.signOk")}</button></div>
  `);
  let idPath = null;
  box.querySelector("#sgPickId").addEventListener("click", async () => {
    const p = await invoke("pick_any_file");
    if (p) { idPath = p; box.querySelector("#sgId").value = shortName(p); }
  });
  box.querySelector("#sgCancel").addEventListener("click", closeModal);
  box.querySelector("#sgOk").addEventListener("click", async () => {
    const name = box.querySelector("#sgName").value.trim();
    const reason = box.querySelector("#sgReason").value.trim();
    const err = box.querySelector("#sgErr");
    if (!name) { err.textContent = t("sig.errSignerEmpty"); return; }
    if (!idPath) { err.textContent = t("sig.errNoId"); return; }
    const snap = docSnap();
    const out = await invoke("pick_save_pdf");
    if (!out || docSnapStale(snap)) return;
    try {
      await invoke("sig_sign", { input: state.path, idPem: idPath, reason, signerName: name, output: out });
      closeModal();
      $("status").textContent = t("sig.signDone", { file: shortName(out) });
      loadDocument(out);
      // Tự kiểm tra chữ ký vừa tạo.
      verifySignaturesAction(out);
    } catch (e) {
      err.textContent = t("sig.errSign", { e });
    }
  });
}

async function verifySignaturesAction(pathOverride) {
  const target = typeof pathOverride === "string" ? pathOverride : state.path;
  let checks;
  try {
    checks = await invoke("sig_verify", { input: target });
  } catch (e) {
    actionMsg("secHint", t("sig.errVerify", { e }));
    return;
  }
  const rows = checks.length
    ? checks
        .map((c, i) => {
          const badge = c.valid && !c.identityTrusted
            ? `<span class="sig-warn"><i data-icon="info"></i> ${t("sig.intactUnverified")}</span>`
            : c.valid
            ? `<span class="sig-ok"><i data-icon="shield-check"></i> ${t("sig.valid")}</span>`
            : `<span class="sig-bad"><i data-icon="win-close"></i> ${t("sig.invalid")}</span>`;
          const detail = [];
          if (!c.cryptoValid) detail.push(t("sig.detailCrypto"));
          if (!c.digestMatches) detail.push(t("sig.detailDigest"));
          if (!c.coversDocument) detail.push(t("sig.detailCoverage"));
          return `<tr><td>${i + 1}</td><td>${(c.signer || "").replace(/</g, "&lt;")}</td><td>${badge}</td>
            <td class="muted">${detail.join("; ")}</td></tr>`;
        })
        .join("")
    : `<tr><td colspan="4" class="muted">${t("sig.none")}</td></tr>`;
  const box = openModal(t("sig.verifyTitle"), `
    <table class="sig-table">
      <thead><tr><th>#</th><th>${t("sig.colSigner")}</th><th>${t("sig.colStatus")}</th><th>${t("sig.colNote")}</th></tr></thead>
      <tbody>${rows}</tbody>
    </table>
    <div class="foot"><button id="sigClose" class="primary">${t("common.close")}</button></div>
  `);
  box.querySelector("#sigClose").addEventListener("click", closeModal);
}

// ---------- Sự kiện ----------

$("openBtn").addEventListener("click", openFile);

// Hint bị cắt bớt bằng CSS (1 dòng cố định) → hover xem đủ qua title.
new MutationObserver(() => {
  $("editHint").title = $("editHint").textContent;
}).observe($("editHint"), { childList: true, characterData: true, subtree: true });

// Kéo-thả file PDF từ File Explorer vào cửa sổ → mở luôn (chuẩn desktop app).
// Tauri v2 bắn sự kiện drag-drop toàn cửa sổ với danh sách đường dẫn thật.
if (window.__TAURI__.event) {
  window.__TAURI__.event.listen("tauri://drag-drop", async (e) => {
    const paths = (e.payload && e.payload.paths) || [];
    const pdf = paths.find((p) => /\.pdf$/i.test(p));
    if (!pdf) {
      if (paths.length) $("status").textContent = t("ev.onlyPdf");
      return;
    }
    // Đang có hộp thoại (có thể là ô người dùng đang gõ dở: khoá API, mật
    // khẩu…): mở tài liệu mới sẽ đóng / thay nó và mất nội dung đang gõ. Thả
    // tệp là thao tác hệ điều hành, không có hộp thoại nào của app đứng chặn
    // → từ chối nhẹ nhàng, người dùng đóng hộp thoại rồi thả lại.
    if (!$("modalOverlay").classList.contains("hidden")) {
      $("status").textContent = t("shell.dropBlockedByDialog");
      return;
    }
    if (window.Shell && Shell.confirmDiscardChanges && !(await Shell.confirmDiscardChanges())) return;
    if (state.editMode) exitEditMode();
    if (state.organizeMode) exitOrganizeMode();
    loadDocument(pdf);
  });
}
$("zoomIn").addEventListener("click", () => setZoom((state.editMode ? state.editZoom : state.zoom) * 1.25));
$("zoomOut").addEventListener("click", () => setZoom((state.editMode ? state.editZoom : state.zoom) / 1.25));

// Ctrl + lăn chuột để zoom trong chế độ Sửa nội dung (viewer đã có sẵn).
$("editStage").addEventListener(
  "wheel",
  (e) => {
    if (!e.ctrlKey) return;
    e.preventDefault();
    setEditZoom(state.editZoom * (e.deltaY < 0 ? 1.1 : 1 / 1.1));
  },
  { passive: false }
);
$("zoomFit").addEventListener("click", fitWidth);
$("zoomFitPage").addEventListener("click", fitPage);
buildZoomSelect();
$("zoomSelect").addEventListener("change", (e) => setZoom(Number(e.target.value) / 100));
$("copyPage").addEventListener("click", copyCurrentPage);

$("pagePrev").addEventListener("click", gotoPrevPage);
$("pageNext").addEventListener("click", gotoNextPage);
$("pageInput").addEventListener("keydown", (e) => {
  if (e.key === "Enter") { e.preventDefault(); goToPageInput(); }
});
$("pageInput").addEventListener("blur", goToPageInput);

$("searchBox").addEventListener("input", () => {
  clearTimeout(searchTimer);
  searchTimer = setTimeout(runSearch, 300);
});
$("searchBox").addEventListener("keydown", (e) => {
  if (e.key === "Enter") { e.preventDefault(); gotoHit(state.hitIdx + (e.shiftKey ? -1 : 1)); }
});
$("searchCase").addEventListener("change", runSearch);
$("searchNext").addEventListener("click", () => gotoHit(state.hitIdx + 1));
$("searchPrev").addEventListener("click", () => gotoHit(state.hitIdx - 1));
$("viewport").addEventListener("scroll", () => {
  updateCurrentPage();
  if (state.hits.length) drawHighlightsForVisible();
  closeColorPopover();
  closeNotePopup();
  finishEditing();
});
// Ctrl + lăn chuột: zoom tại vị trí con trỏ.
// Gộp nhiều nấc lăn trong 1 khung hình (rAF) để mượt, không dồn render.
let wheelFactor = 1;
let wheelRAF = 0;
let wheelX = 0;
let wheelY = 0;
$("viewport").addEventListener(
  "wheel",
  (e) => {
    if (!e.ctrlKey) return;
    e.preventDefault();
    wheelFactor *= e.deltaY < 0 ? 1.1 : 1 / 1.1;
    wheelX = e.clientX;
    wheelY = e.clientY;
    if (!wheelRAF) {
      wheelRAF = requestAnimationFrame(() => {
        wheelRAF = 0;
        const f = wheelFactor;
        wheelFactor = 1;
        zoomAtPoint(state.zoom * f, wheelX, wheelY);
      });
    }
  },
  { passive: false }
);

$("tabThumbs").addEventListener("click", () => switchTab("thumbs"));
$("tabOutline").addEventListener("click", () => switchTab("outline"));
$("tabComments").addEventListener("click", () => switchTab("comments"));
$("tabAttach").addEventListener("click", () => switchTab("attachments"));
function switchTab(which) {
  for (const [tab, panel] of [["tabThumbs", "thumbs"], ["tabOutline", "outline"], ["tabComments", "comments"], ["tabAttach", "attachments"]]) {
    const on = panel === which;
    $(tab).classList.toggle("active", on);
    $(panel).classList.toggle("hidden", !on);
  }
}

// Công cụ chú thích
document.querySelectorAll(".atool").forEach((b) =>
  b.addEventListener("click", () => setTool(b.dataset.tool))
);
function refreshColorSwatch() {
  const sw = $("annotSw");
  if (sw) sw.style.background = rgbCss(state.color);
}
refreshColorSwatch();
$("annotColorBtn").addEventListener("click", () => {
  openColorPopover($("annotColorBtn"), state.color, (rgb) => {
    state.color = rgb;
    refreshColorSwatch();
    // áp cho annotation đang chọn (nếu có)
    if (state.selectedId != null) {
      const s = state.annotSpecs.find((x) => x.id === state.selectedId);
      if (s) { pushUndo(); s.color = rgb.slice(); drawAnnotsForPage(s.pageIndex); buildComments(); }
      else if (window.AnnotExt) AnnotExt.setSelectedProp({ color: rgb.slice() });
    }
  });
});
$("saveAnnots").addEventListener("click", saveAnnots);
$("undoBtn").addEventListener("click", () => (state.editMode ? editUndo() : undo()));
$("redoBtn").addEventListener("click", () => (state.editMode ? editRedo() : redo()));
$("pages").addEventListener("mousedown", onPagesMouseDown);
$("pages").addEventListener("dblclick", onViewerDblClick);
window.addEventListener("mousemove", onPagesMouseMove);
window.addEventListener("mouseup", onPagesMouseUp);

$("organizeModeBtn").addEventListener("click", toggleOrganizeMode);
$("orgInsert").addEventListener("click", openInsertDialog);
$("orgDelete").addEventListener("click", orgDeleteSelected);
$("orgRotateL").addEventListener("click", () => orgRotateSelected(-90));
$("orgRotateR").addEventListener("click", () => orgRotateSelected(90));
$("orgExtract").addEventListener("click", openExtractDialog);
$("orgReplace").addEventListener("click", openReplaceDialog);
$("orgMerge").addEventListener("click", openMergeDialog);
$("orgSplit").addEventListener("click", openSplitDialog);
$("orgSave").addEventListener("click", orgSaveChanges);
$("modalOverlay").addEventListener("click", (e) => {
  if (e.target.id === "modalOverlay") closeModal();
});
// Capture: chạy trước mọi handler Tab khác trong trang.
window.addEventListener("keydown", trapModalTab, true);

// OCR & Chuyển đổi (Phase 7)
$("convModeBtn").addEventListener("click", toggleConvMode);

// Form (Phase 6)
$("formModeBtn").addEventListener("click", toggleFormMode);
$("fmFill").addEventListener("click", openFillForm);
$("fmCreate").addEventListener("click", openCreateFieldDialog);
$("fmFlatten").addEventListener("click", flattenFormAction);
$("fmExportFdf").addEventListener("click", () => exportFormData("fdf"));
$("fmExportCsv").addEventListener("click", () => exportFormData("csv"));
$("fmImportFdf").addEventListener("click", importFormFdf);

// Bảo mật (Phase 5)
$("secModeBtn").addEventListener("click", toggleSecMode);
$("secRedactApply").addEventListener("click", applyRedactions);
$("secRedactClear").addEventListener("click", clearRedactMarks);
$("secEncrypt").addEventListener("click", openEncryptDialog);
$("secDecrypt").addEventListener("click", openDecryptDialog);
$("secStripMeta").addEventListener("click", stripMetadataAction);
$("secOptimize").addEventListener("click", optimizeSaveAction);
// Chữ ký số nâng cao (PFX, chữ ký hiển thị, bảng xác thực) ở features/signx.js.
$("secCreateId").addEventListener("click", () => (window.SignX ? SignX.createId() : openCreateIdDialog()));
$("secSign").addEventListener("click", () => (window.SignX ? SignX.sign() : openSignDialog()));
$("secVerify").addEventListener("click", () => (window.SignX ? SignX.verify() : verifySignaturesAction()));

// Sửa nội dung (Phase 4)
$("editModeBtn").addEventListener("click", toggleEditMode);
$("edAddText").addEventListener("click", () => {
  state.editArm = state.editArm === "text" ? null : "text";
  $("edAddText").classList.toggle("armed", state.editArm === "text");
  $("editOverlay").classList.toggle("armed", !!state.editArm);
  $("editHint").textContent = state.editArm === "text" ? t("ev.addTextHint") : "";
});
$("edAddImage").addEventListener("click", armAddImage);
$("edDelete").addEventListener("click", deleteSelectedEditObject);
$("edReplaceImage").addEventListener("click", replaceSelectedImage);
// Mọi thay đổi thuộc tính chỉ gửi ĐÚNG field đó — engine giữ nguyên font khi
// không cần thay (chuẩn Foxit: đổi cỡ/màu không được đổi font).
$("edFontSize").addEventListener("change", () => {
  const size = Number($("edFontSize").value);
  if (size > 0) applyTextPropToSelected({ fontSize: size });
});
$("edFontFamily").addEventListener("change", () => {
  const fam = $("edFontFamily").value;
  if (fam) applyTextPropToSelected({ fontFamily: fam });
});
// B/I: đang mở ô sửa + có bôi đen → format RIÊNG phần bôi đen; ngoài ô sửa →
// đổi cả dòng đang chọn như cũ. mousedown preventDefault để bấm nút không
// cướp focus của ô sửa (blur = commit sớm, mất vùng chọn).
for (const id of ["edBold", "edItalic"]) {
  $(id).addEventListener("mousedown", (e) => {
    if ($("editOverlay").querySelector(".edit-inline")) e.preventDefault();
  });
}
$("edBold").addEventListener("click", () => {
  if (toggleInlineFormat("bold")) return;
  const o = state.editObjects.find((x) => x.index === state.editSel);
  if (o) applyTextPropToSelected({ bold: !o.fontBold });
});
$("edItalic").addEventListener("click", () => {
  if (toggleInlineFormat("italic")) return;
  const o = state.editObjects.find((x) => x.index === state.editSel);
  if (o) applyTextPropToSelected({ italic: !o.fontItalic });
});
$("edColorBtn").addEventListener("click", () => {
  openColorPopover($("edColorBtn"), state.editColor, (rgb) => {
    state.editColor = rgb;
    $("edSw").style.background = rgbCss(rgb);
    applyTextPropToSelected({ color: [rgb[0], rgb[1], rgb[2], 255] });
  });
});
$("edSave").addEventListener("click", saveEdits);
$("edDiscard").addEventListener("click", discardEdits);
$("editOverlay").addEventListener("click", onEditStageClick);
// Đúp vào KHE giữa các khung (PDF cắt run rời rạc) vẫn mở ô sửa tại chữ gần đó.
$("editOverlay").addEventListener("dblclick", (e) => {
  if (state.editArm) return;
  if (e.target.closest && e.target.closest(".edit-inline")) return;
  const img = $("editImg");
  const r = img.getBoundingClientRect();
  const p = state.pages[state.editPage];
  const u = viewToPdf(p, (e.clientX - r.left) / state.editScale, (e.clientY - r.top) / state.editScale);
  const hit = pickTextAt(state.editObjects, u.ux, u.uy);
  if (hit) startTextEdit(hit, e);
});
// Đúp vào trang READ-ONLY trong cột: trang đó thành active + mở ô sửa ngay
// tại điểm đúp (qua editPendingPoint — cùng cơ chế với đúp từ viewer thường).
$("editPagesCol").addEventListener("dblclick", (e) => {
  if (state.editArm) return;
  const slot = e.target.closest && e.target.closest(".edit-slot");
  if (!slot || slot.contains(editWrapEl)) return; // trang active: overlay lo
  const idx = Number(slot.dataset.page);
  const p = state.pages[idx];
  const r = slot.getBoundingClientRect();
  const sc = r.width / p.widthPt;
  const u = viewToPdf(p, (e.clientX - r.left) / sc, (e.clientY - r.top) / sc);
  state.editPendingPoint = { x: u.ux, y: u.uy };
  switchEditPage(idx, "nearest");
});
// Cuộn trong chế độ sửa: ô chỉ số trang bám theo trang đang nhìn; khi không
// có ô sửa mở, trang giữa khung nhìn tự thành trang active (nav ▲▼, toolbar
// và phím tắt luôn tác động đúng trang người dùng đang xem).
let editScrollTimer = null;
$("editStage").addEventListener("scroll", () => {
  if (!state.editMode || !(state.editSlots || []).length) return;
  clearTimeout(editScrollTimer);
  editScrollTimer = setTimeout(() => {
    const st = $("editStage").getBoundingClientRect();
    const mid = st.top + ($("editStage").clientHeight * 0.45);
    let best = state.editPage;
    let bestD = Infinity;
    state.editSlots.forEach((slot, i) => {
      const r = slot.getBoundingClientRect();
      const d = Math.abs((r.top + r.bottom) / 2 - mid);
      if (d < bestD) { bestD = d; best = i; }
    });
    $("pageInput").value = best + 1;
    if (best !== state.editPage && !$("editOverlay").querySelector(".edit-inline")) {
      switchEditPage(best, null); // người dùng đang tự cuộn — không cuộn hộ
    }
  }, 200);
});

// Phím tắt chuẩn của trình xem PDF (Foxit/Adobe): điều hướng trang, zoom,
// tìm kiếm, xoá/bỏ chọn annotation.
window.addEventListener("keydown", (e) => {
  const typing = e.target.isContentEditable || /^(INPUT|TEXTAREA|SELECT)$/.test(e.target.tagName);

  if (e.key === "Escape") {
    if (!$("modalOverlay").classList.contains("hidden")) { closeModal(); return; }
    if (state.editMode && state.editArm) {
      state.editArm = null; state.editPendingImage = null;
      $("edAddText").classList.remove("armed"); $("edAddImage").classList.remove("armed");
      $("editOverlay").classList.remove("armed"); $("editHint").textContent = "";
      return;
    }
    finishEditing(); closeNotePopup(); closeColorPopover(); deselectAnnot(); setTool(null);
    return;
  }
  // Hộp thoại đang mở: mọi phím tắt còn lại thuộc về hộp thoại. Không được
  // tác động lên tài liệu PHÍA SAU (Ctrl+Z hoàn tác, Delete xoá chú thích đang
  // chọn, Home/End/PageUp/PageDown nhảy trang, Ctrl+F cướp focus về ô Tìm).
  if (!$("modalOverlay").classList.contains("hidden")) return;
  // Ctrl+B / Ctrl+I trong ô sửa: format phần bôi đen (chuẩn Word).
  if (e.ctrlKey && !e.altKey && state.editMode && (e.key === "b" || e.key === "B")) {
    if (toggleInlineFormat("bold")) { e.preventDefault(); return; }
  }
  if (e.ctrlKey && !e.altKey && state.editMode && (e.key === "i" || e.key === "I")) {
    if (toggleInlineFormat("italic")) { e.preventDefault(); return; }
  }
  if ((e.key === "Delete" || e.key === "Backspace") && !typing && state.editMode && state.editSel != null) {
    e.preventDefault();
    deleteSelectedEditObject();
    return;
  }
  if ((e.key === "Delete" || e.key === "Backspace") && !typing && state.organizeMode && state.orgSelected.size) {
    e.preventDefault();
    orgDeleteSelected();
    return;
  }
  if ((e.key === "Delete" || e.key === "Backspace") && !typing && state.selectedId != null) {
    e.preventDefault();
    deleteSpec(state.selectedId);
    return;
  }
  if (e.ctrlKey && (e.key === "f" || e.key === "F")) {
    e.preventDefault();
    $("searchBox").focus();
    $("searchBox").select();
    return;
  }
  if (e.ctrlKey && (e.key === "=" || e.key === "+")) { e.preventDefault(); setZoom((state.editMode ? state.editZoom : state.zoom) * 1.25); return; }
  if (e.ctrlKey && e.key === "-") { e.preventDefault(); setZoom((state.editMode ? state.editZoom : state.zoom) / 1.25); return; }
  if (e.ctrlKey && e.key === "0") { e.preventDefault(); setZoom(1); return; }
  // Ctrl+Z hoàn tác / Ctrl+Y hoặc Ctrl+Shift+Z làm lại — không chặn khi đang gõ
  // trong ô text (để trình duyệt tự xử lý undo cấp ký tự trong contenteditable).
  if (e.ctrlKey && !e.shiftKey && (e.key === "z" || e.key === "Z") && !typing) {
    e.preventDefault();
    if (state.editMode) editUndo(); else undo();
    return;
  }
  if (e.ctrlKey && (e.key === "y" || e.key === "Y" || (e.shiftKey && (e.key === "z" || e.key === "Z"))) && !typing) {
    e.preventDefault();
    if (state.editMode) editRedo(); else redo();
    return;
  }
  if (typing) return;
  if (e.key === "PageDown") { e.preventDefault(); gotoNextPage(); return; }
  if (e.key === "PageUp") { e.preventDefault(); gotoPrevPage(); return; }
  if (e.key === "Home") { e.preventDefault(); goToPage(0); return; }
  if (e.key === "End") { e.preventDefault(); goToPage(state.pages.length - 1); return; }
});

window.addEventListener("DOMContentLoaded", boot);
