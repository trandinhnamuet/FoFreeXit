//! Chỉnh sửa nội dung trang (Phase 4 — moat chính): liệt kê & sửa trực tiếp
//! các page object (text run / ảnh / path) trên 1 trang.
//!
//! PDFium đã expose page object cấp cao nên KHÔNG cần tự parse content stream:
//! mỗi `PdfPageTextObject` là 1 text run sẵn để sửa (có text/font/size/matrix/
//! màu riêng).
//!
//! ## Giữ font gốc khi sửa (chuẩn Foxit — iteration 2)
//! Sửa text KHÔNG được đổi font. Quyết định theo 3 tầng cho mỗi `SetText`:
//! 1. **Giữ nguyên font gốc, sửa tại chỗ** (`FPDFText_SetText` re-encode theo
//!    charmap của font hiện tại) khi chắc chắn an toàn: text mới chỉ dùng ký tự
//!    đã có trong text cũ, HOẶC cmap của font (đọc qua `FPDFFont_GetFontData`)
//!    phủ đủ mọi ký tự mới. Đổi cỡ chữ tại chỗ = scale matrix (không đụng font).
//! 2. Font gốc thiếu glyph (subset) → thay bằng font hệ thống **cùng họ, đúng
//!    đậm/nghiêng** (`fontmatch::find_family_font_bytes`) — gần như không nhìn
//!    ra khác biệt.
//! 3. Bất đắc dĩ mới rơi về font mặc định (`annot::find_font_bytes`).
//!
//! Cỡ chữ trong `SetText`/`ObjectInfo` theo nghĩa **hiển thị** (đã nhân scale
//! của matrix — đúng như UI thấy). Tạo lại object phải quy đổi ngược về cỡ
//! "unscaled" trước khi áp matrix gốc, nếu không chữ sẽ phóng đại kép.
//!
//! Bài học PDFium giữ nguyên: `regenerate_content()` trước khi lưu; object gỡ
//! bằng `remove_object_at_index` phải `std::mem::forget` (Drop gọi
//! FPDFPageObj_Destroy → SEGFAULT).

use std::collections::{HashMap, HashSet};
use std::path::Path;

use pdfium_render::prelude::*;

use crate::annot::find_font_bytes;
use crate::editobj::{self, ArrangeMode, PathStyle, ShapeSpec};
use crate::fontmatch;
use crate::text::Rect;
use crate::EngineError;

/// Loại page object (rút gọn cho UI).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ObjectKind {
    Text,
    Image,
    Path,
    Shading,
    XObjectForm,
    Unsupported,
}

impl ObjectKind {
    fn from_pdfium(t: PdfPageObjectType) -> Self {
        match t {
            PdfPageObjectType::Text => ObjectKind::Text,
            PdfPageObjectType::Image => ObjectKind::Image,
            PdfPageObjectType::Path => ObjectKind::Path,
            PdfPageObjectType::Shading => ObjectKind::Shading,
            PdfPageObjectType::XObjectForm => ObjectKind::XObjectForm,
            PdfPageObjectType::Unsupported => ObjectKind::Unsupported,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            ObjectKind::Text => "text",
            ObjectKind::Image => "image",
            ObjectKind::Path => "path",
            ObjectKind::Shading => "shading",
            ObjectKind::XObjectForm => "form",
            ObjectKind::Unsupported => "unsupported",
        }
    }
}

/// Thông tin 1 page object trả về cho UI (để vẽ overlay & sửa).
#[derive(Clone, Debug)]
pub struct ObjectInfo {
    /// Vị trí trong DANH SÁCH PHẲNG object của trang (0-based, thứ tự vẽ,
    /// gồm cả object nằm trong Form XObject). Trang không có form → trùng
    /// index trang như cũ. EditOp cũng đánh địa chỉ theo index này.
    pub index: u16,
    pub kind: ObjectKind,
    /// Khung bao (AABB) theo điểm PDF — object trong form đã quy về TRANG.
    pub rect: Rect,
    /// Object nằm BÊN TRONG một Form XObject (file Canva/Illustrator...).
    /// Sửa text được (in-place / reflow); di chuyển/resize chưa hỗ trợ.
    pub nested: bool,
    /// Chỉ với kind = XObjectForm: các object con đã được liệt kê riêng
    /// (UI bỏ khung của form để khỏi che con).
    pub expanded: bool,
    /// Chỉ với text: nội dung hiện tại.
    pub text: Option<String>,
    /// Chỉ với text: tên font gốc trong PDF (có thể kèm prefix subset).
    pub font_name: Option<String>,
    /// Chỉ với text: family đã làm sạch (để UI hiển thị + CSS xấp xỉ).
    pub font_family: Option<String>,
    /// Chỉ với text: font đậm / nghiêng (từ weight/italic-angle + tên font).
    pub font_bold: Option<bool>,
    pub font_italic: Option<bool>,
    /// Chỉ với text: font có nhúng trong file không.
    pub font_embedded: Option<bool>,
    /// Chỉ với text: cỡ chữ hiển thị (đã tính scale của matrix).
    pub font_size: Option<f32>,
    /// Chỉ với text: màu chữ RGBA.
    pub color: Option<[u8; 4]>,
    /// Path: màu viền (None = không viền) / màu nền (None = không nền) / độ
    /// dày nét — cho panel Format (Foxit) của object đang chọn.
    pub stroke_color: Option<[u8; 4]>,
    pub fill_color: Option<[u8; 4]>,
    pub stroke_width: Option<f32>,
    /// Độ mờ 0..1 (text/path theo alpha màu tô; ảnh: None = không biết).
    pub opacity: Option<f32>,
    /// Góc xoay (độ, ngược chiều kim đồng hồ) suy từ ma trận object.
    pub rotation: Option<f32>,
    /// Ảnh: kích thước điểm ảnh gốc (rộng, cao).
    pub image_px: Option<(u32, u32)>,
}

/// Một thao tác sửa nội dung. UI dàn dựng danh sách op rồi áp 1 lần khi lưu.
#[derive(Clone, Debug)]
pub enum EditOp {
    /// Dịch (dx,dy) và/hoặc scale (sx,sy) object `index` — scale quanh góc
    /// dưới-trái của object để giữ neo góc khi resize.
    Transform { index: u16, dx: f32, dy: f32, sx: f32, sy: f32 },
    /// Sửa text object `index`. Mặc định GIỮ NGUYÊN font/cỡ/màu/kiểu gốc:
    /// mọi field `None` nghĩa là "không đổi". `font_size` theo cỡ hiển thị.
    /// `font_family`/`bold`/`italic` = Some(...) chủ động đổi font (match font
    /// hệ thống cùng họ).
    SetText {
        index: u16,
        text: String,
        font_size: Option<f32>,
        color: Option<[u8; 4]>,
        font_family: Option<String>,
        bold: Option<bool>,
        italic: Option<bool>,
    },
    /// Xoá object `index`.
    Delete { index: u16 },
    /// Thay ảnh của image object `index` bằng ảnh từ `image_path`, giữ khung cũ.
    ReplaceImage { index: u16, image_path: String },
    /// Thêm text box mới tại (x,y) (gốc dưới-trái, điểm PDF).
    AddText {
        x: f32,
        y: f32,
        text: String,
        font_size: f32,
        color: [u8; 4],
        font_family: Option<String>,
        bold: bool,
        italic: bool,
    },
    /// Thêm ảnh mới từ file, khung width_pt × height_pt tại (x,y).
    AddImage { x: f32, y: f32, width_pt: f32, height_pt: f32, image_path: String },
    /// Thêm ảnh mới từ file ở CHẾ ĐỘ SỬA (người dùng bấm lên trang đang hiển thị):
    /// `(x,y)` = điểm USER-SPACE của góc TRÊN-TRÁI HIỂN THỊ của ảnh (đúng thứ
    /// `viewToPdf` trả cho điểm bấm), `width_pt × height_pt` = kích thước NHÌN THẤY
    /// trên màn hình. Khác `AddImage` (khung ở user space chưa xoay, điểm ảnh vẽ
    /// nguyên — Điền & Ký tự xoay sẵn ảnh rồi dùng op đó): trang có /Rotate 90/180/270
    /// thì ảnh được xoay ngược /Rotate quanh góc dưới-trái hiển thị, nên hiện thẳng đứng
    /// đúng chỗ bấm; trang CropBox lệch gốc không ảnh hưởng (đã ở user space).
    AddImageDisplay { x: f32, y: f32, width_pt: f32, height_pt: f32, image_path: String },
    /// Sửa CẢ ĐOẠN nhiều dòng với reflow "như Word" (iteration 3): mọi run
    /// trong `indices` bị thay bằng `text` mới, tự bẻ dòng theo bề rộng khối
    /// (đo bằng hmtx của font), giữ baseline spacing + font/cỡ/màu của run
    /// neo (run có baseline cao nhất). `\n` trong `text` = ngắt dòng cứng.
    ///
    /// `rich` (tuỳ chọn): dòng lẫn NHIỀU STYLE (thường + đậm/mono…) — mỗi
    /// dòng cứng là danh sách đoạn (text, run mang style); engine giữ đúng
    /// font/cỡ/màu TỪNG ĐOẠN khi vẽ lại. None = cả khối 1 style như cũ.
    ReflowText { indices: Vec<u16>, text: String, rich: Option<Vec<Vec<RichSeg>>> },
    // ---- Edit Object chuẩn Foxit (editobj.rs) ----
    /// Xoay object `degrees` độ ngược chiều kim đồng hồ quanh `center` (điểm
    /// PDF; None = tâm khung bao của chính object). Xoay trái = +90, xoay phải
    /// = −90; góc tuỳ ý từ panel Format. Dòng chữ nhiều run: UI truyền tâm
    /// CHUNG của dòng để cả dòng xoay như 1 khối.
    Rotate { index: u16, degrees: f32, center: Option<(f32, f32)> },
    /// Lật object quanh `center` (None = tâm khung bao): `horizontal` = trái↔phải,
    /// ngược lại trên↔dưới.
    Flip { index: u16, horizontal: bool, center: Option<(f32, f32)> },
    /// Cắt ảnh: chỉ giữ phần ảnh nằm trong `keep` (điểm PDF của trang).
    CropImage { index: u16, keep: Rect },
    /// Độ mờ 0..1 của object (text / path / ảnh).
    SetOpacity { index: u16, opacity: f32 },
    /// Đổi viền / nền / độ dày / nét đứt của path object.
    SetPathStyle { index: u16, style: PathStyle },
    /// Vẽ hình mới (chữ nhật, bo góc, elip, đường thẳng, mũi tên).
    AddShape(ShapeSpec),
    /// Nhân bản object `index` của trang `src_page` (None = trang đang sửa)
    /// sang trang đang sửa, dịch (dx,dy) — Ctrl+D / Copy-Paste.
    Duplicate { index: u16, src_page: Option<u16>, dx: f32, dy: f32 },
    /// Sắp lớp các object `indices` (lên trên cùng / xuống dưới cùng / lên-
    /// xuống 1 lớp). Áp SAU mọi op khác của lô.
    Arrange { indices: Vec<u16>, mode: ArrangeMode },
}

/// 1 đoạn chữ CÙNG STYLE trong 1 dòng cứng của reflow nhiều-style.
#[derive(Clone, Debug)]
pub struct RichSeg {
    pub text: String,
    /// Index (danh sách phẳng) của run mang style cho đoạn này.
    pub style: u16,
    /// Override đậm/nghiêng NGƯỜI DÙNG đặt cho riêng đoạn này (bôi đen 1 chữ
    /// rồi bấm B/I trong ô sửa). None = giữ theo run mang style. Khi override
    /// đổi biến thể, engine lấy font biến thể THẬT cùng họ (fontmatch), không
    /// dùng lại font gốc.
    pub bold: Option<bool>,
    pub italic: Option<bool>,
}

/// Khoá style hiệu dụng của 1 đoạn rich: run nguồn + override đậm/nghiêng.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
struct RichKey {
    style: u16,
    bold: Option<bool>,
    italic: Option<bool>,
}

impl RichKey {
    fn of(seg: &RichSeg) -> Self {
        RichKey { style: seg.style, bold: seg.bold, italic: seg.italic }
    }
}

fn quad_to_rect(q: &PdfQuadPoints) -> Rect {
    Rect {
        left: q.left().value,
        bottom: q.bottom().value,
        right: q.right().value,
        top: q.top().value,
    }
}

// ---- Object trong Form XObject (Phase 4 iteration 4) ----
//
// File Canva/Illustrator/InDesign hay GÓI toàn bộ nội dung trang vào 1 Form
// XObject — trang chỉ có 1 object "form", chữ nằm bên trong. Để sửa được:
// duyệt PHẲNG đệ quy vào form (FPDFFormObj_CountObjects/GetObject qua
// pdfium-render), mỗi mục có "path" ([i] = cấp trang, [i,j,...] = con trong
// form) + tích ma trận form tổ tiên để quy toạ độ về trang. `index` trong
// ObjectInfo/EditOp = vị trí trong danh sách phẳng này — trang không có form
// thì trùng index trang như cũ (tương thích ngược).

/// Ma trận PDF (a,b,c,d,e,f) dạng giá trị thuần — quy ước hàng: p' = p·M.
type Mat6 = (f32, f32, f32, f32, f32, f32);

const MAT_ID: Mat6 = (1.0, 0.0, 0.0, 1.0, 0.0, 0.0);

fn mat_of(m: &PdfMatrix) -> Mat6 {
    (m.a(), m.b(), m.c(), m.d(), m.e(), m.f())
}

/// K = M rồi N (p·K = (p·M)·N).
fn mat_mul(m: Mat6, n: Mat6) -> Mat6 {
    (
        m.0 * n.0 + m.1 * n.2,
        m.0 * n.1 + m.1 * n.3,
        m.2 * n.0 + m.3 * n.2,
        m.2 * n.1 + m.3 * n.3,
        m.4 * n.0 + m.5 * n.2 + n.4,
        m.4 * n.1 + m.5 * n.3 + n.5,
    )
}

fn mat_apply(m: Mat6, x: f32, y: f32) -> (f32, f32) {
    (m.0 * x + m.2 * y + m.4, m.1 * x + m.3 * y + m.5)
}

/// AABB của rect sau biến đổi (4 góc → bao).
fn mat_rect(m: Mat6, r: &Rect) -> Rect {
    let pts = [
        mat_apply(m, r.left, r.bottom),
        mat_apply(m, r.right, r.bottom),
        mat_apply(m, r.left, r.top),
        mat_apply(m, r.right, r.top),
    ];
    Rect {
        left: pts.iter().map(|p| p.0).fold(f32::INFINITY, f32::min),
        bottom: pts.iter().map(|p| p.1).fold(f32::INFINITY, f32::min),
        right: pts.iter().map(|p| p.0).fold(f32::NEG_INFINITY, f32::max),
        top: pts.iter().map(|p| p.1).fold(f32::NEG_INFINITY, f32::max),
    }
}

/// Hệ số scale DỌC của ma trận (độ dài ảnh của vector đơn vị Y) — dùng quy
/// đổi cỡ chữ hiển thị của object trong form về không gian trang.
fn mat_vscale(m: Mat6) -> f32 {
    (m.2 * m.2 + m.3 * m.3).sqrt().max(0.01)
}

/// 1 mục trong danh sách phẳng object của trang (gồm cả con trong form).
struct FlatEntry {
    /// Địa chỉ: [i] = object cấp trang; [i, j, ...] = con lồng trong form.
    path: Vec<u16>,
    /// Tích ma trận các form tổ tiên (đưa toạ độ trong form về trang).
    acc: Mat6,
    kind: ObjectKind,
}

/// Chặn duyệt form quá sâu/quá nhiều (file lỗi/đệ quy).
const FORM_WALK_MAX_DEPTH: usize = 3;
const FORM_WALK_MAX_ENTRIES: usize = 4000;

/// Danh sách phẳng object của trang theo thứ tự vẽ, đi sâu vào Form XObject.
/// Thứ tự này là HỢP ĐỒNG giữa `list_objects` và `apply_edits` — index trong
/// EditOp tra vào đúng danh sách này.
fn collect_flat(page: &PdfPage<'_>) -> Vec<FlatEntry> {
    collect_flat_ex(page).0
}

/// Như [`collect_flat`], kèm cờ `true` nếu danh sách bị CẮT ở trần
/// `FORM_WALK_MAX_ENTRIES` (còn object chưa liệt kê).
fn collect_flat_ex(page: &PdfPage<'_>) -> (Vec<FlatEntry>, bool) {
    fn walk_form(
        form: &PdfPageXObjectFormObject<'_>,
        base: &[u16],
        acc: Mat6,
        depth: usize,
        out: &mut Vec<FlatEntry>,
        truncated: &mut bool,
    ) {
        for j in 0..form.len() {
            if out.len() >= FORM_WALK_MAX_ENTRIES {
                *truncated = true; // vòng lặp còn phần tử kế tiếp mà đã hết chỗ
                return;
            }
            let Ok(child) = form.get(j) else { continue };
            let mut path = base.to_vec();
            path.push(j as u16);
            out.push(FlatEntry {
                path: path.clone(),
                acc,
                kind: ObjectKind::from_pdfium(child.object_type()),
            });
            if depth < FORM_WALK_MAX_DEPTH {
                if let PdfPageObject::XObjectForm(f2) = &child {
                    let m = child.matrix().map(|m| mat_of(&m)).unwrap_or(MAT_ID);
                    walk_form(f2, &path, mat_mul(m, acc), depth + 1, out, truncated);
                }
            }
        }
    }

    let mut out = Vec::new();
    let mut truncated = false;
    let n = page.objects().len();
    for i in 0..n {
        if out.len() >= FORM_WALK_MAX_ENTRIES {
            truncated = true;
            break;
        }
        let Ok(obj) = page.objects().get(i) else { continue };
        let path = vec![i as u16];
        out.push(FlatEntry {
            path: path.clone(),
            acc: MAT_ID,
            kind: ObjectKind::from_pdfium(obj.object_type()),
        });
        if let PdfPageObject::XObjectForm(f) = &obj {
            let m = obj.matrix().map(|m| mat_of(&m)).unwrap_or(MAT_ID);
            walk_form(f, &path, m, 1, &mut out, &mut truncated);
        }
    }
    (out, truncated)
}

/// Trang `page_index` có nhiều object hơn mức `list_objects` liệt kê được
/// (trần 4000 mục, gồm cả con trong Form XObject) không? `true` → object vượt trần
/// KHÔNG hiện/không chọn được ở chế độ Sửa nội dung (nhưng vẫn nguyên vẹn khi lưu);
/// UI nên báo "trang quá nhiều object, chỉ hiện 4000 đầu tiên".
pub fn objects_truncated(
    pdfium: &Pdfium,
    input: &Path,
    page_index: u16,
    password: Option<&str>,
) -> Result<bool, EngineError> {
    let document = pdfium
        .load_pdf_from_file(input, password)
        .map_err(|e| EngineError::Pdfium(e.to_string()))?;
    let page = document
        .pages()
        .get(page_index)
        .map_err(|e| EngineError::Pdfium(format!("không lấy được trang {page_index}: {e}")))?;
    Ok(collect_flat_ex(&page).1)
}

/// Lấy object theo path (đi sâu vào form theo từng nấc).
fn object_at_path<'a>(page: &PdfPage<'a>, path: &[u16]) -> Result<PdfPageObject<'a>, EngineError> {
    let err = |e: PdfiumError| EngineError::Pdfium(format!("lấy object theo path: {e}"));
    let mut obj = page
        .objects()
        .get(path[0] as usize)
        .map_err(err)?;
    for &j in &path[1..] {
        let child = match &obj {
            PdfPageObject::XObjectForm(f) => f.get(j as usize).map_err(err)?,
            _ => {
                return Err(EngineError::Pdfium(
                    "path object lồng không trỏ vào form".into(),
                ))
            }
        };
        obj = child;
    }
    Ok(obj)
}

/// Dựng job phẫu thuật (formsurgery) từ path các text-child trong form, kèm
/// BẤT BIẾN kiểm đếm ở từng mức: thứ tự form/text tính từ chính `entries`
/// (thứ tự parse của PDFium) — bên lopdf đếm op trong stream phải khớp.
fn surgery_jobs(
    entries: &[FlatEntry],
    paths: &[Vec<u16>],
) -> Result<Vec<crate::formsurgery::SurgeryJob>, EngineError> {
    let siblings = |prefix: &[u16]| -> Vec<&FlatEntry> {
        entries
            .iter()
            .filter(|e| e.path.len() == prefix.len() + 1 && e.path[..prefix.len()] == *prefix)
            .collect()
    };
    let mut jobs = Vec::new();
    for path in paths {
        let k = path.len() - 1;
        let mut chain = Vec::new();
        for level in 0..k {
            let prefix = &path[..level];
            let sib = siblings(prefix);
            let forms: Vec<u16> = sib
                .iter()
                .filter(|e| e.kind == ObjectKind::XObjectForm)
                .map(|e| e.path[level])
                .collect();
            if !forms.contains(&path[level]) {
                return Err(EngineError::Pdfium("path phẫu thuật không đi qua form".into()));
            }
            let ord = forms.iter().filter(|&&c| c < path[level]).count();
            chain.push((ord, forms.len()));
        }
        let prefix = &path[..k];
        let sib = siblings(prefix);
        let texts: Vec<u16> = sib
            .iter()
            .filter(|e| e.kind == ObjectKind::Text)
            .map(|e| e.path[k])
            .collect();
        if !texts.contains(&path[k]) {
            return Err(EngineError::Pdfium("path phẫu thuật không trỏ vào text".into()));
        }
        let ord = texts.iter().filter(|&&c| c < path[k]).count();
        jobs.push(crate::formsurgery::SurgeryJob {
            chain,
            expected_texts: texts.len(),
            delete_ordinals: vec![ord],
        });
    }
    Ok(jobs)
}

/// "MỞ GÓI" mọi Form XObject cấp trang thành object cấp trang: rút từng con
/// khỏi form (`FPDFFormObj_RemoveObject` — cần feature pdfium_7350), nhân ma
/// trận form vào con, chèn lại vào TRANG, xoá form rỗng. Hiển thị y hệt,
/// nhưng mọi object thành cấp trang — điều kiện để SỬA được.
///
/// Vì sao bắt buộc: PDFium hiện KHÔNG ghi lại được stream của form —
/// `CPDF_PageContentManager` chỉ biết key /Contents (trang), còn form là
/// stream tự thân → mọi "regenerate" nội dung form rơi vào key /Contents vô
/// nghĩa trên dict form, stream thật giữ nguyên. Đã kiểm chứng bằng test
/// round-trip 3 vòng CI + đọc source cpdf_pagecontentmanager.cpp.
///
/// Form lồng form: lặp tối đa 4 vòng (con là form sẽ thành cấp trang rồi
/// được mở tiếp). Trả về số form đã mở; 0 = trang không có form (KHÔNG ghi
/// `output`).
pub fn flatten_form_xobjects(
    pdfium: &Pdfium,
    input: &Path,
    page_index: u16,
    output: &Path,
    password: Option<&str>,
) -> Result<usize, EngineError> {
    // Mở gói form kết thúc bằng `regenerate_content()` — trên trang vẽ chữ
    // bằng font Type3, PDFium dựng lại content stream làm MẤT SẠCH chữ đó
    // (xem `apply_edits`). Đây là bước chuẩn bị trước khi sửa nên không báo
    // lỗi: chỉ bỏ qua (trả 0, không ghi `output`) để file gốc còn nguyên.
    if crate::tounicode::page_or_form_uses_type3_font(input, page_index) {
        return Ok(0);
    }
    let mut document = pdfium
        .load_pdf_from_file(input, password)
        .map_err(|e| EngineError::Pdfium(e.to_string()))?;
    let err = |e: PdfiumError| EngineError::Pdfium(format!("mở gói form: {e}"));

    let mut flattened = 0usize;
    {
        let mut page = document
            .pages()
            .get(page_index)
            .map_err(|e| EngineError::Pdfium(format!("không lấy được trang {page_index}: {e}")))?;
        page.set_content_regeneration_strategy(PdfPageContentRegenerationStrategy::Manual);

        for _round in 0..4 {
            let n = page.objects().len();
            let mut form_idxs: Vec<usize> = Vec::new();
            for i in 0..n {
                if let Ok(o) = page.objects().get(i) {
                    if matches!(o, PdfPageObject::XObjectForm(_)) {
                        form_idxs.push(i);
                    }
                }
            }
            if form_idxs.is_empty() {
                break;
            }
            // Duyệt NGƯỢC: xoá form không làm lệch index các form đứng trước.
            for &fi in form_idxs.iter().rev() {
                let fm = {
                    let o = page.objects().get(fi).map_err(err)?;
                    o.matrix().map_err(err)?
                };
                // Rút từng con (luôn con 0) → nhân ma trận form → chèn vào trang
                // (chèn ở CUỐI nên không lệch index form đang xử lý).
                loop {
                    let mut child = {
                        let mut parent = page.objects().get(fi).map_err(err)?;
                        let form = match &mut parent {
                            PdfPageObject::XObjectForm(f) => f,
                            _ => break,
                        };
                        if form.is_empty() {
                            break;
                        }
                        let c = form.get(0).map_err(err)?;
                        form.remove_object(c).map_err(err)?
                    };
                    child.apply_matrix(fm).map_err(err)?;
                    page.objects_mut().add_object(child).map_err(err)?;
                }
                let removed =
                    page.objects_mut().remove_object_at_index(fi).map_err(err)?;
                // Bẫy Drop quen thuộc: object đã tách khỏi trang → forget.
                std::mem::forget(removed);
                flattened += 1;
            }
        }
        if flattened > 0 {
            page.regenerate_content().map_err(err)?;
        }
    }
    if flattened > 0 {
        document
            .save_to_file(output)
            .map_err(|e| EngineError::Pdfium(format!("lưu file: {}", crate::pdfium_msg(&e))))?;
    }
    Ok(flattened)
}

/// Cỡ chữ HIỂN THỊ của text object (đã tính matrix của chính nó, chưa nhân form
/// tổ tiên). `PdfPageTextObject::scaled_font_size()` của pdfium-render nhân với
/// `matrix.d` — chữ xoay 90°/270° (d = 0) ra cỡ 0 (panel hiện 0, đổi cỡ bị bỏ
/// qua), xoay 45° ra 0.71× cỡ thật. Chiều cao thật = diện tích hình bình hành
/// (|ad − bc|) chia độ dài vectơ ngang (a,b): đúng với xoay, scale đều, Tz
/// (a ≠ d) và nghiêng; dương theo quy ước (callers vốn đã .abs()).
fn text_scaled_size(t: &PdfPageTextObject<'_>) -> f32 {
    let u = t.unscaled_font_size().value;
    let Ok(m) = t.matrix() else { return u };
    let (a, b, c, d) = (m.a(), m.b(), m.c(), m.d());
    let hx = (a * a + b * b).sqrt();
    let k = if hx > 1e-6 { (a * d - b * c).abs() / hx } else { (c * c + d * d).sqrt() };
    u * k
}

/// Kiểu chữ (đậm/nghiêng) của 1 text object, tổng hợp từ weight, italic-angle
/// và tên font. Family lấy từ `name()` (BaseFont khai báo trong PDF) — với
/// font KHÔNG nhúng, `family()` trả tên font stub nội bộ của PDFium ("Chrom
/// Sans OTF") chứ không phải font thật, nên chỉ dùng làm fallback.
fn text_object_style(t: &PdfPageTextObject) -> (String, bool, bool) {
    let raw_name = t.font().name();
    let family_src = if raw_name.trim().is_empty() {
        t.font().family()
    } else {
        raw_name
    };
    let (family, name_bold, name_italic) = fontmatch::clean_font_name(&family_src);
    let weight_bold = matches!(
        t.font().weight(),
        Ok(PdfFontWeight::Weight600)
            | Ok(PdfFontWeight::Weight700Bold)
            | Ok(PdfFontWeight::Weight800)
            | Ok(PdfFontWeight::Weight900)
    ) || matches!(t.font().weight(), Ok(PdfFontWeight::Custom(v)) if v >= 600);
    let angle_italic = t.font().italic_angle().map(|a| a != 0).unwrap_or(false);

    let mut bold = weight_bold || name_bold;
    let mut italic = angle_italic || name_italic;
    // Fallback: nhiều file không khai weight trong descriptor và tên không
    // chứa "Bold"/"Italic" → đọc thẳng từ bytes font nhúng (OS/2 usWeightClass
    // / fsSelection, kể cả khi subset đã vứt OS/2 thì còn head.macStyle).
    if (!bold || !italic) && t.font().is_embedded().unwrap_or(false) {
        if let Ok(bytes) = t.font().data() {
            let (data_bold, data_italic) = fontmatch::style_from_font_bytes(&bytes);
            bold = bold || data_bold;
            italic = italic || data_italic;
        }
    }
    (family, bold, italic)
}

/// Liệt kê các page object của 1 trang để UI vẽ overlay chỉnh sửa.
/// Bytes font NHÚNG của 1 text object (sau giải nén). UI nạp vào WebView qua
/// FontFace để ô sửa hiển thị ĐÚNG font tài liệu: máy người dùng thường thiếu
/// font (NotoSansMono-Bold rơi về Consolas nét mảnh → trông như "mất in
/// đậm"). `object_index` = index PHẲNG như list_objects (vào được cả run
/// trong Form XObject).
pub fn font_data(
    pdfium: &Pdfium,
    input: &Path,
    page_index: u16,
    object_index: u16,
    password: Option<&str>,
) -> Result<Vec<u8>, EngineError> {
    let document = pdfium
        .load_pdf_from_file(input, password)
        .map_err(|e| EngineError::Pdfium(e.to_string()))?;
    let page = document
        .pages()
        .get(page_index)
        .map_err(|e| EngineError::Pdfium(format!("không lấy được trang {page_index}: {e}")))?;
    let entries = collect_flat(&page);
    let entry = entries
        .get(object_index as usize)
        .ok_or_else(|| EngineError::Pdfium(format!("object {object_index} ngoài phạm vi")))?;
    let obj = object_at_path(&page, &entry.path)?;
    let t = obj
        .as_text_object()
        .ok_or_else(|| EngineError::Pdfium("object không phải text".into()))?;
    let data = t
        .font()
        .data()
        .map_err(|e| EngineError::Pdfium(format!("không đọc được font nhúng: {e}")))?;
    if data.is_empty() {
        return Err(EngineError::Pdfium("font không nhúng trong file".into()));
    }
    // Subset PDF hay thiếu bảng OS/2 và mang cmap (1,0) OTS không hỗ trợ →
    // FontFace của WebView từ chối. Vá: thêm OS/2 (cờ đậm/nghiêng cho
    // fsSelection/usWeightClass) + dựng cmap (3,1) format 4; mã tuỳ biến
    // (chữ Việt trong subset LibreOffice) giải nghĩa qua /ToUnicode.
    let (_, bold, italic) = text_object_style(t);
    let raw_name = t.font().name();
    let fname = if raw_name.trim().is_empty() { t.font().family() } else { raw_name };
    let mapping = crate::tounicode::font_mapping(input, page_index, &fname);
    Ok(crate::fontfix::web_compatible_font(&data, bold, italic, mapping.as_ref()))
}

/// Ghi ảnh gốc (điểm ảnh thô) của image object `object_index` (index PHẲNG)
/// ra file PNG `output` — Foxit "Lưu ảnh thành...". Trả về (rộng, cao) px.
pub fn extract_image(
    pdfium: &Pdfium,
    input: &Path,
    page_index: u16,
    object_index: u16,
    output: &Path,
    password: Option<&str>,
) -> Result<(u32, u32), EngineError> {
    let document = pdfium
        .load_pdf_from_file(input, password)
        .map_err(|e| EngineError::Pdfium(e.to_string()))?;
    let page = document
        .pages()
        .get(page_index)
        .map_err(|e| EngineError::Pdfium(format!("không lấy được trang {page_index}: {e}")))?;
    let entries = collect_flat(&page);
    let entry = entries
        .get(object_index as usize)
        .ok_or_else(|| EngineError::Pdfium(format!("object {object_index} ngoài phạm vi")))?;
    let obj = object_at_path(&page, &entry.path)?;
    editobj::save_image_png(&obj, output)
}

pub fn list_objects(
    pdfium: &Pdfium,
    input: &Path,
    page_index: u16,
    password: Option<&str>,
) -> Result<Vec<ObjectInfo>, EngineError> {
    let document = pdfium
        .load_pdf_from_file(input, password)
        .map_err(|e| EngineError::Pdfium(e.to_string()))?;
    let page = document
        .pages()
        .get(page_index)
        .map_err(|e| EngineError::Pdfium(format!("không lấy được trang {page_index}: {e}")))?;

    // Danh sách PHẲNG (đi sâu vào Form XObject) — index = vị trí trong list.
    let entries = collect_flat(&page);
    // Form nào có con được liệt kê → expanded (UI bỏ khung của form đó).
    let mut parents_with_children: HashSet<Vec<u16>> = HashSet::new();
    for e in &entries {
        if e.path.len() > 1 {
            parents_with_children.insert(e.path[..e.path.len() - 1].to_vec());
        }
    }

    let mut out = Vec::new();
    // Cache kiểu chữ theo tên font: fallback đậm/nghiêng phải đọc bytes font
    // nhúng — file Word xuất hay có 200+ run chung vài font, không đọc lại.
    let mut style_cache: HashMap<String, (String, bool, bool)> = HashMap::new();
    let n_images = entries.iter().filter(|e| e.kind == ObjectKind::Image).count();
    for (flat, entry) in entries.iter().enumerate() {
        let mut info = ObjectInfo {
            index: flat as u16,
            kind: entry.kind,
            rect: Rect { left: 0.0, bottom: 0.0, right: 0.0, top: 0.0 },
            nested: entry.path.len() > 1,
            expanded: parents_with_children.contains(&entry.path),
            text: None,
            font_name: None,
            font_family: None,
            font_bold: None,
            font_italic: None,
            font_embedded: None,
            font_size: None,
            color: None,
            stroke_color: None,
            fill_color: None,
            stroke_width: None,
            opacity: None,
            rotation: None,
            image_px: None,
        };
        // Không resolve được vẫn giữ 1 chỗ trong list — index phải khớp vị trí.
        let Ok(object) = object_at_path(&page, &entry.path) else {
            out.push(info);
            continue;
        };
        if let Ok(q) = object.bounds() {
            info.rect = mat_rect(entry.acc, &quad_to_rect(&q));
        }
        if matches!(entry.kind, ObjectKind::Text | ObjectKind::Image | ObjectKind::Path) {
            // Đo độ đục ảnh cần render ảnh — chỉ làm với trang ít ảnh (≤ 12).
            let doc_for_style = if n_images <= 12 { Some(&document) } else { None };
            let st = editobj::object_style(&object, entry.acc, doc_for_style);
            info.stroke_color = st.stroke_color;
            info.fill_color = st.fill_color;
            info.stroke_width = st.stroke_width;
            info.opacity = st.opacity;
            info.rotation = st.rotation;
            info.image_px = st.image_px;
        }
        if let Some(t) = object.as_text_object() {
            let raw_name = t.font().name();
            // Tên rỗng không cache được (nhiều font khác nhau cùng key "").
            let (family, bold, italic) = if raw_name.trim().is_empty() {
                text_object_style(t)
            } else {
                match style_cache.get(&raw_name) {
                    Some(s) => s.clone(),
                    None => {
                        let s = text_object_style(t);
                        style_cache.insert(raw_name.clone(), s.clone());
                        s
                    }
                }
            };
            info.text = Some(t.text());
            info.font_name = Some(raw_name);
            info.font_family = Some(family);
            info.font_bold = Some(bold);
            info.font_italic = Some(italic);
            info.font_embedded = t.font().is_embedded().ok();
            // Cỡ hiển thị = cỡ đã scale của run × scale dọc của form chứa nó.
            // .abs(): pdfium-render lấy scale = matrix.d CÓ DẤU — file Canva
            // dùng hệ toạ độ lật (d<0) làm cỡ chữ ÂM, vỡ mọi công thức phía sau.
            info.font_size = Some((text_scaled_size(t) * mat_vscale(entry.acc)).abs());
            info.color = t
                .fill_color()
                .ok()
                .map(|c| [c.red(), c.green(), c.blue(), c.alpha()]);
        }
        out.push(info);
    }
    Ok(out)
}

/// Key nhận diện 1 font thay thế cần nạp: (family chuẩn hoá — rỗng = font mặc
/// định, đậm, nghiêng). Builtin base-14 dùng prefix "b14:" trong family.
type FontKey = (String, bool, bool);

/// Nguồn font cần nạp vào document ở pha (B).
enum FontLoad {
    /// Nhúng TTF/OTF từ bytes (font hệ thống hoặc copy font nhúng gốc).
    Bytes(Vec<u8>),
    /// Font chuẩn base-14 của PDF — KHÔNG nhúng, BaseFont giữ tên chuẩn.
    Builtin(PdfFontBuiltin),
}

/// Map family (đã chuẩn hoá) + kiểu chữ → font chuẩn base-14 tương ứng, nếu
/// family là (hoặc metric-compatible với) một trong Helvetica/Times/Courier.
fn builtin_for(family_key: &str, bold: bool, italic: bool) -> Option<PdfFontBuiltin> {
    use PdfFontBuiltin::*;
    let group = if matches!(family_key, "helvetica" | "helveticaneue" | "arial") {
        0
    } else if matches!(family_key, "times" | "timesroman" | "timesnewroman") {
        1
    } else if matches!(family_key, "courier" | "couriernew") {
        2
    } else {
        return None;
    };
    Some(match (group, bold, italic) {
        (0, false, false) => Helvetica,
        (0, true, false) => HelveticaBold,
        (0, false, true) => HelveticaOblique,
        (0, true, true) => HelveticaBoldOblique,
        (1, false, false) => TimesRoman,
        (1, true, false) => TimesBold,
        (1, false, true) => TimesItalic,
        (1, true, true) => TimesBoldItalic,
        (_, false, false) => Courier,
        (_, true, false) => CourierBold,
        (_, false, true) => CourierOblique,
        (_, true, true) => CourierBoldOblique,
    })
}

/// Font để VẼ các dòng reflow mới.
enum ReflowFont {
    /// Dùng lại CHÍNH font object gốc của PDF (không nạp lại) — giữ nguyên
    /// glyph + mapping charcode gốc. Đường ưu tiên với font nhúng: PDFium
    /// `FPDFText_LoadFont` nạp lại font subset (Word xuất) hay map dấu cách
    /// ra .notdef (□), còn font object gốc thì không. Chỉ chọn sau khi probe
    /// round-trip toàn bộ text thành công.
    Original(PdfFontToken),
    /// Font nạp mới (nhúng lại bytes / base-14 / hệ thống) theo key trong
    /// bảng `tokens`.
    Loaded(FontKey),
}

/// Cỡ chữ 1 dòng gốc (theo baseline, trên→dưới): Tf unscaled + cỡ hiển thị.
#[derive(Clone, Copy)]
struct LineStyle {
    tf: f32,
    scaled: f32,
}

/// Kế hoạch reflow 1 đoạn, dựng ở pha (A) từ hình học các run gốc.
struct ReflowPlan {
    /// Run text hợp lệ sẽ bị thay (đã sort, dedup).
    indices: Vec<u16>,
    /// Font vẽ các dòng mới.
    draw_font: ReflowFont,
    /// Bytes để ĐO bề rộng (hmtx) — có thể khác font vẽ (vd base-14 đo bằng
    /// font metric-compatible). None = xấp xỉ 0.5em/ký tự.
    measure_bytes: Option<Vec<u8>>,
    /// Khối: lề trái + bề rộng bẻ dòng (điểm PDF).
    left: f32,
    width: f32,
    /// Khối gốc căn giữa → dòng mới đặt x = tâm khối − w/2.
    centered: bool,
    /// Khối gốc căn PHẢI (mọi dòng thẳng mép phải, có dòng thụt trái) → dòng
    /// mới đặt x = mép phải − w (giữ căn phải sau khi sửa, như Foxit).
    right_aligned: bool,
    /// Baseline dòng đầu (y của gốc text) + khoảng cách baseline giữa các dòng.
    first_baseline: f32,
    line_advance: f32,
    /// Phần tuyến tính matrix của run neo (giữ scale/nghiêng khi tạo dòng mới).
    linear: (f32, f32, f32, f32),
    /// Cỡ Tf cho object mới (unscaled) + cỡ hiển thị (để đo) của run neo —
    /// fallback khi dòng không có style riêng.
    tf: f32,
    scaled: f32,
    /// Cỡ chữ TỪNG DÒNG GỐC (trên→dưới) — dòng cứng thứ i của text mới giữ
    /// đúng cỡ dòng gốc thứ i (tiêu đề 22.5/20pt không bị ép về 1 cỡ).
    line_styles: Vec<LineStyle>,
    color: PdfColor,
    /// Reflow NHIỀU STYLE: các dòng cứng theo đoạn + bảng style đã resolve
    /// (khoá theo run nguồn + override đậm/nghiêng của đoạn).
    rich: Option<(Vec<Vec<RichSeg>>, HashMap<RichKey, RichStyle>)>,
    /// Khối OCR (mọi run là text ẨN trên ảnh scan): bbox vùng chữ cũ — vẽ
    /// rect TRẮNG che ảnh rồi vẽ text mới HIỆN màu đen.
    ocr_cover: Option<Rect>,
}

/// Style đã resolve cho 1 đoạn rich: font vẽ + bytes đo + màu + cỡ.
struct RichStyle {
    draw: ReflowFont,
    measure: Option<Vec<u8>>,
    color: PdfColor,
    tf: f32,
    scaled: f32,
}

/// Probe: font `token` có ghi được `text` tròn trịa qua PDFium không?
/// Tạo text object nháp → đọc lại → xoá ngay (mem::forget vì object đã
/// thuộc trang). Bắt được các case PDFium âm thầm vứt ký tự (dấu cách với
/// font subset nạp lại, chữ ngoài ToUnicode...).
fn probe_font_roundtrip(page: &mut PdfPage<'_>, token: PdfFontToken, text: &str) -> bool {
    let probe: String = text.chars().map(|c| if c == '\n' { ' ' } else { c }).collect();
    let ok = match page.objects_mut().create_text_object(
        PdfPoints::ZERO,
        PdfPoints::ZERO,
        &probe,
        token,
        PdfPoints::new(10.0),
    ) {
        Ok(obj) => obj.as_text_object().map(|t| t.text() == probe).unwrap_or(false),
        Err(_) => return false,
    };
    let idx = page.objects().len().saturating_sub(1);
    match page.objects_mut().remove_object_at_index(idx as usize) {
        Ok(removed) => std::mem::forget(removed),
        Err(_) => return false,
    }
    ok
}

/// Cách xử lý 1 op SetText, quyết định ở pha lập kế hoạch.
enum SetTextMode {
    /// Giữ nguyên font gốc — sửa text/cỡ/màu ngay trên object.
    InPlace,
    /// Phải thay font (glyph thiếu hoặc người dùng đổi family/kiểu) — xoá và
    /// tạo lại object với font `key`.
    Substitute(FontKey),
}

/// Op sửa nhắm vào object TRONG Form XObject → lỗi rõ ràng: PDFium không ghi
/// lại được stream form, mọi sửa trong form là vô nghĩa. UI phải "mở gói"
/// trang bằng `flatten_form_xobjects` trước khi sửa (loadEditPage tự làm).
fn nested_target_err() -> EngineError {
    EngineError::Pdfium(
        "object nằm trong Form XObject — trang chưa được mở gói (flatten) trước khi sửa".into(),
    )
}

/// Dữ liệu chụp lại từ 1 object trước khi xoá để tạo lại bản thay thế.
struct Captured {
    matrix: PdfMatrix,
    unscaled_font_size: f32,
    scaled_font_size: f32,
    color: PdfColor,
    rect: Rect,
}

/// Chọn font thay thế cho (family mong muốn, kiểu chữ, text cần hiển thị):
/// font hệ thống cùng họ nếu có + đủ glyph, ngược lại font mặc định.
fn resolve_substitute_font(
    family: &str,
    bold: bool,
    italic: bool,
    text: &str,
) -> Result<(FontKey, Vec<u8>), EngineError> {
    if !family.trim().is_empty() {
        if let Some(bytes) = fontmatch::find_family_font_bytes(family, bold, italic) {
            if fontmatch::coverage_ok(&bytes, text) {
                return Ok(((fontmatch::normalize_key(family), bold, italic), bytes));
            }
        }
    }
    // Font mặc định (Noto/Arial) KHÔNG có glyph CJK — dùng nó cho chữ Nhật/
    // Trung/Hàn thì PDFium ghi ra .notdef và chữ biến mất. `..._covering` thử
    // tiếp font phủ rộng của hệ điều hành trước khi chịu thua.
    let bytes = crate::annot::find_font_bytes_covering(text, bold, italic).ok_or_else(|| {
        EngineError::Pdfium("không tìm được font hệ thống để sửa/thêm chữ".into())
    })?;
    // Key kèm kích thước font để 2 đoạn chữ khác hệ chữ viết (Latin vs CJK)
    // trong cùng một lô sửa không dùng chung nhầm một font đã nạp.
    let key = format!("\u{1}{}", bytes.len());
    Ok(((key, bold, italic), bytes))
}

/// File tạm tự xoá khi ra khỏi phạm vi (kể cả đường lỗi `?`).
struct TempFile(Option<std::path::PathBuf>);

impl Drop for TempFile {
    fn drop(&mut self) {
        if let Some(p) = &self.0 {
            let _ = std::fs::remove_file(p);
        }
    }
}

/// Góc /Rotate của trang (0/90/180/270) — dùng xoay ngược object mới tạo (AddText,
/// AddImageDisplay) cho khớp hướng người dùng nhìn.
fn page_rotation_degrees(page: &PdfPage<'_>) -> f32 {
    match page.rotation() {
        Ok(PdfPageRenderRotation::Degrees90) => 90.0,
        Ok(PdfPageRenderRotation::Degrees180) => 180.0,
        Ok(PdfPageRenderRotation::Degrees270) => 270.0,
        _ => 0.0,
    }
}

/// Áp danh sách `ops` lên trang `page_index` của `input`, ghi ra `output`.
/// Không sửa `input`.
///
/// Trình tự: (A) lập kế hoạch font cho SetText/AddText (đọc trang lần 1) →
/// (B) nạp các font thay thế cần thiết vào document → (C) áp thay đổi (đọc
/// trang lần 2): Transform in-place → SetText in-place (giữ font gốc) → chụp
/// dữ liệu object sắp thay → xoá theo index GIẢM DẦN → thêm bản thay thế →
/// thêm object mới → regenerate → lưu.
pub fn apply_edits(
    pdfium: &Pdfium,
    input: &Path,
    page_index: u16,
    ops: &[EditOp],
    output: &Path,
    password: Option<&str>,
) -> Result<(), EngineError> {
    // ---- CHẶN SỚM: trang vẽ chữ bằng font Type3 ----
    // PDFium dựng lại content stream khi một object CÓ SẴN bị đụng tới, mà bộ
    // sinh của nó không ghi lại được lệnh vẽ chữ Type3 → toàn bộ chữ Type3
    // của trang biến mất nhưng hàm vẫn báo lưu thành công (gặp ở mọi file CJK
    // do Chrome/Edge "In ra PDF" sinh ra, và ở LaTeX font bitmap). Thà báo lỗi
    // rõ ràng còn hơn ghi đè bằng file đã mất chữ. Op CHỈ THÊM object mới ghi
    // ra content stream riêng nên vẫn an toàn.
    let touches_existing = ops.iter().any(|o| {
        !matches!(
            o,
            EditOp::AddText { .. }
                | EditOp::AddImage { .. }
                | EditOp::AddImageDisplay { .. }
                | EditOp::AddShape(_)
        )
    });
    if touches_existing && crate::tounicode::page_or_form_uses_type3_font(input, page_index) {
        return Err(EngineError::Pdfium(
            "trang này vẽ chữ bằng font Type3 (thường gặp ở PDF in từ Chrome/Edge có chữ Trung–Nhật–Hàn): \
             sửa nội dung sẵn có sẽ làm mất toàn bộ chữ đó, nên đã dừng để giữ nguyên file. \
             Bạn vẫn có thể THÊM chữ/ảnh/hình mới vào trang."
                .into(),
        ));
    }

    // Sắp lớp (Arrange) trên trang NHIỀU content stream: PDFium ghi lại object
    // theo thứ tự danh sách nhưng TRONG từng stream → gộp về 1 stream trước
    // (file tạm, ngữ nghĩa y hệt), nếu không object ở stream sau luôn nằm trên.
    let merged = TempFile(if ops.iter().any(|o| matches!(o, EditOp::Arrange { .. })) {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let tmp = std::env::temp_dir()
            .join(format!("ff_zorder_{}_{nanos}.pdf", std::process::id()));
        if editobj::merge_page_contents(input, page_index, &tmp)? { Some(tmp) } else { None }
    } else {
        None
    });
    let input: &Path = merged.0.as_deref().unwrap_or(input);
    let mut document = pdfium
        .load_pdf_from_file(input, password)
        .map_err(|e| EngineError::Pdfium(e.to_string()))?;

    let err = |e: PdfiumError| EngineError::Pdfium(format!("sửa nội dung: {e}"));

    // ---- (A) Lập kế hoạch font (mượn trang lần 1, chỉ đọc) ----
    let mut set_text_modes: HashMap<usize, SetTextMode> = HashMap::new();
    let mut add_text_keys: HashMap<usize, FontKey> = HashMap::new();
    let mut reflow_plans: HashMap<usize, ReflowPlan> = HashMap::new();
    let mut font_needed: HashMap<FontKey, FontLoad> = HashMap::new();
    // Danh sách PHẲNG object (gồm cả con trong Form XObject) — index của mọi
    // op tra vào đây; dùng chung cho cả pha (A) lẫn (C). Probe font ở pha A
    // chỉ thêm+xoá object nháp ở CUỐI trang nên không làm lệch index.
    let entries: Vec<FlatEntry>;
    // Run TRONG form bị thay (path) + rect của chúng + kích thước trang —
    // phục vụ pha phẫu thuật (A2) và cổng an toàn so render cuối hàm.
    let nested_removals: Vec<Vec<u16>>;
    let mut nested_excl: Vec<Rect> = Vec::new();
    let page_dims: (f32, f32);
    {
        let mut page = document
            .pages()
            .get(page_index)
            .map_err(|e| EngineError::Pdfium(format!("không lấy được trang {page_index}: {e}")))?;
        // Pha A chỉ đọc + probe font (tạo/xoá object nháp) — không đụng content.
        page.set_content_regeneration_strategy(PdfPageContentRegenerationStrategy::Manual);
        entries = collect_flat(&page);
        let valid = |i: u16| (i as usize) < entries.len();

        for (opi, op) in ops.iter().enumerate() {
            match op {
                EditOp::SetText { index, text, font_family, bold, italic, .. } => {
                    if !valid(*index) {
                        continue;
                    }
                    if entries[*index as usize].path.len() > 1 {
                        return Err(nested_target_err());
                    }
                    let obj = object_at_path(&page, &entries[*index as usize].path)?;
                    let t = match obj.as_text_object() {
                        Some(t) => t,
                        None => continue, // không phải text → bỏ qua op
                    };
                    let (cur_family, cur_bold, cur_italic) = text_object_style(t);
                    let target_bold = bold.unwrap_or(cur_bold);
                    let target_italic = italic.unwrap_or(cur_italic);
                    let style_change = target_bold != cur_bold || target_italic != cur_italic;
                    let family_change = font_family.as_deref().map_or(false, |f| {
                        !f.trim().is_empty()
                            && fontmatch::normalize_key(f) != fontmatch::normalize_key(&cur_family)
                    });

                    let mode = if !style_change && !family_change {
                        let old_text = t.text();
                        let old_chars: HashSet<char> = old_text.chars().collect();
                        let new_covered_by_old = text
                            .chars()
                            .all(|c| c.is_control() || old_chars.contains(&c));
                        // Font KHÔNG nhúng (base-14 Helvetica/Times...): viewer nào
                        // cũng tự thay bằng font hệ thống đủ Latin → re-encode text
                        // ASCII tại chỗ chắc chắn an toàn, BaseFont khai báo giữ
                        // nguyên trong file (đúng hành vi Foxit với base-14).
                        let non_embedded = !t.font().is_embedded().unwrap_or(true);
                        let ascii_only = text
                            .chars()
                            .all(|c| c.is_control() || (' '..='~').contains(&c));
                        if *text == old_text || new_covered_by_old {
                            SetTextMode::InPlace
                        } else if non_embedded && ascii_only {
                            SetTextMode::InPlace
                        } else if !non_embedded
                            && t
                                .font()
                                .data()
                                .ok()
                                .map_or(false, |bytes| fontmatch::coverage_ok(&bytes, text))
                        {
                            // Tầng coverage CHỈ cho font NHÚNG: với font không
                            // nhúng, PDFium (bản mới) trả bytes của font HỆ THỐNG
                            // thay thế — phủ đủ glyph không có nghĩa font object
                            // trong PDF (simple font WinAnsi) mã hoá được text
                            // mới; set_text khi đó ra charcode rác (ÿ).
                            SetTextMode::InPlace
                        } else {
                            let (key, bytes) = resolve_substitute_font(
                                &cur_family,
                                target_bold,
                                target_italic,
                                text,
                            )?;
                            font_needed.entry(key.clone()).or_insert(FontLoad::Bytes(bytes));
                            SetTextMode::Substitute(key)
                        }
                    } else {
                        let family = font_family
                            .clone()
                            .filter(|f| !f.trim().is_empty())
                            .unwrap_or(cur_family);
                        let (key, bytes) =
                            resolve_substitute_font(&family, target_bold, target_italic, text)?;
                        font_needed.entry(key.clone()).or_insert(FontLoad::Bytes(bytes));
                        SetTextMode::Substitute(key)
                    };
                    set_text_modes.insert(opi, mode);
                }
                EditOp::AddText { text, font_family, bold, italic, .. } => {
                    let family = font_family.clone().unwrap_or_default();
                    let (key, bytes) = resolve_substitute_font(&family, *bold, *italic, text)?;
                    font_needed.entry(key.clone()).or_insert(FontLoad::Bytes(bytes));
                    add_text_keys.insert(opi, key);
                }
                EditOp::ReflowText { indices, text, rich } => {
                    // Run text hợp lệ của khối (sort + dedup).
                    let mut idxs: Vec<u16> = indices.iter().copied().filter(|i| valid(*i)).collect();
                    idxs.sort_unstable();
                    idxs.dedup();
                    // Hình học từng run: gốc text (e,f của matrix) + bounds.
                    struct RunGeo {
                        idx: u16,
                        f: f32,
                        left: f32,
                        right: f32,
                        tf: f32,
                        scaled: f32,
                    }
                    // Mọi toạ độ/cỡ quy về KHÔNG GIAN TRANG (run trong form
                    // nhân thêm ma trận form) — layout khối tính đúng chỗ.
                    let geo_of = |page: &PdfPage<'_>, i: u16| -> Result<Option<RunGeo>, EngineError> {
                        let entry = &entries[i as usize];
                        let obj = object_at_path(page, &entry.path)?;
                        let Some(t) = obj.as_text_object() else {
                            return Ok(None);
                        };
                        let vs = mat_vscale(entry.acc);
                        // .abs(): matrix lật (Canva) cho cỡ ÂM — chuẩn hoá dương.
                        let (tf, scaled) = (
                            t.unscaled_font_size().value.abs(),
                            (text_scaled_size(t) * vs).abs(),
                        );
                        let m = obj.matrix().map_err(err)?;
                        let (_, fy) = mat_apply(entry.acc, m.e(), m.f());
                        let b_raw = obj.bounds().map(|q| quad_to_rect(&q)).unwrap_or(Rect {
                            left: m.e(),
                            bottom: m.f(),
                            right: m.e(),
                            top: m.f(),
                        });
                        let b = mat_rect(entry.acc, &b_raw);
                        Ok(Some(RunGeo { idx: i, f: fy, left: b.left, right: b.right, tf, scaled }))
                    };
                    let mut geos: Vec<RunGeo> = Vec::new();
                    for &i in &idxs {
                        if let Some(g) = geo_of(&page, i)? {
                            geos.push(g);
                        }
                    }
                    if geos.is_empty() {
                        continue;
                    }

                    // NỞ danh sách run theo bbox khối (an toàn — chống sót): PDF từ
                    // Word hay cắt 1 dòng thành run theo TỪNG TỪ/KÝ TỰ xen run rỗng,
                    // bbox chữ có dấu tụt thấp — UI có thể sót vài run. Mọi text
                    // object có TÂM nằm trong bbox khối (nới 2pt) đều thuộc khối →
                    // đưa hết vào để xoá sạch, không còn chữ cũ đè dưới chữ mới.
                    {
                        // Rect trang của 1 entry text (None nếu không phải text).
                        let text_rect = |i: u16| -> Option<Rect> {
                            let entry = &entries[i as usize];
                            if entry.kind != ObjectKind::Text {
                                return None;
                            }
                            let obj = object_at_path(&page, &entry.path).ok()?;
                            obj.bounds().ok().map(|q| mat_rect(entry.acc, &quad_to_rect(&q)))
                        };
                        let mut bb = Rect {
                            left: f32::INFINITY,
                            bottom: f32::INFINITY,
                            right: f32::NEG_INFINITY,
                            top: f32::NEG_INFINITY,
                        };
                        for &i in &idxs {
                            if let Some(r) = text_rect(i) {
                                bb.left = bb.left.min(r.left);
                                bb.bottom = bb.bottom.min(r.bottom);
                                bb.right = bb.right.max(r.right);
                                bb.top = bb.top.max(r.top);
                            }
                        }
                        // Nới DỌC rộng hơn ngang: dấu tiếng Việt (ngã của Ễ…)
                        // nhiều file (Canva) vẽ bằng op riêng nằm TRÊN cap —
                        // tâm ngoài bbox +2pt → sót lại dấu lơ lửng sau sửa.
                        // NHƯNG vùng nở 8pt chỉ được nuốt op NHỎ (mảnh dấu
                        // thấp hơn hẳn chữ): với giãn dòng sát (~1.25×) tâm
                        // run của DÒNG KỀ cũng lọt vào bbox+8pt — nuốt nhầm
                        // cả dòng trên làm khối vẽ lại trồi lên 1 dòng, đè
                        // chữ (bug "lưu xong đè text khác"). Op cao cỡ chữ
                        // thường phải có tâm trong bbox LÕI mới bị nuốt.
                        let pad_x = 2.0;
                        let pad_y = 8.0;
                        let h_med = {
                            let mut hs: Vec<f32> = idxs
                                .iter()
                                .filter_map(|&i| text_rect(i))
                                .map(|r| r.top - r.bottom)
                                .filter(|h| *h > 0.1)
                                .collect();
                            hs.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
                            if hs.is_empty() { 0.0 } else { hs[hs.len() / 2] }
                        };
                        for i in 0..entries.len() as u16 {
                            if idxs.contains(&i) {
                                continue;
                            }
                            let Some(r) = text_rect(i) else { continue };
                            let (cx, cy) = ((r.left + r.right) / 2.0, (r.bottom + r.top) / 2.0);
                            let in_core = cx >= bb.left
                                && cx <= bb.right
                                && cy >= bb.bottom
                                && cy <= bb.top;
                            let small = (r.top - r.bottom) < (h_med * 0.6).max(2.0);
                            if (in_core || small)
                                && cx >= bb.left - pad_x
                                && cx <= bb.right + pad_x
                                && cy >= bb.bottom - pad_y
                                && cy <= bb.top + pad_y
                            {
                                idxs.push(i);
                                if let Some(g) = geo_of(&page, i)? {
                                    geos.push(g);
                                }
                            }
                        }
                        idxs.sort_unstable();
                    }
                    // OCR: mọi run của khối là text ẨN (lớp OCR đè trên ảnh
                    // scan) → khi vẽ lại phải CHE vùng chữ cũ trên ảnh (rect
                    // trắng) và vẽ text mới HIỆN màu đen — hành vi "sửa tài
                    // liệu scan" chuẩn Foxit.
                    let ocr_cover: Option<Rect> = {
                        let mut all_inv = !idxs.is_empty();
                        let mut bb = Rect {
                            left: f32::INFINITY,
                            bottom: f32::INFINITY,
                            right: f32::NEG_INFINITY,
                            top: f32::NEG_INFINITY,
                        };
                        for &i in &idxs {
                            let entry = &entries[i as usize];
                            let Ok(obj) = object_at_path(&page, &entry.path) else {
                                all_inv = false;
                                break;
                            };
                            let Some(t) = obj.as_text_object() else {
                                all_inv = false;
                                break;
                            };
                            if t.render_mode() != PdfPageTextRenderMode::Invisible {
                                all_inv = false;
                                break;
                            }
                            if let Ok(q) = obj.bounds() {
                                let r = mat_rect(entry.acc, &quad_to_rect(&q));
                                bb.left = bb.left.min(r.left);
                                bb.bottom = bb.bottom.min(r.bottom);
                                bb.right = bb.right.max(r.right);
                                bb.top = bb.top.max(r.top);
                            }
                        }
                        if all_inv && bb.left.is_finite() { Some(bb) } else { None }
                    };

                    // Run neo: baseline cao nhất, trái nhất.
                    let anchor_idx = geos
                        .iter()
                        .max_by(|a, b| {
                            a.f.partial_cmp(&b.f)
                                .unwrap_or(std::cmp::Ordering::Equal)
                                .then(b.left.partial_cmp(&a.left).unwrap_or(std::cmp::Ordering::Equal))
                        })
                        .map(|g| g.idx)
                        .unwrap_or(idxs[0]);
                    // Chụp mọi thuộc tính của run neo trong 1 block để nhả mượn
                    // trang (probe font phía dưới cần &mut page). Ma trận/cỡ
                    // COMPOSE với ma trận form (run neo có thể nằm trong form;
                    // dòng mới vẽ ở CẤP TRANG nên cần toạ độ trang).
                    let (family, bold, italic, mc, unscaled, scaled, color, font_embedded, orig_token, font_data) = {
                        let entry = &entries[anchor_idx as usize];
                        let anchor = object_at_path(&page, &entry.path)?;
                        let t = anchor.as_text_object().expect("anchor là text");
                        let (family, bold, italic) = text_object_style(t);
                        let m = anchor.matrix().map_err(err)?;
                        let mc = mat_mul(mat_of(&m), entry.acc);
                        let tok = t.font().token();
                        let unscaled = t.unscaled_font_size().value.abs();
                        let scaled =
                            (text_scaled_size(t) * mat_vscale(entry.acc)).abs().max(1.0);
                        let color = t.fill_color().unwrap_or(PdfColor::new(0, 0, 0, 255));
                        let embedded = t.font().is_embedded().unwrap_or(false);
                        let data = t.font().data().ok();
                        (family, bold, italic, mc, unscaled, scaled, color, embedded, tok, data)
                    };

                    // Baseline: gom cụm giá trị f (dung sai 1pt) → dòng; advance =
                    // median hiệu 2 cụm kề nhau; 1 dòng → 1.25 × cỡ hiển thị.
                    let mut baselines: Vec<f32> = Vec::new();
                    let mut fs: Vec<f32> = geos.iter().map(|g| g.f).collect();
                    fs.sort_by(|a, b| b.partial_cmp(a).unwrap_or(std::cmp::Ordering::Equal));
                    for f in fs {
                        if baselines.last().map_or(true, |&p| (p - f).abs() > 1.0) {
                            baselines.push(f);
                        }
                    }
                    let line_advance = if baselines.len() >= 2 {
                        let mut diffs: Vec<f32> =
                            baselines.windows(2).map(|w| (w[0] - w[1]).abs()).collect();
                        diffs.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
                        diffs[diffs.len() / 2].max(1.0)
                    } else {
                        scaled * 1.25
                    };
                    let first_baseline = baselines[0];
                    let left = geos.iter().map(|g| g.left).fold(f32::INFINITY, f32::min);
                    let right = geos.iter().map(|g| g.right).fold(f32::NEG_INFINITY, f32::max);
                    let width = (right - left).max(20.0);

                    // Phát hiện CĂN GIỮA (tiêu đề...): mọi dòng gốc có tâm ≈ tâm
                    // khối và có ít nhất 1 dòng thụt vào so với lề trái → các dòng
                    // mới cũng đặt căn giữa (giữ bố cục như Foxit).
                    let block_center = (left + right) / 2.0;
                    let centered = {
                        let tol = (width * 0.02).max(2.0);
                        let mut any_indented = false;
                        let mut all_centered = true;
                        for &bl in &baselines {
                            let (mut l, mut r) = (f32::INFINITY, f32::NEG_INFINITY);
                            for g in geos.iter().filter(|g| (g.f - bl).abs() <= 1.0) {
                                l = l.min(g.left);
                                r = r.max(g.right);
                            }
                            if !l.is_finite() || r - l < 1.0 {
                                continue;
                            }
                            if ((l + r) / 2.0 - block_center).abs() > tol {
                                all_centered = false;
                            }
                            if l - left > tol {
                                any_indented = true;
                            }
                        }
                        all_centered && any_indented
                    };
                    let right_aligned = !centered && {
                        let tol = (width * 0.02).max(2.0);
                        let mut any_indented = false;
                        let mut all_right = true;
                        let mut n_lines = 0;
                        for &bl in &baselines {
                            let (mut l, mut r) = (f32::INFINITY, f32::NEG_INFINITY);
                            for g in geos.iter().filter(|g| (g.f - bl).abs() <= 1.0) {
                                l = l.min(g.left);
                                r = r.max(g.right);
                            }
                            if !l.is_finite() || r - l < 1.0 {
                                continue;
                            }
                            n_lines += 1;
                            if (right - r).abs() > tol {
                                all_right = false;
                            }
                            if l - left > tol {
                                any_indented = true;
                            }
                        }
                        n_lines >= 2 && all_right && any_indented
                    };

                    // Cỡ chữ TỪNG DÒNG gốc (theo baseline, trên→dưới): dòng cứng
                    // thứ i của text mới giữ đúng cỡ dòng gốc thứ i (tiêu đề
                    // 22.5/20pt không bị ép hết về cỡ run neo).
                    let line_styles: Vec<LineStyle> = baselines
                        .iter()
                        .map(|&bl| {
                            geos.iter()
                                .filter(|g| (g.f - bl).abs() <= 1.0 && g.scaled > 0.5)
                                .max_by(|a, b| {
                                    a.scaled
                                        .partial_cmp(&b.scaled)
                                        .unwrap_or(std::cmp::Ordering::Equal)
                                })
                                .map(|g| LineStyle { tf: g.tf.max(1.0), scaled: g.scaled.max(1.0) })
                                .unwrap_or(LineStyle { tf: unscaled.max(1.0), scaled })
                        })
                        .collect();

                    // Thang font cho các dòng mới (giữ font như SetText):
                    // (0) font NHÚNG + probe ghi/đọc lại tròn trịa → dùng LẠI chính
                    //     font object gốc (glyph + charcode y hệt, file không phình;
                    //     tránh lỗi PDFium nạp lại subset làm dấu cách thành □);
                    // (1) font NHÚNG parse được + phủ đủ glyph → nhúng lại bytes đó;
                    // (2) family thuộc nhóm base-14 + text ASCII → font chuẩn PDF;
                    // (3) font hệ thống CÙNG HỌ; (4) fallback mặc định.
                    let fam_key = fontmatch::normalize_key(&family);
                    let ascii_only =
                        text.chars().all(|c| c.is_control() || (' '..='~').contains(&c));
                    // Tầng 0 (dùng lại token font gốc) chỉ dùng được khi KHỐI
                    // không dính run trong form: có run nested → phẫu thuật xoá
                    // + document MỞ LẠI (mọi token cũ vô hiệu) → đi tầng
                    // nhúng-lại-bytes/cùng-họ.
                    let block_has_nested =
                        idxs.iter().any(|&i| entries[i as usize].path.len() > 1);
                    let original_ok = !block_has_nested
                        && font_embedded
                        && probe_font_roundtrip(&mut page, orig_token, text);
                    let embedded_bytes = if font_embedded {
                        font_data.clone().filter(|b| fontmatch::coverage_ok(b, text))
                    } else {
                        None
                    };
                    let (draw_font, measure_bytes) = if original_ok {
                        // Đo vẫn bằng bytes font nhúng (hmtx) nếu parse được.
                        let measure =
                            font_data.filter(|b| ttf_parser::Face::parse(b, 0).is_ok());
                        (ReflowFont::Original(orig_token), measure)
                    } else if let Some(bytes) = embedded_bytes {
                        let key = (format!("emb:{fam_key}:{anchor_idx}"), bold, italic);
                        font_needed.entry(key.clone()).or_insert(FontLoad::Bytes(bytes.clone()));
                        (ReflowFont::Loaded(key), Some(bytes))
                    } else if let (Some(builtin), true) =
                        (builtin_for(&fam_key, bold, italic), ascii_only)
                    {
                        // Đo bằng font hệ thống metric-compatible (Liberation/Arial…).
                        let measure = fontmatch::find_family_font_bytes(&family, bold, italic)
                            .or_else(|| find_font_bytes(bold, italic));
                        let key = (format!("b14:{fam_key}"), bold, italic);
                        font_needed.entry(key.clone()).or_insert(FontLoad::Builtin(builtin));
                        (ReflowFont::Loaded(key), measure)
                    } else {
                        let (key, bytes) = resolve_substitute_font(&family, bold, italic, text)?;
                        font_needed.entry(key.clone()).or_insert(FontLoad::Bytes(bytes.clone()));
                        (ReflowFont::Loaded(key), Some(bytes))
                    };

                    // Reflow NHIỀU STYLE: resolve font/màu/cỡ TỪNG khoá style
                    // (run nguồn + override đậm/nghiêng của đoạn — bôi đen 1
                    // chữ bấm B/I tạo khoá riêng với font BIẾN THỂ thật).
                    let rich_resolved: Option<(Vec<Vec<RichSeg>>, HashMap<RichKey, RichStyle>)> =
                        if let Some(rich_lines) = rich {
                            let mut style_ids: Vec<RichKey> =
                                rich_lines.iter().flatten().map(RichKey::of).collect();
                            style_ids.sort_unstable_by_key(|k| (k.style, k.bold, k.italic));
                            style_ids.dedup();
                            let mut table: HashMap<RichKey, RichStyle> = HashMap::new();
                            for rk in style_ids {
                                let sid = rk.style;
                                let style_text: String = rich_lines
                                    .iter()
                                    .flatten()
                                    .filter(|s| RichKey::of(s) == rk)
                                    .map(|s| s.text.as_str())
                                    .collect();
                                let src = if valid(sid) { sid } else { anchor_idx };
                                let (sfam, sbold, sitalic, semb, sdata, stoken, stf, sscaled, scolor, snested) = {
                                    let entry = &entries[src as usize];
                                    let obj = object_at_path(&page, &entry.path)?;
                                    match obj.as_text_object() {
                                        Some(t) => {
                                            let (f, b, i2) = text_object_style(t);
                                            (
                                                f,
                                                b,
                                                i2,
                                                t.font().is_embedded().unwrap_or(false),
                                                t.font().data().ok(),
                                                t.font().token(),
                                                t.unscaled_font_size().value.abs().max(1.0),
                                                (text_scaled_size(t) * mat_vscale(entry.acc)).abs().max(1.0),
                                                t.fill_color().unwrap_or(PdfColor::new(0, 0, 0, 255)),
                                                entry.path.len() > 1,
                                            )
                                        }
                                        None => (
                                            family.clone(),
                                            bold,
                                            italic,
                                            false,
                                            None,
                                            orig_token,
                                            unscaled.max(1.0),
                                            scaled,
                                            color,
                                            true,
                                        ),
                                    }
                                };
                                let s_ascii = style_text
                                    .chars()
                                    .all(|c| c.is_control() || (' '..='~').contains(&c));
                                let skey = fontmatch::normalize_key(&sfam);
                                // Override đổi biến thể: font gốc/nhúng là MẶT
                                // CŨ — phải lấy biến thể thật (cùng họ →
                                // builtin → substitute), không dùng lại.
                                let eff_bold = rk.bold.unwrap_or(sbold);
                                let eff_italic = rk.italic.unwrap_or(sitalic);
                                if (eff_bold, eff_italic) != (sbold, sitalic) {
                                    let (sdraw, smeasure) = if let Some(bytes) =
                                        fontmatch::find_family_font_bytes(&sfam, eff_bold, eff_italic)
                                            .filter(|b| fontmatch::coverage_ok(b, &style_text))
                                    {
                                        let key = (format!("var:{skey}"), eff_bold, eff_italic);
                                        font_needed
                                            .entry(key.clone())
                                            .or_insert(FontLoad::Bytes(bytes.clone()));
                                        (ReflowFont::Loaded(key), Some(bytes))
                                    } else if let (Some(builtin), true) =
                                        (builtin_for(&skey, eff_bold, eff_italic), s_ascii)
                                    {
                                        let measure = find_font_bytes(eff_bold, eff_italic);
                                        let key = (format!("b14:{skey}"), eff_bold, eff_italic);
                                        font_needed
                                            .entry(key.clone())
                                            .or_insert(FontLoad::Builtin(builtin));
                                        (ReflowFont::Loaded(key), measure)
                                    } else {
                                        let (key, bytes) = resolve_substitute_font(
                                            &sfam, eff_bold, eff_italic, &style_text,
                                        )?;
                                        font_needed
                                            .entry(key.clone())
                                            .or_insert(FontLoad::Bytes(bytes.clone()));
                                        (ReflowFont::Loaded(key), Some(bytes))
                                    };
                                    table.insert(
                                        rk,
                                        RichStyle {
                                            draw: sdraw,
                                            measure: smeasure,
                                            color: scolor,
                                            tf: stf,
                                            scaled: sscaled,
                                        },
                                    );
                                    continue;
                                }
                                let s_orig_ok = !block_has_nested
                                    && !snested
                                    && semb
                                    && probe_font_roundtrip(&mut page, stoken, &style_text);
                                let s_cover_bytes = if semb {
                                    sdata.clone().filter(|b| fontmatch::coverage_ok(b, &style_text))
                                } else {
                                    None
                                };
                                let (sdraw, smeasure) = if s_orig_ok {
                                    (
                                        ReflowFont::Original(stoken),
                                        sdata.filter(|b| ttf_parser::Face::parse(b, 0).is_ok()),
                                    )
                                } else if let Some(bytes) = s_cover_bytes {
                                    let key = (format!("emb:{skey}:{src}"), sbold, sitalic);
                                    font_needed
                                        .entry(key.clone())
                                        .or_insert(FontLoad::Bytes(bytes.clone()));
                                    (ReflowFont::Loaded(key), Some(bytes))
                                } else if let (Some(builtin), true) =
                                    (builtin_for(&skey, sbold, sitalic), s_ascii)
                                {
                                    let measure =
                                        fontmatch::find_family_font_bytes(&sfam, sbold, sitalic)
                                            .or_else(|| find_font_bytes(sbold, sitalic));
                                    let key = (format!("b14:{skey}"), sbold, sitalic);
                                    font_needed
                                        .entry(key.clone())
                                        .or_insert(FontLoad::Builtin(builtin));
                                    (ReflowFont::Loaded(key), measure)
                                } else {
                                    let (key, bytes) = resolve_substitute_font(
                                        &sfam, sbold, sitalic, &style_text,
                                    )?;
                                    font_needed
                                        .entry(key.clone())
                                        .or_insert(FontLoad::Bytes(bytes.clone()));
                                    (ReflowFont::Loaded(key), Some(bytes))
                                };
                                table.insert(
                                    rk,
                                    RichStyle {
                                        draw: sdraw,
                                        measure: smeasure,
                                        color: scolor,
                                        tf: stf,
                                        scaled: sscaled,
                                    },
                                );
                            }
                            Some((rich_lines.clone(), table))
                        } else {
                            None
                        };

                    reflow_plans.insert(
                        opi,
                        ReflowPlan {
                            indices: idxs,
                            draw_font,
                            measure_bytes,
                            left,
                            width,
                            centered,
                            right_aligned,
                            first_baseline,
                            line_advance,
                            linear: (mc.0, mc.1, mc.2, mc.3),
                            tf: unscaled.max(1.0),
                            scaled,
                            line_styles,
                            color,
                            rich: rich_resolved,
                            ocr_cover,
                        },
                    );
                }
                _ => {}
            }
        }

        // (cuối pha A) Run TRONG form bị thay bởi Delete/ReflowText → xử lý
        // bằng PHẪU THUẬT stream ở (A2); ghi lại rect (đã quy về trang) làm
        // vùng loại trừ cho cổng an toàn so render.
        page_dims = (page.width().value, page.height().value);
        let mut nr: Vec<Vec<u16>> = Vec::new();
        for (opi, op) in ops.iter().enumerate() {
            match op {
                EditOp::Delete { index } if valid(*index) => {
                    let e = &entries[*index as usize];
                    if e.path.len() > 1 && e.kind == ObjectKind::Text {
                        nr.push(e.path.clone());
                    }
                }
                EditOp::ReflowText { .. } => {
                    if let Some(plan) = reflow_plans.get(&opi) {
                        for &i in &plan.indices {
                            let e = &entries[i as usize];
                            if e.path.len() > 1 && e.kind == ObjectKind::Text {
                                nr.push(e.path.clone());
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        nr.sort();
        nr.dedup();
        for p in &nr {
            if let Ok(obj) = object_at_path(&page, p) {
                if let Ok(q) = obj.bounds() {
                    if let Some(e) = entries.iter().find(|en| &en.path == p) {
                        nested_excl.push(mat_rect(e.acc, &quad_to_rect(&q)));
                    }
                }
            }
        }
        nested_removals = nr;
    }

    // ---- (A2) PHẪU THUẬT stream form cho run TRONG form bị thay ----
    // PDFium không ghi lại được stream form (docs/12) → xoá op vẽ chữ của các
    // run đó bằng lopdf (mọi byte khác giữ nguyên), rồi MỞ LẠI document từ
    // file đã phẫu thuật; chữ mới sẽ vẽ ở CẤP TRANG trong pha (C). Chỉ số
    // object CẤP TRANG không đổi (form vẫn đó, chỉ ít text con hơn).
    let mut surgery_tmp: Option<std::path::PathBuf> = None;
    if !nested_removals.is_empty() {
        let jobs = surgery_jobs(&entries, &nested_removals)?;
        let tmp = output.with_extension("surgery.tmp.pdf");
        drop(document);
        crate::formsurgery::delete_form_text_ops(input, page_index, &jobs, &tmp)?;
        document = pdfium
            .load_pdf_from_file(&tmp, password)
            .map_err(|e| EngineError::Pdfium(format!("mở lại sau phẫu thuật: {e}")))?;
        surgery_tmp = Some(tmp);
    }

    // ---- (B) Nạp các font cần dùng (cần fonts_mut → ngoài mượn trang) ----
    let mut tokens: HashMap<FontKey, PdfFontToken> = HashMap::new();
    for (key, load) in &font_needed {
        let token = match load {
            FontLoad::Bytes(bytes) => document
                .fonts_mut()
                .load_true_type_from_bytes(bytes, true)
                .map_err(|e| EngineError::Pdfium(format!("nạp font: {e}")))?,
            FontLoad::Builtin(builtin) => document.fonts_mut().new_built_in(*builtin),
        };
        tokens.insert(key.clone(), token);
    }

    // ---- (C) Áp thay đổi (mượn trang lần 2) ----
    // Số dòng thật sự vẽ ra của từng op reflow (tính vùng loại trừ cho cổng).
    let mut reflow_out_lines: HashMap<usize, usize> = HashMap::new();
    {
        let mut page = document
            .pages()
            .get(page_index)
            .map_err(|e| EngineError::Pdfium(format!("không lấy được trang {page_index}: {e}")))?;
        page.set_content_regeneration_strategy(PdfPageContentRegenerationStrategy::Manual);

        let valid = |i: u16| (i as usize) < entries.len();
        let is_nested = |i: u16| entries[i as usize].path.len() > 1;

        // (1) Transform in-place (không đổi cấu trúc/index). Object TRONG form
        // chưa hỗ trợ di chuyển/resize (dx/dy tính theo trang còn matrix con
        // theo không gian form) — bỏ qua, UI cũng đã chặn kéo.
        for op in ops {
            if let EditOp::Transform { index, dx, dy, sx, sy } = op {
                if !valid(*index) || is_nested(*index) {
                    continue;
                }
                let mut obj = object_at_path(&page, &entries[*index as usize].path)?;
                if (*sx - 1.0).abs() > f32::EPSILON || (*sy - 1.0).abs() > f32::EPSILON {
                    let b = obj.bounds().map_err(err)?;
                    let (x0, y0) = (b.left().value, b.bottom().value);
                    // Scale quanh góc dưới-trái: về gốc → scale → về chỗ cũ.
                    obj.translate(PdfPoints::new(-x0), PdfPoints::new(-y0)).map_err(err)?;
                    obj.scale(*sx, *sy).map_err(err)?;
                    obj.translate(PdfPoints::new(x0), PdfPoints::new(y0)).map_err(err)?;
                }
                if *dx != 0.0 || *dy != 0.0 {
                    obj.translate(PdfPoints::new(*dx), PdfPoints::new(*dy)).map_err(err)?;
                }
            }
        }

        // (1b) Thao tác object TẠI CHỖ (không đổi index): xoay / lật / cắt ảnh
        // / độ mờ / viền-nền path. Object trong form: bỏ qua như Transform.
        for op in ops {
            let index = match op {
                EditOp::Rotate { index, .. }
                | EditOp::Flip { index, .. }
                | EditOp::CropImage { index, .. }
                | EditOp::SetOpacity { index, .. }
                | EditOp::SetPathStyle { index, .. } => *index,
                _ => continue,
            };
            if !valid(index) || is_nested(index) {
                continue;
            }
            let mut obj = object_at_path(&page, &entries[index as usize].path)?;
            match op {
                EditOp::Rotate { degrees, center, .. } => {
                    editobj::rotate_object(&mut obj, *degrees, *center)?
                }
                EditOp::Flip { horizontal, center, .. } => {
                    editobj::flip_object(&mut obj, *horizontal, *center)?
                }
                EditOp::CropImage { keep, .. } => editobj::crop_image(&mut obj, keep, &document)?,
                EditOp::SetOpacity { opacity, .. } => editobj::set_opacity(&mut obj, *opacity, &document)?,
                EditOp::SetPathStyle { style, .. } => editobj::set_path_style(&mut obj, style)?,
                _ => {}
            }
        }

        // (1c) Nhân bản: chụp object nguồn (trang này hoặc trang khác) rồi tạo
        // bản sao ở CUỐI trang — không làm lệch index các op phía sau.
        for op in ops {
            let EditOp::Duplicate { index, src_page, dx, dy } = op else { continue };
            let spec = match src_page.filter(|&sp| sp != page_index) {
                None => {
                    if !valid(*index) {
                        continue;
                    }
                    let entry = &entries[*index as usize];
                    let obj = object_at_path(&page, &entry.path)?;
                    editobj::capture_clone(&obj, entry.acc)?
                }
                Some(sp) => {
                    let src = document
                        .pages()
                        .get(sp)
                        .map_err(|e| EngineError::Pdfium(format!("không lấy được trang {sp}: {e}")))?;
                    let src_entries = collect_flat(&src);
                    let entry = src_entries
                        .get(*index as usize)
                        .ok_or_else(|| EngineError::Pdfium(format!("object {index} ngoài phạm vi")))?;
                    let obj = object_at_path(&src, &entry.path)?;
                    editobj::capture_clone(&obj, entry.acc)?
                }
            };
            editobj::create_clone(&document, &mut page, &spec, *dx, *dy)?;
        }

        // (2) SetText IN-PLACE — giữ nguyên font gốc (chuẩn Foxit). Đổi cỡ chữ
        // = scale matrix quanh gốc text (giữ điểm neo baseline e,f).
        for (opi, op) in ops.iter().enumerate() {
            let EditOp::SetText { index, text, font_size, color, .. } = op else {
                continue;
            };
            if !matches!(set_text_modes.get(&opi), Some(SetTextMode::InPlace)) {
                continue;
            }
            let entry = &entries[*index as usize];
            let mut obj = object_at_path(&page, &entry.path)?;
            // Cỡ hiển thị so theo KHÔNG GIAN TRANG (nhân scale form) — target
            // từ UI cũng theo trang; hệ số k không đổi khi áp trong form.
            let (old_text, scaled) = match obj.as_text_object() {
                Some(t) => (t.text(), (text_scaled_size(t) * mat_vscale(entry.acc)).abs()),
                None => continue,
            };
            if *text != old_text {
                obj.as_text_object_mut()
                    .ok_or_else(|| EngineError::Pdfium("object không phải text".into()))?
                    .set_text(text)
                    .map_err(err)?;
            }
            if let Some(target) = font_size {
                if scaled > 0.01 && (*target - scaled).abs() > 0.01 {
                    let k = *target / scaled;
                    let m = obj.matrix().map_err(err)?;
                    // PDFium post-multiply: M' = M · [k,0,0,k, e(1−k), f(1−k)]
                    // → phần tuyến tính nhân k (đổi cỡ), translation (e,f) giữ
                    // nguyên (neo tại gốc baseline như Foxit).
                    obj.apply_matrix(PdfMatrix::new(
                        k,
                        0.0,
                        0.0,
                        k,
                        m.e() * (1.0 - k),
                        m.f() * (1.0 - k),
                    ))
                    .map_err(err)?;
                }
            }
            if let Some(c) = color {
                obj.set_fill_color(PdfColor::new(c[0], c[1], c[2], c[3])).map_err(err)?;
            }
        }

        // (3) Chụp dữ liệu cho object sắp THAY (SetText-substitute/ReplaceImage)
        // — sau Transform để bản thay thế kế thừa cả phép biến đổi đó.
        let mut captured: HashMap<u16, Captured> = HashMap::new();
        for (opi, op) in ops.iter().enumerate() {
            let idx = match op {
                EditOp::SetText { index, .. }
                    if matches!(set_text_modes.get(&opi), Some(SetTextMode::Substitute(_))) =>
                {
                    *index
                }
                EditOp::ReplaceImage { index, .. } => *index,
                _ => continue,
            };
            if !valid(idx) || captured.contains_key(&idx) {
                continue;
            }
            let entry = &entries[idx as usize];
            let obj = object_at_path(&page, &entry.path)?;
            // Rect + matrix COMPOSE về trang: bản thay thế được tạo ở cấp
            // trang nên phải mang sẵn toạ độ trang (kể cả khi bản gốc trong form).
            let rect = obj
                .bounds()
                .map(|q| mat_rect(entry.acc, &quad_to_rect(&q)))
                .unwrap_or(Rect { left: 0.0, bottom: 0.0, right: 0.0, top: 0.0 });
            let mc = mat_mul(mat_of(&obj.matrix().map_err(err)?), entry.acc);
            let matrix = PdfMatrix::new(mc.0, mc.1, mc.2, mc.3, mc.4, mc.5);
            let vs = mat_vscale(entry.acc);
            let (unscaled, scaled, color) = if let Some(t) = obj.as_text_object() {
                (
                    t.unscaled_font_size().value.abs(),
                    (text_scaled_size(t) * vs).abs(),
                    t.fill_color().unwrap_or(PdfColor::new(0, 0, 0, 255)),
                )
            } else {
                (0.0, 0.0, PdfColor::new(0, 0, 0, 255))
            };
            captured.insert(
                idx,
                Captured { matrix, unscaled_font_size: unscaled, scaled_font_size: scaled, color, rect },
            );
        }

        // (4) Xoá mọi index thuộc SetText-substitute/ReplaceImage/Delete GIẢM DẦN.
        let mut to_remove: Vec<u16> = Vec::new();
        for (opi, op) in ops.iter().enumerate() {
            match op {
                EditOp::SetText { index, .. }
                    if matches!(set_text_modes.get(&opi), Some(SetTextMode::Substitute(_))) =>
                {
                    to_remove.push(*index)
                }
                EditOp::ReplaceImage { index, .. } | EditOp::Delete { index } => {
                    to_remove.push(*index)
                }
                EditOp::ReflowText { .. } => {
                    if let Some(plan) = reflow_plans.get(&opi) {
                        to_remove.extend_from_slice(&plan.indices);
                    }
                }
                _ => {}
            }
        }
        to_remove.retain(|i| valid(*i));
        to_remove.sort_unstable();
        to_remove.dedup();
        // Run TRONG form đã bị xoá bằng PHẪU THUẬT ở (A2) — loại khỏi danh
        // sách; chỉ còn xoá thật ở cấp trang theo index GIẢM DẦN.
        to_remove.retain(|&i| !is_nested(i));
        let mut page_idxs: Vec<u16> = to_remove
            .iter()
            .map(|&i| entries[i as usize].path[0])
            .collect();
        page_idxs.sort_unstable();
        page_idxs.dedup();
        let removed_page_idxs = page_idxs.clone();
        for idx in page_idxs.into_iter().rev() {
            let removed = page.objects_mut().remove_object_at_index(idx as usize).map_err(err)?;
            // BẪY PDFium: object vừa tách khỏi trang bị đánh dấu "unowned" → Drop
            // gọi FPDFPageObj_Destroy, mà destroy object vốn thuộc document gây
            // SEGFAULT. Object đã tách nên không còn render/lưu; `forget` để khỏi
            // destroy (rò rỉ nhỏ, giải phóng khi đóng document).
            std::mem::forget(removed);
        }

        // (5) Thêm bản thay thế cho SetText-substitute / ReplaceImage.
        for (opi, op) in ops.iter().enumerate() {
            match op {
                EditOp::SetText { index, text, font_size, color, .. } => {
                    let key = match set_text_modes.get(&opi) {
                        Some(SetTextMode::Substitute(key)) => key,
                        _ => continue,
                    };
                    let cap = match captured.get(index) {
                        Some(c) => c,
                        None => continue,
                    };
                    let token = tokens.get(key).copied().ok_or_else(|| {
                        EngineError::Pdfium("thiếu token font cho SetText".into())
                    })?;
                    // Quy đổi cỡ hiển thị mong muốn → cỡ unscaled trước khi áp
                    // matrix gốc (matrix có thể chứa scale — tránh phóng đại kép).
                    let tf = match font_size {
                        Some(target) if cap.scaled_font_size > 0.01 => {
                            cap.unscaled_font_size * (*target / cap.scaled_font_size)
                        }
                        Some(target) => *target,
                        None => cap.unscaled_font_size,
                    }
                    .max(1.0);
                    let mut obj = page
                        .objects_mut()
                        .create_text_object(
                            PdfPoints::ZERO,
                            PdfPoints::ZERO,
                            text.clone(),
                            token,
                            PdfPoints::new(tf),
                        )
                        .map_err(err)?;
                    // Object mới tạo tại gốc (0,0) → matrix ~identity, nên
                    // apply_matrix(matrix gốc) đặt lại đúng vị trí/scale.
                    obj.apply_matrix(cap.matrix).map_err(err)?;
                    let c = color
                        .map(|c| PdfColor::new(c[0], c[1], c[2], c[3]))
                        .unwrap_or(cap.color);
                    obj.set_fill_color(c).map_err(err)?;
                }
                EditOp::ReplaceImage { index, image_path } => {
                    let cap = match captured.get(index) {
                        Some(c) => c,
                        None => continue,
                    };
                    let img = image::open(image_path)
                        .map_err(|e| EngineError::Pdfium(format!("đọc ảnh {image_path}: {e}")))?;
                    let w = (cap.rect.right - cap.rect.left).max(1.0);
                    let h = (cap.rect.top - cap.rect.bottom).max(1.0);
                    page.objects_mut()
                        .create_image_object(
                            PdfPoints::new(cap.rect.left),
                            PdfPoints::new(cap.rect.bottom),
                            &img,
                            Some(PdfPoints::new(w)),
                            Some(PdfPoints::new(h)),
                        )
                        .map_err(err)?;
                }
                _ => {}
            }
        }

        // (6) Thêm object MỚI (AddText / AddImage).
        for (opi, op) in ops.iter().enumerate() {
            match op {
                EditOp::AddText { x, y, text, font_size, color, .. } => {
                    let token = add_text_keys
                        .get(&opi)
                        .and_then(|k| tokens.get(k))
                        .copied()
                        .ok_or_else(|| EngineError::Pdfium("thiếu token font cho AddText".into()))?;
                    let mut obj = page
                        .objects_mut()
                        .create_text_object(
                            PdfPoints::new(*x),
                            PdfPoints::new(*y),
                            text.clone(),
                            token,
                            PdfPoints::new(font_size.max(1.0)),
                        )
                        .map_err(err)?;
                    obj.set_fill_color(PdfColor::new(color[0], color[1], color[2], color[3]))
                        .map_err(err)?;
                    // Trang có /Rotate: object tạo ở không gian user, còn người dùng
                    // nhìn trang đã xoay → chữ mới mặc định nằm DỌC/ngược (đã đo:
                    // bbox 14×137 thay vì ngang). Xoay ngược /Rotate quanh điểm neo
                    // (x,y) — baseline-trái đúng chỗ đã bấm — để chữ đọc thẳng.
                    // Chỉ đụng object VỪA TẠO nên an toàn với trang Type3.
                    let page_rot = page_rotation_degrees(&page);
                    if page_rot != 0.0 {
                        editobj::rotate_object(&mut obj, page_rot, Some((*x, *y)))?;
                    }
                }
                EditOp::AddShape(spec) => {
                    let path = editobj::build_shape(&document, spec)?;
                    page.objects_mut().add_path_object(path).map_err(err)?;
                }
                EditOp::AddImage { x, y, width_pt, height_pt, image_path } => {
                    let img = image::open(image_path)
                        .map_err(|e| EngineError::Pdfium(format!("đọc ảnh {image_path}: {e}")))?;
                    page.objects_mut()
                        .create_image_object(
                            PdfPoints::new(*x),
                            PdfPoints::new(*y),
                            &img,
                            Some(PdfPoints::new(width_pt.max(1.0))),
                            Some(PdfPoints::new(height_pt.max(1.0))),
                        )
                        .map_err(err)?;
                }
                EditOp::AddImageDisplay { x, y, width_pt, height_pt, image_path } => {
                    let img = image::open(image_path)
                        .map_err(|e| EngineError::Pdfium(format!("đọc ảnh {image_path}: {e}")))?;
                    let (w, h) = (width_pt.max(1.0), height_pt.max(1.0));
                    let page_rot = page_rotation_degrees(&page);
                    // (x,y) là góc TRÊN-TRÁI hiển thị; PDFium đặt ảnh theo góc dưới-trái
                    // user-space. Quy "xuống h điểm trên màn hình" về user space theo
                    // /Rotate (cùng công thức Disp của fillsign.rs): 0→(0,-h), 90→(+h,0),
                    // 180→(0,+h), 270→(-h,0). Đó chính là góc dưới-trái hiển thị.
                    let (ax, ay) = match page_rot as i32 {
                        90 => (*x + h, *y),
                        180 => (*x, *y + h),
                        270 => (*x - h, *y),
                        _ => (*x, *y - h),
                    };
                    // Trang có /Rotate: object tạo ở user space chưa xoay nên trên màn hình
                    // ảnh nằm nghiêng 90/180/270 (cùng lớp lỗi AddText đã sửa). Xoay ngược
                    // /Rotate quanh điểm neo (ax,ay) để ảnh đứng thẳng, góc dưới-trái
                    // hiển thị đúng chỗ đã tính. Chỉ đụng object VỪA TẠO.
                    let mut obj = page
                        .objects_mut()
                        .create_image_object(
                            PdfPoints::new(ax),
                            PdfPoints::new(ay),
                            &img,
                            Some(PdfPoints::new(w)),
                            Some(PdfPoints::new(h)),
                        )
                        .map_err(err)?;
                    if page_rot != 0.0 {
                        editobj::rotate_object(&mut obj, page_rot, Some((ax, ay)))?;
                    }
                }
                EditOp::ReflowText { text, .. } => {
                    let Some(plan) = reflow_plans.get(&opi) else { continue };
                    let token = match &plan.draw_font {
                        ReflowFont::Original(tok) => *tok,
                        ReflowFont::Loaded(key) => tokens.get(key).copied().ok_or_else(|| {
                            EngineError::Pdfium("thiếu token font cho ReflowText".into())
                        })?,
                    };
                    // Đo bề rộng ký tự theo hmtx của font (tại cỡ hiển thị của
                    // TỪNG dòng); không parse được → xấp xỉ 0.5em.
                    let face = plan
                        .measure_bytes
                        .as_deref()
                        .and_then(|b| ttf_parser::Face::parse(b, 0).ok());
                    let measure_at = |c: char, size: f32| match &face {
                        Some(f) => fontmatch::char_advance(f, c, size),
                        None => size * 0.5,
                    };

                    // Bề rộng tối đa 1 dòng có thể NỞ thêm (không bẻ lại) khi
                    // người dùng chỉ gõ thêm vài ký tự: +35% bề rộng khối, chặn
                    // bởi mép trang — hành vi hộp text tự nở của Foxit. Vượt quá
                    // mới bẻ dòng theo đúng bề rộng khối.
                    let page_w = page.width().value;
                    let avail = if plan.centered {
                        let c = plan.left + plan.width / 2.0;
                        2.0 * (c.min(page_w - c) - 8.0).max(0.0)
                    } else if plan.right_aligned {
                        (plan.left + plan.width - 8.0).max(0.0)
                    } else {
                        (page_w - plan.left - 8.0).max(0.0)
                    };
                    let grow_limit = (plan.width * 1.35).min(avail.max(plan.width * 1.02));

                    // Khối OCR: che vùng chữ scan cũ bằng rect TRẮNG (nới
                    // 1.5pt) trước khi vẽ; text mới vẽ HIỆN màu đen.
                    if let Some(cv) = &plan.ocr_cover {
                        page.objects_mut()
                            .create_path_object_rect(
                                PdfRect::new_from_values(
                                    cv.bottom - 1.5,
                                    cv.left - 1.5,
                                    cv.top + 1.5,
                                    cv.right + 1.5,
                                ),
                                None,
                                None,
                                Some(PdfColor::new(255, 255, 255, 255)),
                            )
                            .map_err(err)?;
                    }
                    let ocr_black = plan.ocr_cover.is_some();

                    // ---- Vẽ NHIỀU STYLE (dòng lẫn thường + đậm/mono…) ----
                    // Token hoá theo TỪ giữ style; bẻ dòng chung cả khối; mỗi
                    // cụm từ liền kề cùng style = 1 text object với đúng
                    // font/cỡ/màu của style đó.
                    if let Some((rich_lines, styles)) = &plan.rich {
                        struct Piece {
                            text: String,
                            style: RichKey,
                            lead: f32,
                        }
                        let faces: HashMap<RichKey, Option<ttf_parser::Face>> = styles
                            .iter()
                            .map(|(k, s)| {
                                (*k, s.measure.as_deref().and_then(|b| ttf_parser::Face::parse(b, 0).ok()))
                            })
                            .collect();
                        let measure_c = |sid: RichKey, c: char| -> f32 {
                            let sc = styles.get(&sid).map(|s| s.scaled).unwrap_or(plan.scaled);
                            match faces.get(&sid).and_then(|f| f.as_ref()) {
                                Some(f) => fontmatch::char_advance(f, c, sc),
                                None => sc * 0.5,
                            }
                        };
                        let measure_s = |sid: RichKey, s: &str| -> f32 {
                            s.chars().map(|c| measure_c(sid, c)).sum()
                        };

                        let (a, b, c2, d) = plan.linear;
                        let mut line_no = 0usize;
                        for segs in rich_lines {
                            // Token hoá: tách từ, giữ "glue" khi 2 đoạn dính liền giữa từ.
                            struct Tok {
                                text: String,
                                style: RichKey,
                                glue: bool,
                            }
                            let mut toks: Vec<Tok> = Vec::new();
                            let mut prev_ends_ws = true;
                            for seg in segs {
                                let starts_ws = seg.text.starts_with(char::is_whitespace);
                                let mut first = true;
                                for w in seg.text.split_whitespace() {
                                    let glue = first && !starts_ws && !prev_ends_ws && !toks.is_empty();
                                    toks.push(Tok { text: w.to_string(), style: RichKey::of(seg), glue });
                                    first = false;
                                }
                                prev_ends_ws = seg.text.trim().is_empty()
                                    || seg.text.ends_with(char::is_whitespace);
                            }
                            // Tổng bề rộng KHÔNG bẻ — xét ngưỡng nở như đường 1-style.
                            let hard_w: f32 = toks
                                .iter()
                                .enumerate()
                                .map(|(i, t)| {
                                    let sp = if i == 0 || t.glue { 0.0 } else { measure_c(t.style, ' ') };
                                    sp + measure_s(t.style, &t.text)
                                })
                                .sum();
                            let must_wrap = hard_w > grow_limit;

                            let mut out: Vec<Vec<Piece>> = Vec::new();
                            let mut cur: Vec<Piece> = Vec::new();
                            let mut cur_w = 0.0f32;
                            for t in toks {
                                let lead = if cur.is_empty() || t.glue { 0.0 } else { measure_c(t.style, ' ') };
                                let tw = measure_s(t.style, &t.text);
                                if must_wrap && !cur.is_empty() && cur_w + lead + tw > plan.width {
                                    out.push(std::mem::take(&mut cur));
                                    cur_w = tw;
                                    cur.push(Piece { text: t.text, style: t.style, lead: 0.0 });
                                    continue;
                                }
                                cur_w += lead + tw;
                                if let Some(last) = cur.last_mut() {
                                    if last.style == t.style {
                                        if lead > 0.0 {
                                            last.text.push(' ');
                                        }
                                        last.text.push_str(&t.text);
                                        continue;
                                    }
                                }
                                cur.push(Piece { text: t.text, style: t.style, lead });
                            }
                            if !cur.is_empty() {
                                out.push(cur);
                            }
                            if out.is_empty() {
                                out.push(Vec::new()); // dòng trống vẫn chiếm 1 nhịp
                            }

                            for pieces in out {
                                let y = plan.first_baseline - (line_no as f32) * plan.line_advance;
                                line_no += 1;
                                if pieces.is_empty() {
                                    continue;
                                }
                                let total: f32 = pieces
                                    .iter()
                                    .map(|p| p.lead + measure_s(p.style, &p.text))
                                    .sum();
                                let mut x = if plan.centered {
                                    (plan.left + plan.width / 2.0 - total / 2.0).max(8.0)
                                } else if plan.right_aligned {
                                    (plan.left + plan.width - total).max(8.0)
                                } else {
                                    plan.left
                                };
                                for p in &pieces {
                                    x += p.lead;
                                    let st = &styles[&p.style];
                                    let token = match &st.draw {
                                        ReflowFont::Original(tok) => *tok,
                                        ReflowFont::Loaded(key) => {
                                            tokens.get(key).copied().ok_or_else(|| {
                                                EngineError::Pdfium("thiếu token font rich".into())
                                            })?
                                        }
                                    };
                                    // Ghi + tự kiểm; hỏng → ghi lại TỪNG TỪ tự đặt
                                    // vị trí (không bao giờ ghi glyph dấu cách).
                                    // Mảnh kế đặt từ MÉP MỰC THẬT (bounds PDFium):
                                    // hmtx subset có thể không parse được → đo xấp
                                    // xỉ 0.5em thiếu hụt làm các mảnh ĐÈ nhau.
                                    let (wrote_ok, ink_right) = {
                                        let mut obj = page
                                            .objects_mut()
                                            .create_text_object(
                                                PdfPoints::ZERO,
                                                PdfPoints::ZERO,
                                                p.text.clone(),
                                                token,
                                                PdfPoints::new(st.tf),
                                            )
                                            .map_err(err)?;
                                        let ok = obj
                                            .as_text_object()
                                            .map(|t| t.text() == p.text)
                                            .unwrap_or(false);
                                        let mut ir = None;
                                        if ok {
                                            obj.apply_matrix(PdfMatrix::new(a, b, c2, d, x, y))
                                                .map_err(err)?;
                                            obj.set_fill_color(if ocr_black { PdfColor::new(0, 0, 0, 255) } else { st.color }).map_err(err)?;
                                            ir = obj.bounds().ok().map(|q| q.right().value);
                                        }
                                        (ok, ir)
                                    };
                                    if !wrote_ok {
                                        let idx = page.objects().len().saturating_sub(1);
                                        let removed = page
                                            .objects_mut()
                                            .remove_object_at_index(idx as usize)
                                            .map_err(err)?;
                                        std::mem::forget(removed);
                                        let space_w = measure_c(p.style, ' ');
                                        let mut cx = x;
                                        for word in p.text.split_whitespace() {
                                            let mut obj = page
                                                .objects_mut()
                                                .create_text_object(
                                                    PdfPoints::ZERO,
                                                    PdfPoints::ZERO,
                                                    word,
                                                    token,
                                                    PdfPoints::new(st.tf),
                                                )
                                                .map_err(err)?;
                                            obj.apply_matrix(PdfMatrix::new(a, b, c2, d, cx, y))
                                                .map_err(err)?;
                                            obj.set_fill_color(if ocr_black { PdfColor::new(0, 0, 0, 255) } else { st.color }).map_err(err)?;
                                            let wir =
                                                obj.bounds().ok().map(|q| q.right().value);
                                            cx = (cx + measure_s(p.style, word))
                                                .max(wir.unwrap_or(0.0))
                                                + space_w;
                                        }
                                        x = cx - space_w;
                                    } else {
                                        x = (x + measure_s(p.style, &p.text))
                                            .max(ink_right.unwrap_or(0.0));
                                    }
                                }
                            }
                        }
                        reflow_out_lines.insert(opi, line_no);
                        continue;
                    }

                    // Dòng cứng thứ i (theo \n từ ô sửa) giữ cỡ chữ dòng gốc thứ i.
                    let mut out_lines: Vec<(String, LineStyle)> = Vec::new();
                    let anchor_style = LineStyle { tf: plan.tf, scaled: plan.scaled };
                    for (li, hard) in text.split('\n').enumerate() {
                        let style = plan
                            .line_styles
                            .get(li)
                            .or(plan.line_styles.last())
                            .copied()
                            .unwrap_or(anchor_style);
                        let w: f32 = hard.chars().map(|c| measure_at(c, style.scaled)).sum();
                        if hard.trim().is_empty() || w <= grow_limit {
                            out_lines.push((hard.trim_end().to_string(), style));
                        } else {
                            let m = |c: char| measure_at(c, style.scaled);
                            for piece in fontmatch::wrap_lines(hard, plan.width, &m) {
                                out_lines.push((piece, style));
                            }
                        }
                    }

                    reflow_out_lines.insert(opi, out_lines.len());
                    let (a, b, c2, d) = plan.linear;
                    for (i, (line, style)) in out_lines.iter().enumerate() {
                        if line.is_empty() {
                            continue; // đoạn trống vẫn chiếm 1 nhịp baseline
                        }
                        let y = plan.first_baseline - (i as f32) * plan.line_advance;
                        // Khối căn giữa → từng dòng mới cũng căn giữa theo tâm khối.
                        let line_w: f32 =
                            line.chars().map(|c| measure_at(c, style.scaled)).sum();
                        let x = if plan.centered {
                            let x = plan.left + plan.width / 2.0 - line_w / 2.0;
                            x.max(8.0) // căn giữa nở đều 2 phía, không tràn mép trang
                        } else if plan.right_aligned {
                            (plan.left + plan.width - line_w).max(8.0)
                        } else {
                            plan.left
                        };
                        // Ghi cả dòng; đọc lại NGAY để chắc PDFium không âm thầm
                        // vứt ký tự (dấu cách với font subset...). Hỏng → gỡ và
                        // ghi lại TỪNG TỪ, tự đặt vị trí bằng advance đo được —
                        // không bao giờ ghi glyph dấu cách nữa.
                        let wrote_ok = {
                            let mut obj = page
                                .objects_mut()
                                .create_text_object(
                                    PdfPoints::ZERO,
                                    PdfPoints::ZERO,
                                    line.clone(),
                                    token,
                                    PdfPoints::new(style.tf),
                                )
                                .map_err(err)?;
                            let ok = obj
                                .as_text_object()
                                .map(|t| t.text() == *line)
                                .unwrap_or(false);
                            if ok {
                                obj.apply_matrix(PdfMatrix::new(a, b, c2, d, x, y))
                                    .map_err(err)?;
                                obj.set_fill_color(if ocr_black { PdfColor::new(0, 0, 0, 255) } else { plan.color }).map_err(err)?;
                            }
                            ok
                        };
                        if !wrote_ok {
                            let idx = page.objects().len().saturating_sub(1);
                            let removed = page
                                .objects_mut()
                                .remove_object_at_index(idx as usize)
                                .map_err(err)?;
                            std::mem::forget(removed);
                            let space_w = measure_at(' ', style.scaled);
                            let mut cx = x;
                            for word in line.split_whitespace() {
                                let mut obj = page
                                    .objects_mut()
                                    .create_text_object(
                                        PdfPoints::ZERO,
                                        PdfPoints::ZERO,
                                        word,
                                        token,
                                        PdfPoints::new(style.tf),
                                    )
                                    .map_err(err)?;
                                obj.apply_matrix(PdfMatrix::new(a, b, c2, d, cx, y))
                                    .map_err(err)?;
                                obj.set_fill_color(if ocr_black { PdfColor::new(0, 0, 0, 255) } else { plan.color }).map_err(err)?;
                                cx += word.chars().map(|c| measure_at(c, style.scaled)).sum::<f32>()
                                    + space_w;
                            }
                        }
                    }
                }
                _ => {}
            }
        }

        // (7) Sắp lớp — SAU mọi thêm/xoá: quy index gốc về vị trí hiện tại
        // (trừ số object cấp trang đã xoá đứng trước; object bị xoá thì bỏ).
        for op in ops {
            let EditOp::Arrange { indices, mode } = op else { continue };
            let mut sel: Vec<usize> = Vec::new();
            for &i in indices {
                if !valid(i) || is_nested(i) {
                    continue;
                }
                let p = entries[i as usize].path[0];
                if removed_page_idxs.contains(&p) {
                    continue;
                }
                let before = removed_page_idxs.iter().filter(|&&r| r < p).count();
                sel.push(p as usize - before);
            }
            editobj::arrange(&mut page, &sel, *mode)?;
        }

        page.regenerate_content().map_err(err)?;
    }

    document
        .save_to_file(output)
        .map_err(|e| EngineError::Pdfium(format!("lưu file: {}", crate::pdfium_msg(&e))))?;

    // ---- CỔNG AN TOÀN cho sửa-trong-form: mọi thay đổi pixel phải nằm
    // TRONG vùng khối sửa; phần còn lại của trang phải y nguyên. Lệch → huỷ
    // output, giữ nguyên file gốc, lỗi rõ ràng.
    if let Some(tmp) = &surgery_tmp {
        let (page_w_pt, page_h_pt) = page_dims;
        let s = 500.0 / page_w_pt.max(1.0);
        let mut excl_px: Vec<(u32, u32, u32, u32)> = Vec::new();
        {
            let mut push_rect = |r: &Rect, pad: f32| {
                let x0 = ((r.left - pad) * s).max(0.0) as u32;
                let x1 = ((r.right + pad) * s).max(0.0) as u32;
                let y0 = ((page_h_pt - r.top - pad) * s).max(0.0) as u32;
                let y1 = ((page_h_pt - r.bottom + pad) * s).max(0.0) as u32;
                excl_px.push((x0, y0, x1.max(x0 + 1), y1.max(y0 + 1)));
            };
            for r in &nested_excl {
                push_rect(r, 4.0);
            }
            for (opi, plan) in &reflow_plans {
                let n = reflow_out_lines
                    .get(opi)
                    .copied()
                    .unwrap_or(plan.line_styles.len()) as f32;
                push_rect(
                    &Rect {
                        left: plan.left,
                        right: plan.left + plan.width * 1.4,
                        top: plan.first_baseline + plan.line_advance,
                        bottom: plan.first_baseline - plan.line_advance * (n + 1.0),
                    },
                    6.0,
                );
            }
        }
        let mm = crate::render::page_render_mismatch_masked(
            pdfium, input, output, page_index, 500, &excl_px,
        )?;
        let _ = std::fs::remove_file(tmp);
        if mm > 0.005 {
            let _ = std::fs::remove_file(output);
            return Err(EngineError::Pdfium(format!(
                "sửa trong form làm lệch hiển thị NGOÀI vùng sửa ({:.1}% điểm ảnh) — đã huỷ để bảo toàn file (cấu trúc file chưa hỗ trợ)",
                mm * 100.0
            )));
        }
    }
    Ok(())
}
