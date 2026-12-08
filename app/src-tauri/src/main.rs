// Ẩn cửa sổ console trên Windows ở bản release.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::path::PathBuf;

use base64::Engine as _;
use serde::Serialize;
use tauri_plugin_dialog::DialogExt;

mod cmd_bookmarks;
mod cmd_compare;
mod cmd_pagex;
mod cmd_docsec;
mod cmd_editx;
mod cmd_ai;
mod cmd_create;
mod cmd_formx;
mod cmd_signx;
mod runtime;
mod startup_watchdog;
#[allow(dead_code)] // write_pack chỉ dùng ở build.rs + test
mod runtime_pack;

/// Thư mục gốc workspace (app/src-tauri -> ../../).
fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
}

/// Đảm bảo engine tìm thấy pdfium.dll (dev: ở gốc workspace).
fn ensure_pdfium_env() {
    if std::env::var("FOFREEXIT_PDFIUM_PATH").is_err() {
        std::env::set_var("FOFREEXIT_PDFIUM_PATH", workspace_root());
    }
}

mod cmd_annot;

/// PDFium DÙNG CHUNG cho cả tiến trình, khởi tạo 1 lần và không bao giờ huỷ
/// (trước đây mỗi lệnh nạp lại pdfium.dll + FPDF_InitLibrary/DestroyLibrary).
///
/// PDFium KHÔNG thread-safe, và feature `thread_safe` của pdfium-render KHÔNG
/// khoá từng lời gọi FFI: nó giữ 1 khoá toàn cục từ FPDF_InitLibrary tới
/// FPDF_DestroyLibrary (tức suốt đời 1 `Pdfium`). Instance dùng chung không bao
/// giờ drop → khoá đó vô tác dụng, nên app tự tuần tự hoá: `pdfium()` trả về
/// [PdfiumGuard] giữ [PDFIUM_LOCK] suốt lệnh (như trước đây mỗi lệnh giữ 1
/// instance riêng). Thiếu khoá này, các lệnh async chạy PDFium song song trên
/// nhiều luồng → hỏng heap / access violation (0xC0000374, 0xC0000005).
static PDFIUM: std::sync::OnceLock<pdfium_render::prelude::Pdfium> = std::sync::OnceLock::new();
static PDFIUM_INIT: std::sync::Mutex<()> = std::sync::Mutex::new(());
static PDFIUM_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

thread_local! {
    /// Số [PdfiumGuard] đang sống trên luồng này — `pdfium()` gọi lồng (lệnh gọi
    /// hàm phụ cũng lấy pdfium) không tự khoá chết.
    static PDFIUM_DEPTH: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

fn pdfium_instance() -> Result<&'static pdfium_render::prelude::Pdfium, String> {
    if let Some(p) = PDFIUM.get() {
        return Ok(p);
    }
    let _guard = PDFIUM_INIT.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(p) = PDFIUM.get() {
        return Ok(p);
    }
    ensure_pdfium_env();
    let p = ff_engine::bind_pdfium().map_err(|e| e.to_string())?;
    Ok(PDFIUM.get_or_init(|| p))
}

/// Quyền dùng PDFium độc quyền cho tới khi drop (deref ra `&Pdfium`).
pub(crate) struct PdfiumGuard {
    pdfium: &'static pdfium_render::prelude::Pdfium,
    _lock: Option<std::sync::MutexGuard<'static, ()>>,
}

impl std::ops::Deref for PdfiumGuard {
    type Target = pdfium_render::prelude::Pdfium;
    fn deref(&self) -> &Self::Target {
        self.pdfium
    }
}

impl Drop for PdfiumGuard {
    fn drop(&mut self) {
        PDFIUM_DEPTH.with(|d| d.set(d.get().saturating_sub(1)));
    }
}

pub(crate) fn pdfium() -> Result<PdfiumGuard, String> {
    let pdfium = pdfium_instance()?;
    let lock = if PDFIUM_DEPTH.with(|d| d.get()) > 0 {
        None
    } else {
        Some(PDFIUM_LOCK.lock().unwrap_or_else(|e| e.into_inner()))
    };
    PDFIUM_DEPTH.with(|d| d.set(d.get() + 1));
    Ok(PdfiumGuard { pdfium, _lock: lock })
}

// ---- Kiểm tra tham số đến từ UI / tự động hoá ----

/// Bề rộng render tối đa (px). KHÔNG phải giới hạn thẩm mỹ: engine đặt chiều
/// cao tối đa bằng `width as i32 * 4` (crates/ff-engine/src/render.rs:82) nên
/// `width` ≥ 2^29 làm phép nhân TRÀN i32 → luồng render panic. Với các lệnh
/// `#[tauri::command(async)]` panic đó KHÔNG được trả về frontend: lời gọi
/// treo vĩnh viễn (trang không bao giờ hiện). 50_000px đã lớn hơn mọi nhu cầu
/// thật (A4 ở zoom 5× trên màn 2× DPI ≈ 8_200px).
pub(crate) const MAX_RENDER_WIDTH: u32 = 50_000;

/// Bề rộng render hợp lệ (mọi lệnh nhận `width` từ frontend đều phải gọi).
pub(crate) fn check_render_width(width: u32) -> Result<(), String> {
    if width == 0 {
        return Err("bề rộng render phải lớn hơn 0".into());
    }
    if width > MAX_RENDER_WIDTH {
        return Err(format!("bề rộng render tối đa là {MAX_RENDER_WIDTH}px (nhận {width}px)"));
    }
    Ok(())
}

/// Đường dẫn TỆP ghi ra: kiểm tra trước khi chạy việc nặng, để người dùng thấy
/// thông báo rõ ràng thay cho lỗi hệ điều hành thô bằng tiếng Anh
/// ("The system cannot find the path specified. (os error 3)", "Access is
/// denied. (os error 5)"…) sau khi đã chờ xử lý xong.
pub(crate) fn check_output_path(output: &str) -> Result<(), String> {
    if output.trim().is_empty() {
        return Err("chưa chọn nơi lưu".into());
    }
    let p = std::path::Path::new(output);
    if p.is_dir() {
        return Err(format!("nơi lưu là một thư mục, không phải tệp: {output}"));
    }
    match p.parent() {
        Some(dir) if !dir.as_os_str().is_empty() && !dir.is_dir() => {
            Err(format!("thư mục lưu không tồn tại: {}", dir.display()))
        }
        _ => Ok(()),
    }
}

/// Như [check_output_path] nhưng TỪ CHỐI ghi đè tệp đã có mang phần mở rộng
/// KHÁC loại sắp ghi — tạo Digital ID (.pem/.pfx) chọn nhầm tệp .pdf của người
/// dùng sẽ phá huỷ tài liệu đó mà vẫn báo thành công. Ghi đè đúng loại (tạo lại
/// Digital ID cũ) vẫn cho phép.
pub(crate) fn check_output_new_kind(output: &str, exts: &[&str]) -> Result<(), String> {
    check_output_path(output)?;
    let p = std::path::Path::new(output);
    if !p.is_file() {
        return Ok(());
    }
    let ext = p
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    if exts.iter().any(|e| *e == ext) {
        return Ok(());
    }
    Err(format!(
        "tệp đã tồn tại và không phải định dạng {} — chọn tên khác để không ghi đè nhầm: {output}",
        exts.join("/")
    ))
}

/// Đường dẫn THƯ MỤC ghi ra (tách tệp, xử lý lô, đánh số Bates…).
pub(crate) fn check_output_dir(dir: &str) -> Result<(), String> {
    if dir.trim().is_empty() {
        return Err("chưa chọn thư mục lưu".into());
    }
    let p = std::path::Path::new(dir);
    if p.is_file() {
        return Err(format!("nơi lưu là một tệp, không phải thư mục: {dir}"));
    }
    if !p.is_dir() {
        return Err(format!("thư mục lưu không tồn tại: {dir}"));
    }
    Ok(())
}

/// Thư mục ghi ra cho các lệnh TỰ TẠO thư mục khi chưa có (xuất ảnh,
/// LibreOffice): chỉ chặn trường hợp đường dẫn đó đang là một TỆP — nếu không
/// lệnh chạy xong mới báo "Cannot create a file when that file already exists.
/// (os error 183)".
pub(crate) fn check_output_dir_creatable(dir: &str) -> Result<(), String> {
    if dir.trim().is_empty() {
        return Err("chưa chọn thư mục lưu".into());
    }
    if std::path::Path::new(dir).is_file() {
        return Err(format!("nơi lưu là một tệp, không phải thư mục: {dir}"));
    }
    Ok(())
}

/// Mẩu tên tệp do người dùng nhập (tiền tố khi tách tệp, hậu tố xử lý lô…).
/// Nó được GHÉP vào tên tệp rồi join với thư mục đích, nên dấu phân cách thư
/// mục hay ổ đĩa trong đó làm tệp kết quả rơi RA NGOÀI thư mục đã chọn và có
/// thể đè tệp bất kỳ của người dùng (vd hậu tố "/../../x").
pub(crate) fn check_name_part(label: &str, name: &str) -> Result<(), String> {
    match name.chars().find(|c| "/\\:<>\"|?*".contains(*c) || c.is_control()) {
        Some(c) => Err(format!("{label} chứa ký tự không dùng được cho tên tệp: {c:?}")),
        None => Ok(()),
    }
}

/// Lệnh qpdf (tối ưu / mã hoá / gỡ mật khẩu) KHÔNG ghi đè được tệp nguồn: qpdf
/// từ chối và in ra trang trợ giúp, lọt tới người dùng thành thông báo vô
/// nghĩa ("qpdf lỗi: qpdf --help general help and a topic list").
pub(crate) fn check_distinct(input: &str, output: &str) -> Result<(), String> {
    let same = std::path::Path::new(input) == std::path::Path::new(output)
        || match (std::fs::canonicalize(input), std::fs::canonicalize(output)) {
            (Ok(a), Ok(b)) => a == b,
            _ => false,
        };
    if same {
        Err("tệp nguồn và tệp đích phải khác nhau — hãy chọn tên tệp khác".into())
    } else {
        Ok(())
    }
}

// ---- Kiểu dữ liệu trả về frontend ----

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PageMeta {
    index: u16,
    /// Kích thước hiển thị (đã áp /Rotate) — khung ảnh render.
    width_pt: f32,
    height_pt: f32,
    /// /Rotate hiệu lực: 0/90/180/270 (chiều kim đồng hồ).
    rotation: u16,
    /// Hộp trang hiển thị (CropBox ∩ MediaBox) trong không gian PDF CHƯA xoay
    /// — cùng không gian với char box / annotation / redaction.
    box_left: f32,
    box_bottom: f32,
    box_width: f32,
    box_height: f32,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct OutlineMeta {
    title: String,
    page_index: Option<u16>,
    level: u32,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DocMeta {
    page_count: u16,
    pages: Vec<PageMeta>,
    outline: Vec<OutlineMeta>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RectMeta {
    left: f32,
    bottom: f32,
    right: f32,
    top: f32,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SearchHitMeta {
    page_index: u16,
    char_start: usize,
    char_len: usize,
    rect: Option<RectMeta>,
}

// ---- Commands ----

/// Mở tài liệu: trả số trang, kích thước từng trang, và outline.
#[tauri::command(async)]
fn open_document(path: String) -> Result<DocMeta, String> {
    let pdfium = pdfium()?;
    let p = PathBuf::from(&path);

    // 1 lần phân tích file cho cả kích thước trang lẫn outline.
    let (dims, outline) = ff_engine::doc_overview(&pdfium, &p, None).map_err(|e| e.to_string())?;

    Ok(DocMeta {
        page_count: dims.len() as u16,
        pages: dims
            .into_iter()
            .map(|d| PageMeta {
                index: d.index,
                width_pt: d.width_pt,
                height_pt: d.height_pt,
                rotation: d.rotation,
                box_left: d.box_left,
                box_bottom: d.box_bottom,
                box_width: d.box_width,
                box_height: d.box_height,
            })
            .collect(),
        outline: outline
            .into_iter()
            .map(|o| OutlineMeta {
                title: o.title,
                page_index: o.page_index,
                level: o.level,
            })
            .collect(),
    })
}

/// Render một trang ra data URL PNG với chiều rộng `width` px.
#[tauri::command(async)]
fn render_page(path: String, page: u16, width: u32) -> Result<String, String> {
    check_render_width(width)?;
    let pdfium = pdfium()?;
    let p = PathBuf::from(&path);
    let rendered =
        ff_engine::render::render_page(&pdfium, &p, page, width, None).map_err(|e| e.to_string())?;

    png_data_url(&rendered.image)
}

/// Ảnh trang → data URL PNG. Nén mức NHANH (fdeflate): ảnh trang render ra
/// liên tục khi cuộn/zoom nên tốc độ mã hoá quan trọng hơn vài % dung lượng —
/// mức nén mặc định chậm gấp nhiều lần với trang khổ lớn / màn hình HiDPI.
pub(crate) fn png_data_url(img: &image::DynamicImage) -> Result<String, String> {
    use image::codecs::png::{CompressionType, FilterType, PngEncoder};
    use image::ImageEncoder;
    let owned;
    let rgba: &image::RgbaImage = match img {
        image::DynamicImage::ImageRgba8(b) => b,
        other => {
            owned = other.to_rgba8();
            &owned
        }
    };
    let mut buf: Vec<u8> = Vec::with_capacity(rgba.as_raw().len() / 4);
    PngEncoder::new_with_quality(&mut buf, CompressionType::Fast, FilterType::Sub)
        .write_image(rgba.as_raw(), rgba.width(), rgba.height(), image::ExtendedColorType::Rgba8)
        .map_err(|e| e.to_string())?;
    let b64 = base64::engine::general_purpose::STANDARD.encode(&buf);
    Ok(format!("data:image/png;base64,{b64}"))
}

/// Tìm chuỗi trong tài liệu.
#[tauri::command(async)]
fn search_document(
    path: String,
    query: String,
    case_sensitive: bool,
) -> Result<Vec<SearchHitMeta>, String> {
    let pdfium = pdfium()?;
    let p = PathBuf::from(&path);
    let hits =
        ff_engine::search(&pdfium, &p, &query, case_sensitive, None).map_err(|e| e.to_string())?;
    Ok(hits
        .into_iter()
        .map(|h| SearchHitMeta {
            page_index: h.page_index,
            char_start: h.char_start,
            char_len: h.char_len,
            rect: h.rect.map(|r| RectMeta {
                left: r.left,
                bottom: r.bottom,
                right: r.right,
                top: r.top,
            }),
        })
        .collect())
}

/// Lấy text của một trang (cho chức năng copy).
#[tauri::command(async)]
fn page_text(path: String, page: u16) -> Result<String, String> {
    let pdfium = pdfium()?;
    let p = PathBuf::from(&path);
    ff_engine::extract_text(&pdfium, &p, page, None).map_err(|e| e.to_string())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CharBoxMeta {
    ch: String,
    left: f32,
    bottom: f32,
    right: f32,
    top: f32,
}

/// Hộp bao từng ký tự của một trang (dựng text-layer để chọn & copy).
#[tauri::command(async)]
fn page_text_layer(path: String, page: u16) -> Result<Vec<CharBoxMeta>, String> {
    let pdfium = pdfium()?;
    let p = PathBuf::from(&path);
    let boxes = ff_engine::page_char_boxes(&pdfium, &p, page, None).map_err(|e| e.to_string())?;
    Ok(boxes
        .into_iter()
        .map(|b| CharBoxMeta {
            ch: b.ch,
            left: b.left,
            bottom: b.bottom,
            right: b.right,
            top: b.top,
        })
        .collect())
}

/// Mở hộp thoại chọn file PDF; trả về đường dẫn đã chọn (hoặc None nếu huỷ).
#[tauri::command]
fn pick_pdf(app: tauri::AppHandle) -> Option<String> {
    app.dialog()
        .file()
        .add_filter("PDF", &["pdf"])
        .blocking_pick_file()
        .map(|fp| fp.to_string())
}

/// Hộp thoại chọn thư mục (dùng cho Tách file — chọn nơi lưu các phần).
#[tauri::command]
fn pick_dir(app: tauri::AppHandle) -> Option<String> {
    app.dialog().file().blocking_pick_folder().map(|fp| fp.to_string())
}

/// Hộp thoại lưu file PDF; trả về đường dẫn (hoặc None nếu huỷ).
#[tauri::command]
fn pick_save_pdf(app: tauri::AppHandle) -> Option<String> {
    app.dialog()
        .file()
        .add_filter("PDF", &["pdf"])
        .set_file_name("annotated.pdf")
        .blocking_save_file()
        .map(|fp| fp.to_string())
}

/// Hộp chữ nhật đơn giản (1 quad) dùng cho `AnnotSpecDto.quads`.
#[derive(serde::Serialize, serde::Deserialize, Clone, Copy)]
#[serde(rename_all = "camelCase")]
struct RectDto {
    left: f32,
    bottom: f32,
    right: f32,
    top: f32,
}

/// DTO nhận từ frontend cho một annotation.
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct AnnotSpecDto {
    kind: String,
    page_index: u16,
    left: f32,
    bottom: f32,
    right: f32,
    top: f32,
    /// Highlight/Underline/Strikeout theo text nhiều dòng: 1 quad/dòng.
    /// Rỗng/thiếu → engine suy ra 1 quad duy nhất từ left/bottom/right/top.
    #[serde(default)]
    quads: Vec<RectDto>,
    color: [u8; 4],
    contents: Option<String>,
    #[serde(default = "default_font_size")]
    font_size: f32,
    #[serde(default)]
    bold: bool,
    #[serde(default)]
    italic: bool,
    #[serde(default)]
    underline: bool,
}

fn default_font_size() -> f32 {
    14.0
}

/// Tạo annotation theo specs rồi lưu sang `output`.
#[tauri::command(async)]
fn apply_annotations(
    input: String,
    output: String,
    specs: Vec<AnnotSpecDto>,
) -> Result<(), String> {
    use ff_engine::{AnnotKind, AnnotSpec, Rect};
    check_output_path(&output)?;
    let pdfium = pdfium()?;
    let mut mapped = Vec::with_capacity(specs.len());
    for s in specs {
        let kind = match s.kind.as_str() {
            "highlight" => AnnotKind::Highlight,
            "underline" => AnnotKind::Underline,
            "strikeout" => AnnotKind::Strikeout,
            "square" => AnnotKind::Square,
            "freetext" => AnnotKind::FreeText,
            "note" => AnnotKind::Note,
            other => return Err(format!("loại annotation không hỗ trợ: {other}")),
        };
        mapped.push(AnnotSpec {
            kind,
            page_index: s.page_index,
            rect: Rect {
                left: s.left,
                bottom: s.bottom,
                right: s.right,
                top: s.top,
            },
            quads: s
                .quads
                .into_iter()
                .map(|q| Rect { left: q.left, bottom: q.bottom, right: q.right, top: q.top })
                .collect(),
            color: s.color,
            contents: s.contents,
            font_size: s.font_size,
            bold: s.bold,
            italic: s.italic,
            underline: s.underline,
        });
    }
    ff_engine::apply_annotations(
        &pdfium,
        std::path::Path::new(&input),
        std::path::Path::new(&output),
        &mapped,
    )
    .map_err(|e| e.to_string())
}

/// File PDF mẫu để mở khi khởi động — CHỈ bản build dev (chạy từ workspace,
/// có `corpus/`). Bản portable/phát hành: `workspace_root()` là đường dẫn máy
/// build (vd `D:\a\...` của CI) nên không bao giờ dùng; trả `None` → UI hiện
/// màn hình Bắt đầu (Mở tệp / Tệp gần đây) như Foxit.
#[tauri::command]
fn default_pdf() -> Option<String> {
    if !cfg!(debug_assertions) {
        return None;
    }
    let p = workspace_root().join("corpus").join("sample-multipage.pdf");
    p.is_file().then(|| p.to_string_lossy().into_owned())
}

/// File PDF được truyền qua command-line (Explorer gọi `fofreexit-app.exe "C:\...\a.pdf"`
/// khi double-click hoặc "Open with FoFreeXit"). `None` nếu mở app trực tiếp (không kèm file).
#[tauri::command]
fn initial_file() -> Option<String> {
    let arg = std::env::args().nth(1)?;
    let path = std::path::PathBuf::from(&arg);
    let is_pdf = path
        .extension()
        .map(|e| e.eq_ignore_ascii_case("pdf"))
        .unwrap_or(false);
    if is_pdf && path.exists() {
        Some(arg)
    } else {
        None
    }
}

// ==================== Phase 3: Tổ chức trang ====================

/// Nếu PDFium không mở thẳng được `path` (file hỏng xref/trailer), dùng QPDF
/// repair rồi trả về đường dẫn file tạm đã sửa — frontend mở lại bằng path đó.
/// Trả về chính `path` nếu mở thẳng được (không cần repair).
#[tauri::command(async)]
fn ensure_openable(path: String, password: Option<String>) -> Result<String, String> {
    let pdfium = pdfium()?;
    let usable = ff_engine::ensure_openable(&pdfium, std::path::Path::new(&path), password.as_deref())
        .map_err(|e| e.to_string())?;
    Ok(usable.to_string_lossy().into_owned())
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct PagePlanEntryDto {
    /// "existing" | "blank"
    kind: String,
    source: Option<String>,
    src_index: Option<u16>,
    width_pt: Option<f32>,
    height_pt: Option<f32>,
    #[serde(default)]
    rotation_delta: i32,
    crop: Option<RectDto>,
}

fn plan_entry_from_dto(d: PagePlanEntryDto) -> Result<ff_engine::PagePlanEntry, String> {
    let page = match d.kind.as_str() {
        "existing" => ff_engine::PageSource::Existing {
            source: d.source.map(PathBuf::from),
            src_index: d.src_index.ok_or("thiếu srcIndex cho khe 'existing'")?,
        },
        "blank" => ff_engine::PageSource::Blank {
            width_pt: d.width_pt.ok_or("thiếu widthPt cho khe 'blank'")?,
            height_pt: d.height_pt.ok_or("thiếu heightPt cho khe 'blank'")?,
        },
        other => return Err(format!("loại khe trang không hỗ trợ: {other}")),
    };
    Ok(ff_engine::PagePlanEntry {
        page,
        rotation_delta: d.rotation_delta,
        crop: d.crop.map(|c| ff_engine::Rect { left: c.left, bottom: c.bottom, right: c.right, top: c.top }),
    })
}

fn plan_entry_to_dto(e: &ff_engine::PagePlanEntry) -> PagePlanEntryDto {
    let (kind, source, src_index, width_pt, height_pt) = match &e.page {
        ff_engine::PageSource::Existing { source, src_index } => {
            ("existing".to_string(), source.as_ref().map(|p| p.to_string_lossy().into_owned()), Some(*src_index), None, None)
        }
        ff_engine::PageSource::Blank { width_pt, height_pt } => {
            ("blank".to_string(), None, None, Some(*width_pt), Some(*height_pt))
        }
    };
    PagePlanEntryDto {
        kind,
        source,
        src_index,
        width_pt,
        height_pt,
        rotation_delta: e.rotation_delta,
        crop: e.crop.map(|c| RectDto { left: c.left, bottom: c.bottom, right: c.right, top: c.top }),
    }
}

/// Plan "giữ nguyên" — điểm khởi đầu cho UI Tổ chức trang khi mở 1 file.
#[tauri::command(async)]
fn organize_identity_plan(path: String, password: Option<String>) -> Result<Vec<PagePlanEntryDto>, String> {
    let pdfium = pdfium()?;
    let plan = ff_engine::identity_plan(&pdfium, std::path::Path::new(&path), password.as_deref())
        .map_err(|e| e.to_string())?;
    Ok(plan.iter().map(plan_entry_to_dto).collect())
}

/// Áp dụng 1 plan trang đầy đủ (chèn/xoá/xoay/đảo/thay/crop) — dựng tài liệu
/// mới ghi ra `output`. `mainInput` dùng cho các khe `source: null`.
#[tauri::command(async)]
fn organize_apply(
    main_input: String,
    plan: Vec<PagePlanEntryDto>,
    output: String,
    password: Option<String>,
) -> Result<(), String> {
    check_output_path(&output)?;
    let pdfium = pdfium()?;
    let mapped: Vec<ff_engine::PagePlanEntry> =
        plan.into_iter().map(plan_entry_from_dto).collect::<Result<_, String>>()?;
    ff_engine::build_document(
        &pdfium,
        std::path::Path::new(&main_input),
        &mapped,
        std::path::Path::new(&output),
        password.as_deref(),
    )
    .map_err(|e| e.to_string())
}

/// Trích các trang `pages` (0-based, giữ thứ tự truyền vào) ra file mới.
#[tauri::command(async)]
fn organize_extract(
    input: String,
    pages: Vec<u16>,
    output: String,
    password: Option<String>,
) -> Result<(), String> {
    check_output_path(&output)?;
    let pdfium = pdfium()?;
    ff_engine::extract_pages(
        &pdfium,
        std::path::Path::new(&input),
        &pages,
        std::path::Path::new(&output),
        password.as_deref(),
    )
    .map_err(|e| e.to_string())
}

/// Trộn nhiều file PDF thành 1, theo đúng thứ tự `files`.
#[tauri::command(async)]
fn organize_merge(files: Vec<String>, output: String) -> Result<(), String> {
    check_output_path(&output)?;
    let pdfium = pdfium()?;
    let paths: Vec<PathBuf> = files.into_iter().map(PathBuf::from).collect();
    ff_engine::merge_files(&pdfium, &paths, std::path::Path::new(&output)).map_err(|e| e.to_string())
}

/// Tách `input` thành nhiều file, mỗi file tối đa `pages_per_file` trang.
/// Trả về danh sách đường dẫn đã ghi.
#[tauri::command(async)]
fn organize_split(
    input: String,
    pages_per_file: u16,
    out_dir: String,
    base_name: String,
    password: Option<String>,
) -> Result<Vec<String>, String> {
    check_output_dir(&out_dir)?;
    check_name_part("tiền tố tên tệp", &base_name)?;
    let pdfium = pdfium()?;
    let outputs = ff_engine::split_by_page_count(
        &pdfium,
        std::path::Path::new(&input),
        pages_per_file,
        std::path::Path::new(&out_dir),
        &base_name,
        password.as_deref(),
    )
    .map_err(|e| e.to_string())?;
    Ok(outputs.into_iter().map(|p| p.to_string_lossy().into_owned()).collect())
}

/// Dựng tạm tài liệu theo `plan` HIỆN TẠI (chưa lưu) ra 1 file tạm — dùng làm
/// "input" cho Watermark/Header-Footer khi người dùng đang có thay đổi tổ
/// chức trang (chèn/xoá/đảo/xoay/crop) chưa lưu, để 2 thao tác đó thấy đúng
/// trạng thái đang xem trên lưới, không phải file gốc còn trên đĩa.
#[tauri::command(async)]
fn organize_materialize(
    main_input: String,
    plan: Vec<PagePlanEntryDto>,
    password: Option<String>,
) -> Result<String, String> {
    let pdfium = pdfium()?;
    let mapped: Vec<ff_engine::PagePlanEntry> =
        plan.into_iter().map(plan_entry_from_dto).collect::<Result<_, String>>()?;
    let tmp = std::env::temp_dir().join(format!("ff_materialized_{}.pdf", std::process::id()));
    ff_engine::build_document(
        &pdfium,
        std::path::Path::new(&main_input),
        &mapped,
        &tmp,
        password.as_deref(),
    )
    .map_err(|e| e.to_string())?;
    Ok(tmp.to_string_lossy().into_owned())
}

pub(crate) fn render_temp_page(pdfium: &pdfium_render::prelude::Pdfium, path: &std::path::Path, page: u16, width: u32) -> Result<String, String> {
    check_render_width(width)?;
    let rendered = ff_engine::render::render_page(pdfium, path, page, width, None).map_err(|e| e.to_string())?;
    png_data_url(&rendered.image)
}

// ---------- Phase 4: Sửa nội dung (Edit) ----------

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct ObjectInfoDto {
    index: u16,
    kind: String,
    rect: RectDto,
    /// Object nằm trong Form XObject (sửa text OK, kéo/resize chưa hỗ trợ).
    nested: bool,
    /// Form đã liệt kê con riêng — UI bỏ khung của form này.
    expanded: bool,
    text: Option<String>,
    font_name: Option<String>,
    font_family: Option<String>,
    font_bold: Option<bool>,
    font_italic: Option<bool>,
    font_embedded: Option<bool>,
    font_size: Option<f32>,
    color: Option<[u8; 4]>,
    /// Viền/nền/độ mờ/góc xoay/kích thước ảnh (panel Format — cmd_editx).
    #[serde(flatten)]
    extra: cmd_editx::ObjExtraDto,
}

/// Liệt kê page object của 1 trang để UI vẽ overlay chỉnh sửa.
#[tauri::command(async)]
fn edit_list_objects(path: String, page: u16, password: Option<String>) -> Result<Vec<ObjectInfoDto>, String> {
    let pdfium = pdfium()?;
    let objs = ff_engine::list_objects(&pdfium, std::path::Path::new(&path), page, password.as_deref())
        .map_err(|e| e.to_string())?;
    Ok(objs
        .into_iter()
        .map(|o| ObjectInfoDto {
            extra: cmd_editx::obj_extra(&o), // đứng ĐẦU: mượn `o` trước khi các field bị move
            index: o.index,
            kind: o.kind.as_str().to_string(),
            rect: RectDto { left: o.rect.left, bottom: o.rect.bottom, right: o.rect.right, top: o.rect.top },
            nested: o.nested,
            expanded: o.expanded,
            text: o.text,
            font_name: o.font_name,
            font_family: o.font_family,
            font_bold: o.font_bold,
            font_italic: o.font_italic,
            font_embedded: o.font_embedded,
            font_size: o.font_size,
            color: o.color,
        })
        .collect())
}

/// TỰ ĐĂNG KÝ "Open with" mỗi lần khởi động (HKCU — không cần admin): bản
/// portable hay bị di chuyển/ghi đè → entry Applications trong registry trỏ
/// đường dẫn exe CŨ, Windows không khởi chạy được và hiện lại hộp "chọn ứng
/// dụng khác". Ghi lại command trỏ exe HIỆN TẠI + ProgID cho .pdf để
/// FoFreeXit luôn có mặt (và chạy được) trong menu Open with.
#[cfg(windows)]
fn register_open_with() {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let Ok(exe) = std::env::current_exe() else { return };
    let exe_s = exe.to_string_lossy().to_string();
    let open_cmd = format!("\"{exe_s}\" \"%1\"");
    let icon = format!("\"{exe_s}\",0");
    let reg = |args: &[&str]| {
        let _ = std::process::Command::new("reg")
            .args(args)
            .creation_flags(CREATE_NO_WINDOW)
            .status();
    };
    // Entry của picker "Choose another app" (Windows tạo khi user browse exe).
    reg(&[
        "add",
        r"HKCU\Software\Classes\Applications\FoFreeXit.exe\shell\open\command",
        "/ve", "/t", "REG_SZ", "/d", &open_cmd, "/f",
    ]);
    reg(&[
        "add",
        r"HKCU\Software\Classes\Applications\FoFreeXit.exe",
        "/v", "FriendlyAppName", "/t", "REG_SZ", "/d", "FoFreeXit", "/f",
    ]);
    // ProgID riêng + gắn vào danh sách Open With của .pdf.
    reg(&[
        "add",
        r"HKCU\Software\Classes\FoFreeXit.pdf\shell\open\command",
        "/ve", "/t", "REG_SZ", "/d", &open_cmd, "/f",
    ]);
    reg(&[
        "add",
        r"HKCU\Software\Classes\FoFreeXit.pdf",
        "/ve", "/t", "REG_SZ", "/d", "Tài liệu PDF (FoFreeXit)", "/f",
    ]);
    reg(&[
        "add",
        r"HKCU\Software\Classes\FoFreeXit.pdf\DefaultIcon",
        "/ve", "/t", "REG_SZ", "/d", &icon, "/f",
    ]);
    reg(&[
        "add",
        r"HKCU\Software\Classes\.pdf\OpenWithProgids",
        "/v", "FoFreeXit.pdf", "/t", "REG_SZ", "/d", "", "/f",
    ]);
}

#[cfg(not(windows))]
fn register_open_with() {}

/// Bytes (base64) của font ĐÓNG GÓI theo app (Noto) — lưới đỡ WYSIWYG cho ô
/// sửa: glyph không có trong subset nhúng (ký tự mới gõ) hay font không
/// nhúng đều rơi về font này, KHÔNG rơi về font hệ điều hành.
#[tauri::command(async)]
fn app_font_data(kind: String) -> Result<String, String> {
    let name = match kind.as_str() {
        "sans-regular" => "NotoSans-Regular.ttf",
        "sans-bold" => "NotoSans-Bold.ttf",
        "sans-italic" => "NotoSans-Italic.ttf",
        "sans-bolditalic" => "NotoSans-BoldItalic.ttf",
        "mono-regular" => "NotoSansMono-Regular.ttf",
        "mono-bold" => "NotoSansMono-Bold.ttf",
        "serif-regular" => "NotoSerif-Regular.ttf",
        "serif-bold" => "NotoSerif-Bold.ttf",
        "serif-italic" => "NotoSerif-Italic.ttf",
        "serif-bolditalic" => "NotoSerif-BoldItalic.ttf",
        // Gói CJK tuỳ chọn (scripts/fetch-fonts-cjk.ps1) — không có file thì
        // trả lỗi, UI tự rơi về font CJK hệ thống.
        "cjk-regular" => "NotoSansCJK-Regular.ttc",
        "cjk-bold" => "NotoSansCJK-Bold.ttc",
        _ => return Err(format!("kind font không hợp lệ: {kind}")),
    };
    let dir = std::env::var("FOFREEXIT_FONTS_PATH")
        .map_err(|_| "app không kèm bộ font (thiếu thư mục fonts/)".to_string())?;
    let bytes = std::fs::read(std::path::Path::new(&dir).join(name))
        .map_err(|e| format!("đọc font {name}: {e}"))?;
    Ok(base64::engine::general_purpose::STANDARD.encode(&bytes))
}

/// Bytes font NHÚNG của 1 text run (base64) — UI đăng ký FontFace để ô sửa
/// hiển thị đúng font tài liệu thay vì font hệ thống gần giống.
#[tauri::command(async)]
fn edit_font_data(path: String, page: u16, index: u16, password: Option<String>) -> Result<String, String> {
    let pdfium = pdfium()?;
    let data = ff_engine::font_data(&pdfium, std::path::Path::new(&path), page, index, password.as_deref())
        .map_err(|e| e.to_string())?;
    Ok(base64::engine::general_purpose::STANDARD.encode(&data))
}

/// 1 thao tác sửa nội dung (tagged theo field `op`). Field thừa cho mỗi loại để None/mặc định.
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct EditOpDto {
    /// "transform" | "setText" | "delete" | "replaceImage" | "addText" | "addImage" | "addImageDisplay"
    op: String,
    #[serde(default)]
    index: u16,
    #[serde(default)]
    dx: f32,
    #[serde(default)]
    dy: f32,
    #[serde(default = "one")]
    sx: f32,
    #[serde(default = "one")]
    sy: f32,
    #[serde(default)]
    text: String,
    font_size: Option<f32>,
    color: Option<[u8; 4]>,
    /// setText/addText: None = giữ font gốc; Some = đổi sang family này.
    font_family: Option<String>,
    /// setText: None = giữ kiểu gốc. addText: None ≙ false.
    bold: Option<bool>,
    italic: Option<bool>,
    #[serde(default)]
    x: f32,
    #[serde(default)]
    y: f32,
    #[serde(default)]
    width_pt: f32,
    #[serde(default)]
    height_pt: f32,
    #[serde(default)]
    image_path: String,
    /// reflowText: index các run của khối đoạn văn.
    #[serde(default)]
    indices: Vec<u16>,
    /// reflowText nhiều style: mỗi dòng cứng = danh sách đoạn (text + run
    /// mang style). None/thiếu = khối 1 style.
    #[serde(default)]
    rich_lines: Option<Vec<Vec<RichSegDto>>>,
    /// Field của op object mới (rotate/flip/cropImage/addShape/arrange...).
    #[serde(flatten)]
    extra: cmd_editx::EditExtraDto,
}

/// 1 đoạn cùng style trong reflow nhiều-style. `bold`/`italic`: override
/// người dùng đặt riêng cho đoạn (bôi đen 1 chữ bấm B/I) — None = theo run.
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct RichSegDto {
    text: String,
    style: u16,
    #[serde(default)]
    bold: Option<bool>,
    #[serde(default)]
    italic: Option<bool>,
}

fn one() -> f32 {
    1.0
}

fn edit_op_from_dto(d: EditOpDto) -> Result<ff_engine::EditOp, String> {
    Ok(match d.op.as_str() {
        "transform" => ff_engine::EditOp::Transform { index: d.index, dx: d.dx, dy: d.dy, sx: d.sx, sy: d.sy },
        "setText" => ff_engine::EditOp::SetText {
            index: d.index,
            text: d.text,
            font_size: d.font_size,
            color: d.color,
            font_family: d.font_family,
            bold: d.bold,
            italic: d.italic,
        },
        "delete" => ff_engine::EditOp::Delete { index: d.index },
        "replaceImage" => ff_engine::EditOp::ReplaceImage { index: d.index, image_path: d.image_path },
        "addText" => ff_engine::EditOp::AddText {
            x: d.x,
            y: d.y,
            text: d.text,
            font_size: d.font_size.unwrap_or(14.0),
            color: d.color.unwrap_or([0, 0, 0, 255]),
            font_family: d.font_family,
            bold: d.bold.unwrap_or(false),
            italic: d.italic.unwrap_or(false),
        },
        "reflowText" => ff_engine::EditOp::ReflowText {
            indices: d.indices,
            text: d.text,
            rich: d.rich_lines.map(|lines| {
                lines
                    .into_iter()
                    .map(|line| {
                        line.into_iter()
                            .map(|s| ff_engine::RichSeg {
                                text: s.text,
                                style: s.style,
                                bold: s.bold,
                                italic: s.italic,
                            })
                            .collect()
                    })
                    .collect()
            }),
        },
        "addImage" => ff_engine::EditOp::AddImage {
            x: d.x,
            y: d.y,
            width_pt: d.width_pt,
            height_pt: d.height_pt,
            image_path: d.image_path,
        },
        "addImageDisplay" => ff_engine::EditOp::AddImageDisplay {
            x: d.x,
            y: d.y,
            width_pt: d.width_pt,
            height_pt: d.height_pt,
            image_path: d.image_path,
        },
        other => return cmd_editx::edit_op_extra(other, d.index, d.indices, &d.extra),
    })
}

/// Áp các thao tác sửa nội dung lên trang `page`, ghi ra `output`.
#[tauri::command(async)]
fn edit_apply(
    input: String,
    page: u16,
    ops: Vec<EditOpDto>,
    output: String,
    password: Option<String>,
) -> Result<(), String> {
    check_output_path(&output)?;
    let pdfium = pdfium()?;
    let mapped: Vec<ff_engine::EditOp> = ops.into_iter().map(edit_op_from_dto).collect::<Result<_, String>>()?;
    ff_engine::apply_edits(
        &pdfium,
        std::path::Path::new(&input),
        page,
        &mapped,
        std::path::Path::new(&output),
        password.as_deref(),
    )
    .map_err(|e| e.to_string())
}

/// Áp `ops` rồi ghi ra 1 file PDF tạm MỚI (duy nhất), trả về đường dẫn — dùng
/// cho mô hình "materialize tức thì" ở UI: mỗi thao tác sửa tạo 1 bản làm việc
/// mới để đọc lại object + render WYSIWYG, và để undo quay về bản trước.
#[tauri::command(async)]
fn edit_apply_to_temp(input: String, page: u16, ops: Vec<EditOpDto>, password: Option<String>) -> Result<String, String> {
    let pdfium = pdfium()?;
    let mapped: Vec<ff_engine::EditOp> = ops.into_iter().map(edit_op_from_dto).collect::<Result<_, String>>()?;
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let out = std::env::temp_dir().join(format!("ff_edit_{}_{}.pdf", std::process::id(), nanos));
    ff_engine::apply_edits(
        &pdfium,
        std::path::Path::new(&input),
        page,
        &mapped,
        &out,
        password.as_deref(),
    )
    .map_err(|e| e.to_string())?;
    Ok(out.to_string_lossy().into_owned())
}

/// Xem trước WYSIWYG: áp `ops` vào file tạm rồi render trang `page` ra PNG.
#[tauri::command(async)]
fn edit_preview(input: String, page: u16, ops: Vec<EditOpDto>, width: u32, password: Option<String>) -> Result<String, String> {
    check_render_width(width)?;
    let pdfium = pdfium()?;
    let mapped: Vec<ff_engine::EditOp> = ops.into_iter().map(edit_op_from_dto).collect::<Result<_, String>>()?;
    let tmp = std::env::temp_dir().join(format!("ff_preview_edit_{}.pdf", std::process::id()));
    ff_engine::apply_edits(&pdfium, std::path::Path::new(&input), page, &mapped, &tmp, password.as_deref())
        .map_err(|e| e.to_string())?;
    let result = render_temp_page(&pdfium, &tmp, page, width);
    let _ = std::fs::remove_file(&tmp);
    result
}

// ---------- Phase 5: Bảo mật ----------

/// Vùng redact của 1 trang: rects theo [left, bottom, right, top] (điểm PDF).
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct RedactPageDto {
    page: u16,
    rects: Vec<[f32; 4]>,
}

/// Redact THẬT nhiều trang: áp tuần tự qua file tạm, trả tổng số object đã
/// xoá/bôi đen.
#[tauri::command(async)]
fn redact_apply(
    input: String,
    areas: Vec<RedactPageDto>,
    output: String,
    password: Option<String>,
) -> Result<usize, String> {
    if areas.is_empty() {
        return Err("chưa đánh dấu vùng redact nào".into());
    }
    check_output_path(&output)?;
    let pdfium = pdfium()?;
    let mut total = 0usize;
    let mut cur = std::path::PathBuf::from(&input);
    let mut temps: Vec<std::path::PathBuf> = Vec::new();
    let n = areas.len();
    for (i, a) in areas.iter().enumerate() {
        let rects: Vec<ff_engine::Rect> = a
            .rects
            .iter()
            .map(|r| ff_engine::Rect { left: r[0], bottom: r[1], right: r[2], top: r[3] })
            .collect();
        let dst = if i + 1 == n {
            std::path::PathBuf::from(&output)
        } else {
            std::env::temp_dir().join(format!("ff_redact_{}_{}.pdf", std::process::id(), i))
        };
        total += ff_engine::redact_areas(&pdfium, &cur, a.page, &rects, &dst, password.as_deref())
            .map_err(|e| e.to_string())?;
        if i > 0 {
            temps.push(cur.clone());
        }
        cur = dst;
    }
    for t in temps {
        let _ = std::fs::remove_file(t);
    }
    Ok(total)
}

/// Đặt mật khẩu + quyền hạn (AES-256 qua qpdf).
#[tauri::command(async)]
#[allow(clippy::too_many_arguments)]
fn security_encrypt(
    input: String,
    output: String,
    user_password: String,
    owner_password: String,
    allow_print: bool,
    allow_modify: bool,
    allow_extract: bool,
    allow_annotate: bool,
) -> Result<(), String> {
    check_output_path(&output)?;
    check_distinct(&input, &output)?;
    ff_engine::encrypt_with_password_perms(
        std::path::Path::new(&input),
        std::path::Path::new(&output),
        &user_password,
        &owner_password,
        ff_engine::Permissions { allow_print, allow_modify, allow_extract, allow_annotate },
    )
    .map_err(|e| e.to_string())
}

/// Gỡ mật khẩu (cần đúng password hiện tại).
#[tauri::command(async)]
fn security_decrypt(input: String, password: String, output: String) -> Result<(), String> {
    check_output_path(&output)?;
    check_distinct(&input, &output)?;
    ff_engine::decrypt_remove_password(
        std::path::Path::new(&input),
        &password,
        std::path::Path::new(&output),
    )
    .map_err(|e| e.to_string())
}

/// Xoá metadata nhận dạng (/Info + XMP). File lạ (trailer phi chuẩn) được
/// chuẩn hoá qua qpdf trước khi lopdf xử lý.
#[tauri::command(async)]
fn security_strip_metadata(input: String, output: String) -> Result<(), String> {
    check_output_path(&output)?;
    let inp = std::path::Path::new(&input);
    let out = std::path::Path::new(&output);
    match ff_engine::strip_metadata(inp, out) {
        Ok(()) => Ok(()),
        Err(_) => {
            let norm = std::env::temp_dir().join(format!("ff_meta_norm_{}.pdf", std::process::id()));
            ff_engine::repair(inp, &norm).map_err(|e| e.to_string())?;
            let r = ff_engine::strip_metadata(&norm, out).map_err(|e| e.to_string());
            let _ = std::fs::remove_file(&norm);
            r
        }
    }
}

/// Lưu tối ưu: nén object stream + dọn object rác.
#[tauri::command(async)]
fn security_optimize(input: String, output: String) -> Result<(), String> {
    check_output_path(&output)?;
    check_distinct(&input, &output)?;
    ff_engine::optimize_save(std::path::Path::new(&input), std::path::Path::new(&output))
        .map_err(|e| e.to_string())
}

/// Tạo Digital ID tự ký (RSA-2048) ghi ra file PEM.
#[tauri::command(async)]
fn sig_create_id(common_name: String, output: String) -> Result<(), String> {
    check_output_new_kind(&output, &["pem"])?;
    ff_engine::generate_self_signed_id(&common_name, std::path::Path::new(&output))
        .map_err(|e| e.to_string())
}

/// Ký số `input` bằng identity PEM, ghi ra `output`.
#[tauri::command(async)]
fn sig_sign(
    input: String,
    id_pem: String,
    reason: String,
    signer_name: String,
    output: String,
) -> Result<(), String> {
    check_output_path(&output)?;
    ff_engine::sign_pdf(
        std::path::Path::new(&input),
        std::path::Path::new(&id_pem),
        &reason,
        &signer_name,
        std::path::Path::new(&output),
    )
    .map_err(|e| e.to_string())
}

/// Kết quả xác thực 1 chữ ký cho UI.
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct SignatureCheckDto {
    signer: String,
    crypto_valid: bool,
    digest_matches: bool,
    covers_document: bool,
    valid: bool,
    /// Danh tính người ký đáng tin (chuỗi chứng chỉ tới gốc tin cậy). Mặc định
    /// luôn false: `valid` chỉ nói về toàn vẹn toán học, không phải "đáng tin".
    identity_trusted: bool,
    problem: String,
}

/// Xác thực mọi chữ ký trong `input`.
#[tauri::command(async)]
fn sig_verify(input: String) -> Result<Vec<SignatureCheckDto>, String> {
    let checks =
        ff_engine::verify_signatures(std::path::Path::new(&input)).map_err(|e| e.to_string())?;
    Ok(checks
        .into_iter()
        .map(|c| SignatureCheckDto {
            signer: c.signer.clone(),
            crypto_valid: c.crypto_valid,
            digest_matches: c.digest_matches,
            covers_document: c.covers_document,
            valid: c.is_valid(),
            identity_trusted: c.identity_trusted,
            problem: c.problem.clone(),
        })
        .collect())
}

/// Hộp thoại chọn file bất kỳ (dùng cho chọn Digital ID .pem / PDF để xác thực).
#[tauri::command]
fn pick_any_file(app: tauri::AppHandle) -> Option<String> {
    app.dialog().file().blocking_pick_file().map(|fp| fp.to_string())
}

// ---------- Phase 6: Form (AcroForm) ----------

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct FormFieldDto {
    name: String,
    kind: String,
    value: Option<String>,
    page_index: Option<u16>,
    rect: Option<[f32; 4]>,
    on_state: Option<String>,
    options: Vec<String>,
    read_only: bool,
}

/// Liệt kê field của form. Chuẩn hoá qua qpdf nếu lopdf không đọc thẳng được.
#[tauri::command(async)]
fn form_list(path: String) -> Result<Vec<FormFieldDto>, String> {
    let p = std::path::Path::new(&path);
    let fields = match ff_engine::list_form_fields(p) {
        Ok(f) => f,
        Err(_) => {
            let norm = std::env::temp_dir().join(format!("ff_form_norm_{}.pdf", std::process::id()));
            ff_engine::repair(p, &norm).map_err(|e| e.to_string())?;
            let r = ff_engine::list_form_fields(&norm).map_err(|e| e.to_string());
            let _ = std::fs::remove_file(&norm);
            r?
        }
    };
    Ok(fields
        .into_iter()
        .map(|f| FormFieldDto {
            name: f.name,
            kind: f.kind.as_str().to_string(),
            value: f.value,
            page_index: f.page_index,
            rect: f.rect,
            on_state: f.on_state,
            options: f.options,
            read_only: f.read_only,
        })
        .collect())
}

#[derive(serde::Deserialize)]
struct FieldValueDto {
    name: String,
    value: String,
}

/// Điền form theo danh sách (tên, giá trị), ghi ra `output`.
///
/// Trước đây mỗi lệnh form chạy `normalized_for_lopdf`: phân tích TOÀN BỘ tệp
/// bằng lopdf chỉ để biết "lopdf có đọc nổi không", rồi vứt kết quả đi và để
/// engine phân tích lại từ đầu — tệp 126 trang mất thêm ~6 s mỗi lần lưu, và
/// tệp tạm của nó dùng tên cố định theo PID nên 2 lệnh chạy cùng lúc giẫm lên
/// nhau. Engine (`pdfobj::load`) đã TỰ chuẩn hoá qua qpdf khi lopdf từ chối
/// (test `readers_recover_from_broken_startxref`), nên bước đó là thừa.
#[tauri::command(async)]
fn form_fill(input: String, values: Vec<FieldValueDto>, output: String) -> Result<usize, String> {
    check_output_path(&output)?;
    let vals: Vec<ff_engine::FieldValue> = values
        .into_iter()
        .map(|v| ff_engine::FieldValue { name: v.name, value: v.value })
        .collect();
    ff_engine::fill_form_fields(std::path::Path::new(&input), &vals, std::path::Path::new(&output))
        .map_err(|e| e.to_string())
}

/// Flatten form (in giá trị vào trang, bỏ tương tác).
#[tauri::command(async)]
fn form_flatten(input: String, output: String, password: Option<String>) -> Result<(), String> {
    check_output_path(&output)?;
    let pdfium = pdfium()?;
    ff_engine::flatten_form(
        &pdfium,
        std::path::Path::new(&input),
        std::path::Path::new(&output),
        password.as_deref(),
    )
    .map_err(|e| e.to_string())
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct NewFieldDto {
    name: String,
    kind: String,
    page_index: u16,
    rect: [f32; 4],
    #[serde(default)]
    value: String,
    #[serde(default)]
    options: Vec<String>,
}

/// Tạo field mới (text/checkbox/combo).
#[tauri::command(async)]
fn form_create(input: String, fields: Vec<NewFieldDto>, output: String) -> Result<(), String> {
    check_output_path(&output)?;
    let mapped: Vec<ff_engine::NewField> = fields
        .into_iter()
        .map(|f| ff_engine::NewField {
            name: f.name,
            kind: match f.kind.as_str() {
                "checkbox" => ff_engine::FieldKind::Checkbox,
                "combo" => ff_engine::FieldKind::Combo,
                _ => ff_engine::FieldKind::Text,
            },
            page_index: f.page_index,
            rect: f.rect,
            value: f.value,
            options: f.options,
        })
        .collect();
    ff_engine::create_form_fields(std::path::Path::new(&input), &mapped, std::path::Path::new(&output))
        .map_err(|e| e.to_string())
}

/// Xuất dữ liệu form ra FDF hoặc CSV theo phần mở rộng của `output`.
#[tauri::command(async)]
fn form_export(input: String, output: String) -> Result<(), String> {
    let p = std::path::Path::new(&output);
    let inp = std::path::Path::new(&input);
    if output.to_lowercase().ends_with(".csv") {
        ff_engine::export_csv(inp, p).map_err(|e| e.to_string())
    } else {
        ff_engine::export_fdf(inp, p).map_err(|e| e.to_string())
    }
}

/// Import FDF vào form, ghi ra `output`.
#[tauri::command(async)]
fn form_import_fdf(input: String, fdf: String, output: String) -> Result<usize, String> {
    check_output_path(&output)?;
    ff_engine::import_fdf(std::path::Path::new(&input), std::path::Path::new(&fdf), std::path::Path::new(&output))
        .map_err(|e| e.to_string())
}

// ---------- Phase 7: OCR & Chuyển đổi ----------

/// OCR toàn bộ tài liệu (Tesseract) → thêm lớp text ẩn, trả số từ nhận dạng.
#[tauri::command(async)]
fn ocr_run(input: String, lang: String, output: String) -> Result<usize, String> {
    check_output_path(&output)?;
    let pdfium = pdfium()?;
    ff_engine::ocr_add_text_layer(
        &pdfium,
        std::path::Path::new(&input),
        &[],
        &lang,
        std::path::Path::new(&output),
        None,
    )
    .map_err(|e| e.to_string())
}

/// PDF → PNG mỗi trang theo DPI, trả danh sách file.
#[tauri::command(async)]
fn convert_images(input: String, out_dir: String, dpi: f32) -> Result<Vec<String>, String> {
    check_output_dir_creatable(&out_dir)?;
    let pdfium = pdfium()?;
    ff_engine::export_images(
        &pdfium,
        std::path::Path::new(&input),
        std::path::Path::new(&out_dir),
        dpi.clamp(36.0, 600.0),
        None,
    )
    .map(|v| v.into_iter().map(|p| p.to_string_lossy().into_owned()).collect())
    .map_err(|e| e.to_string())
}

/// PDF → TXT.
#[tauri::command(async)]
fn convert_txt(input: String, output: String) -> Result<(), String> {
    check_output_path(&output)?;
    check_distinct(&input, &output)?;
    let pdfium = pdfium()?;
    ff_engine::export_text(&pdfium, std::path::Path::new(&input), std::path::Path::new(&output), None)
        .map_err(|e| e.to_string())
}

/// PDF → DOCX. Ưu tiên LibreOffice (layout tốt hơn) nếu máy có; không có thì
/// dùng bộ chuyển tự viết (text + bố cục cơ bản). Trả tên engine đã dùng.
#[tauri::command(async)]
fn convert_docx(input: String, output: String) -> Result<String, String> {
    check_output_path(&output)?;
    check_distinct(&input, &output)?;
    let inp = std::path::Path::new(&input);
    let out = std::path::PathBuf::from(&output);
    if ff_engine::find_soffice().is_ok() {
        let dir = out.parent().map(|p| p.to_path_buf()).unwrap_or_else(std::env::temp_dir);
        match ff_engine::pdf_to_docx_via_soffice(inp, &dir) {
            Ok(produced) => {
                if produced != out {
                    std::fs::rename(&produced, &out)
                        .or_else(|_| std::fs::copy(&produced, &out).map(|_| ()))
                        .map_err(|e| e.to_string())?;
                    let _ = std::fs::remove_file(&produced);
                }
                return Ok("libreoffice".into());
            }
            Err(_) => { /* rơi xuống bộ tự viết */ }
        }
    }
    let pdfium = pdfium()?;
    ff_engine::export_docx(&pdfium, inp, &out, None).map_err(|e| e.to_string())?;
    Ok("basic".into())
}

/// Office (docx/xlsx/pptx/odt...) → PDF qua LibreOffice. Trả đường dẫn PDF.
#[tauri::command(async)]
fn office_convert(input: String, out_dir: String) -> Result<String, String> {
    check_output_dir_creatable(&out_dir)?;
    ff_engine::office_to_pdf(std::path::Path::new(&input), std::path::Path::new(&out_dir))
        .map(|p| p.to_string_lossy().into_owned())
        .map_err(|e| e.to_string())
}

/// Kiểm tra công cụ ngoài (cho UI hiện trạng thái).
#[tauri::command(async)]
fn convert_tools_status() -> serde_json::Value {
    serde_json::json!({
        "tesseract": ff_engine::find_tesseract().is_ok(),
        "soffice": ff_engine::find_soffice().is_ok(),
    })
}

/// Hộp thoại chọn file Office để chuyển sang PDF.
#[tauri::command]
fn pick_office_file(app: tauri::AppHandle) -> Option<String> {
    app.dialog()
        .file()
        .add_filter("Tài liệu Office", &["docx", "doc", "xlsx", "xls", "pptx", "ppt", "odt", "ods", "odp", "rtf"])
        .blocking_pick_file()
        .map(|fp| fp.to_string())
}

/// Hộp thoại lưu file theo đuôi tuỳ ý.
#[tauri::command]
fn pick_save_as(app: tauri::AppHandle, ext: String, name: String) -> Option<String> {
    app.dialog()
        .file()
        .add_filter(ext.to_uppercase(), &[ext.as_str()])
        .set_file_name(&name)
        .blocking_save_file()
        .map(|fp| fp.to_string())
}

/// Hộp thoại lưu file FDF.
#[tauri::command]
fn pick_save_data(app: tauri::AppHandle) -> Option<String> {
    app.dialog()
        .file()
        .add_filter("Dữ liệu form", &["fdf", "csv"])
        .set_file_name("form-data.fdf")
        .blocking_save_file()
        .map(|fp| fp.to_string())
}

/// Hộp thoại chọn file FDF để import.
#[tauri::command]
fn pick_fdf(app: tauri::AppHandle) -> Option<String> {
    app.dialog()
        .file()
        .add_filter("FDF", &["fdf"])
        .blocking_pick_file()
        .map(|fp| fp.to_string())
}

/// Hộp thoại lưu file PEM (Digital ID).
#[tauri::command]
fn pick_save_pem(app: tauri::AppHandle) -> Option<String> {
    app.dialog()
        .file()
        .add_filter("Digital ID (PEM)", &["pem"])
        .set_file_name("my-digital-id.pem")
        .blocking_save_file()
        .map(|fp| fp.to_string())
}

/// "Mở gói" mọi Form XObject của trang ra cấp trang (file Canva/Illustrator
/// gói cả trang vào form — PDFium không ghi lại được stream form nên phải
/// flatten trước khi sửa). Trả None nếu trang không có form (không tạo file).
#[tauri::command(async)]
fn edit_flatten_to_temp(input: String, page: u16, password: Option<String>) -> Result<Option<String>, String> {
    let pdfium = pdfium()?;
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let out = std::env::temp_dir().join(format!("ff_edit_flat_{}_{}.pdf", std::process::id(), nanos));
    let n = ff_engine::flatten_form_xobjects(
        &pdfium,
        std::path::Path::new(&input),
        page,
        &out,
        password.as_deref(),
    )
    .map_err(|e| e.to_string())?;
    if n == 0 {
        return Ok(None);
    }
    // CỔNG AN TOÀN: mở gói phải giữ nguyên hiển thị. Generator của PDFium
    // lossy với file phức tạp (font subset TRÙNG TÊN bị gộp làm mất glyph,
    // ảnh inline bị bỏ, z-order form lồng nhau xáo trộn) — so render 2 bản,
    // lệch quá 0.5% điểm ảnh → HUỶ, giữ nguyên file gốc.
    let mismatch =
        ff_engine::page_render_mismatch(&pdfium, std::path::Path::new(&input), &out, page, 500)
            .map_err(|e| e.to_string())?;
    if mismatch > 0.005 {
        let _ = std::fs::remove_file(&out);
        return Err(format!(
            "Trang gói nội dung trong Form XObject quá phức tạp — mở gói làm lệch hiển thị \
             {:.1}% điểm ảnh nên đã huỷ để bảo toàn file. Xem/chú thích vẫn bình thường; \
             SỬA NỘI DUNG file dạng này sẽ hỗ trợ ở bản sau.",
            mismatch * 100.0
        ));
    }
    Ok(Some(out.to_string_lossy().into_owned()))
}

/// Tệp tạm app tự tạo, được phép dọn: undo stack của chế độ sửa, bản GIẢI MÃ
/// của tệp có mật khẩu (bản rõ — không được để lại trên đĩa) và bản QPDF sửa.
const TEMP_PREFIXES: [&str; 3] = ["ff_edit_", "ff_decrypted_", "ff_repaired_"];

fn is_app_temp_pdf(name: &str) -> bool {
    name.ends_with(".pdf") && TEMP_PREFIXES.iter().any(|p| name.starts_with(p))
}

/// Dọn bản giải mã/sửa tạm còn sót từ phiên trước (app bị tắt ngang). Chỉ xoá
/// tệp cũ hơn 24 giờ — không đụng tệp của 1 cửa sổ FoFreeXit khác đang mở.
fn cleanup_stale_temps() {
    let Ok(rd) = std::fs::read_dir(std::env::temp_dir()) else { return };
    let day = std::time::Duration::from_secs(24 * 3600);
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if !(name.starts_with("ff_decrypted_") || name.starts_with("ff_repaired_")) || !name.ends_with(".pdf") {
            continue;
        }
        let old = e
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .map(|age| age > day)
            .unwrap_or(false);
        if old {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// Dọn các file làm việc tạm của app (xem [TEMP_PREFIXES]). Chỉ xoá file có tên
/// đúng tiền tố nằm đúng trong thư mục temp — không bao giờ đụng file người dùng.
#[tauri::command]
fn edit_cleanup(paths: Vec<String>) {
    let tmp = std::env::temp_dir();
    for p in paths {
        let path = std::path::PathBuf::from(&p);
        let name_ok = path
            .file_name()
            .and_then(|n| n.to_str())
            .map(is_app_temp_pdf)
            .unwrap_or(false);
        let dir_ok = path.parent().map(|d| d == tmp).unwrap_or(false);
        if name_ok && dir_ok {
            let _ = std::fs::remove_file(&path);
        }
    }
}

/// Hộp thoại chọn file ảnh (cho Thêm ảnh / Thay ảnh).
#[tauri::command]
fn pick_image(app: tauri::AppHandle) -> Option<String> {
    app.dialog()
        .file()
        .add_filter("Ảnh", &["png", "jpg", "jpeg", "bmp", "gif", "webp"])
        .blocking_pick_file()
        .map(|fp| fp.to_string())
}

fn main() {
    startup_watchdog::start();
    // Bản 1 file: pdfium.dll/qpdf/fonts nhúng trong exe → giải nén ra
    // %LOCALAPPDATA%\FoFreeXit\runtime\<id>\ rồi trỏ engine tới đó (biến môi
    // trường user tự đặt vẫn được ưu tiên). Build dev: None, dò như cũ.
    let runtime_dir = runtime::ensure_extracted();
    if let Some(d) = &runtime_dir {
        if std::env::var_os("FOFREEXIT_PDFIUM_PATH").is_none() {
            std::env::set_var("FOFREEXIT_PDFIUM_PATH", d);
        }
        if std::env::var_os("FOFREEXIT_QPDF_PATH").is_none() {
            std::env::set_var("FOFREEXIT_QPDF_PATH", d.join("qpdf.exe"));
        }
    }
    // Bộ font ĐÓNG GÓI theo app (Noto): fonts/ cạnh exe (bản cũ dạng thư mục,
    // hoặc user tự thêm gói CJK) → fonts/ giải nén từ exe → gốc workspace
    // (dev). Engine (find_font_bytes) + command app_font_data đọc qua env —
    // hiển thị/ghi file giống nhau trên mọi máy khách.
    let exe_fonts = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("fonts")));
    let fonts_dir = [exe_fonts, runtime_dir.map(|d| d.join("fonts")), Some(workspace_root().join("fonts"))]
        .into_iter()
        .flatten()
        .find(|d| d.join("NotoSans-Regular.ttf").exists());
    if let Some(d) = fonts_dir {
        std::env::set_var("FOFREEXIT_FONTS_PATH", &d);
    }
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(cmd_ai::AiState::default())
        .setup(|app| {
            use tauri::Manager;
            // Cửa sổ tạo ẨN (tauri.conf.json visible:false) — UI gọi show()
            // khi frontend SẴN SÀNG để user không thấy khung trắng đơ lúc
            // WebView khởi tạo. Lưới an toàn: JS lỗi sớm thì vẫn hiện sau 4s.
            let handle = app.handle().clone();
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_secs(4));
                if let Some(w) = handle.get_webview_window("main") {
                    if !w.is_visible().unwrap_or(true) {
                        let _ = w.show();
                    }
                }
            });
            // Đăng ký Open-with + dọn tệp tạm cũ ở nền — không chặn khởi động.
            std::thread::spawn(register_open_with);
            std::thread::spawn(cleanup_stale_temps);
            // Nạp sẵn PDFium (DLL + FPDF_InitLibrary) song song lúc WebView
            // đang khởi tạo → lệnh mở tài liệu đầu tiên không phải chờ.
            std::thread::spawn(|| {
                let _ = pdfium_instance();
            });
            Ok(())
        })
        .on_page_load(|_, payload| {
            if payload.event() == tauri::webview::PageLoadEvent::Finished {
                startup_watchdog::ready();
            }
        })
        .invoke_handler(tauri::generate_handler![
            open_document,
            render_page,
            search_document,
            page_text,
            page_text_layer,
            pick_pdf,
            pick_save_pdf,
            pick_dir,
            apply_annotations,
            default_pdf,
            initial_file,
            ensure_openable,
            organize_identity_plan,
            organize_apply,
            organize_extract,
            organize_merge,
            organize_split,
            organize_materialize,
            cmd_pagex::pagex_stamp_add,
            cmd_pagex::pagex_stamp_preview,
            cmd_pagex::pagex_hf_add,
            cmd_pagex::pagex_hf_preview,
            cmd_pagex::pagex_bates_add,
            cmd_pagex::pagex_marks_scan,
            cmd_pagex::pagex_marks_remove,
            cmd_pagex::pagex_pick_pdfs,
            cmd_pagex::pagex_pick_stamp_file,
            edit_list_objects,
            edit_font_data,
            app_font_data,
            edit_apply,
            edit_apply_to_temp,
            edit_preview,
            edit_cleanup,
            edit_flatten_to_temp,
            cmd_editx::editx_extract_image,
            redact_apply,
            security_encrypt,
            security_decrypt,
            security_strip_metadata,
            security_optimize,
            sig_create_id,
            sig_sign,
            sig_verify,
            form_list,
            form_fill,
            form_flatten,
            form_create,
            form_export,
            form_import_fdf,
            cmd_formx::formx_widgets,
            cmd_formx::formx_apply,
            cmd_formx::formx_reset,
            cmd_formx::formx_recognize,
            cmd_formx::formx_export,
            cmd_formx::formx_import,
            cmd_formx::formx_read_data,
            cmd_formx::formx_pick_export,
            cmd_formx::formx_pick_import,
            cmd_formx::formx_open_url,
            ocr_run,
            convert_images,
            convert_txt,
            convert_docx,
            office_convert,
            convert_tools_status,
            pick_office_file,
            pick_save_as,
            pick_any_file,
            pick_save_pem,
            pick_save_data,
            pick_fdf,
            pick_image,
            cmd_bookmarks::bm_get_tree,
            cmd_bookmarks::bm_auto_generate,
            cmd_bookmarks::bm_save,
            cmd_bookmarks::link_list,
            cmd_bookmarks::open_url,
            cmd_bookmarks::split_by_ranges,
            cmd_bookmarks::split_by_bookmarks,
            cmd_bookmarks::split_by_size,
            cmd_annot::annot_list_detailed,
            cmd_annot::annot_save,
            cmd_annot::annot_render_page,
            cmd_annot::annot_default_author,
            cmd_annot::annot_pick_stamp_image,
            cmd_annot::annot_image_preview,
            cmd_compare::compare_run,
            cmd_compare::compare_cancel,
            cmd_compare::compare_export_report,
            cmd_docsec::redact_search,
            cmd_docsec::redact_apply_styled,
            cmd_docsec::sanitize_examine,
            cmd_docsec::sanitize_apply,
            cmd_docsec::attach_list,
            cmd_docsec::attach_extract,
            cmd_docsec::attach_open,
            cmd_docsec::attach_apply,
            cmd_docsec::pick_files,
            cmd_docsec::pick_save_file,
            cmd_docsec::docprops_read,
            cmd_docsec::docprops_write,
            cmd_docsec::a11y_check,
            cmd_docsec::a11y_fix,
            cmd_docsec::a11y_figures,
            cmd_docsec::a11y_set_alt,
            cmd_ai::ai_get_settings,
            cmd_ai::ai_save_settings,
            cmd_ai::ai_test_connection,
            cmd_ai::ai_chat,
            cmd_ai::ai_cancel,
            cmd_ai::ai_doc_pages,
            cmd_ai::ai_find_pii,
            cmd_ai::ai_pick_pdfs,
            cmd_ai::ai_export_text,
            cmd_create::create_from_images,
            cmd_create::create_blank,
            cmd_create::create_from_text,
            cmd_create::create_from_web,
            cmd_create::create_from_office,
            cmd_create::create_combine,
            cmd_create::create_source_info,
            cmd_create::create_tools_status,
            cmd_create::create_scan_page,
            cmd_create::create_clipboard_image,
            cmd_create::create_cleanup,
            cmd_create::pick_images,
            cmd_create::pick_text_file,
            cmd_create::pick_html_file,
            cmd_create::pick_combine_files,
            cmd_create::export_run,
            cmd_create::ocr_run_ex,
            cmd_create::ocr_images,
            cmd_signx::signx_read_image,
            cmd_signx::signx_id_info,
            cmd_signx::signx_create_pfx,
            cmd_signx::signx_pick_id,
            cmd_signx::signx_pick_save_pfx,
            cmd_signx::signx_list_fields,
            cmd_signx::signx_sign,
            cmd_signx::signx_verify,
            cmd_signx::fillsign_apply,
            cmd_signx::print_render_page,
            cmd_signx::batch_run,
            cmd_signx::batch_cancel,
            cmd_signx::batch_validate,
            cmd_signx::batch_pick_files,
            cmd_signx::batch_list_folder
        ])
        .build(tauri::generate_context!())
        .expect("lỗi khi chạy ứng dụng Tauri")
        .run(|_app, event| {
            // Bản qpdf-repair tạm (ff_repaired_*) được UI dùng suốt phiên nên chỉ xoá được lúc thoát.
            if let tauri::RunEvent::Exit = event {
                ff_engine::cleanup_repaired_temp();
            }
        });
}

#[cfg(test)]
mod validation_tests {
    use super::*;

    /// Thư mục tạm riêng cho mỗi test (không đụng test chạy song song).
    fn tmpdir(tag: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("ff_a2_{tag}_{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    // ---- check_render_width ----

    /// Bề rộng ≥ 2^29 làm `width * 4` (chiều cao tối đa) tràn i32 trong engine
    /// → luồng render panic, và lệnh `#[tauri::command(async)]` KHÔNG BAO GIỜ
    /// trả lời: lời gọi treo vĩnh viễn.
    #[test]
    fn render_width_tran_so_bi_tu_choi_truoc_khi_vao_engine() {
        for w in [1u32 << 29, 1_000_000_000, u32::MAX] {
            let e = check_render_width(w).unwrap_err();
            assert!(e.contains("bề rộng render tối đa"), "{w}: {e}");
            assert!(e.contains(&w.to_string()), "thông báo phải nêu giá trị nhận được: {e}");
        }
    }

    #[test]
    fn render_width_0_co_thong_bao_ro_rang() {
        let e = check_render_width(0).unwrap_err();
        assert!(e.contains("lớn hơn 0"), "{e}");
    }

    #[test]
    fn render_width_thuc_te_van_duoc_chap_nhan() {
        // A4 ở zoom 5× trên màn 2× DPI ≈ 8_200px; bản in khổ lớn 600dpi ≈ 20_000px.
        for w in [1, 150, 1_600, 8_200, 20_000, MAX_RENDER_WIDTH] {
            assert!(check_render_width(w).is_ok(), "phải cho phép {w}px");
        }
        // Giới hạn phải nằm an toàn dưới ngưỡng tràn của engine (width * 4).
        assert!((MAX_RENDER_WIDTH as u64) * 4 < i32::MAX as u64);
    }

    // ---- check_name_part ----

    /// Hậu tố xử lý lô / tiền tố tách tệp được GHÉP vào tên tệp rồi join với
    /// thư mục đích: dấu phân cách thư mục trong đó ghi kết quả ra NGOÀI thư
    /// mục người dùng đã chọn và có thể đè tệp bất kỳ.
    #[test]
    fn mau_ten_tep_khong_duoc_thoat_ra_khoi_thu_muc() {
        let bad = [
            "/../../ESC",
            "..\\..\\x",
            "a/b",
            "a\\b",
            "C:/Windows/x",
            "a:b",
            "x*?\"",
            "d\u{0}e",
        ];
        for b in bad {
            assert!(check_name_part("hậu tố tên tệp", b).is_err(), "phải từ chối {b:?}");
        }
    }

    #[test]
    fn mau_ten_tep_binh_thuong_van_qua() {
        // Hậu tố mặc định của UI, tên có dấu tiếng Việt, tên nhiều dấu chấm.
        for ok in ["_out", "", "Báo cáo quý 1", "report..final", "a-b_c (1)", "ăn🚀"] {
            assert!(check_name_part("tiền tố tên tệp", ok).is_ok(), "phải cho phép {ok:?}");
        }
    }

    // ---- check_output_path / check_output_dir ----

    #[test]
    fn noi_luu_la_thu_muc_bao_ro_thay_vi_os_error_5() {
        let d = tmpdir("outdir");
        let e = check_output_path(&d.to_string_lossy()).unwrap_err();
        assert!(e.contains("thư mục"), "{e}");
        assert!(!e.contains("os error"), "không được lộ lỗi hệ điều hành thô: {e}");
    }

    #[test]
    fn thu_muc_luu_khong_ton_tai_bao_ro_thay_vi_os_error_3() {
        let p = tmpdir("nodir").join("khong-co").join("a.pdf");
        let e = check_output_path(&p.to_string_lossy()).unwrap_err();
        assert!(e.contains("không tồn tại"), "{e}");
        assert!(!e.contains("os error"), "{e}");
    }

    #[test]
    fn noi_luu_rong_bao_ro() {
        assert!(check_output_path("").is_err());
        assert!(check_output_path("   ").is_err());
        assert!(check_output_dir("").is_err());
    }

    #[test]
    fn noi_luu_hop_le_van_qua() {
        let d = tmpdir("ok");
        assert!(check_output_path(&d.join("ket-qua.pdf").to_string_lossy()).is_ok());
        assert!(check_output_dir(&d.to_string_lossy()).is_ok());
        // Tên trần (ghi vào thư mục làm việc) không có thư mục cha → vẫn hợp lệ.
        assert!(check_output_path("ket-qua.pdf").is_ok());
    }

    #[test]
    fn thu_muc_luu_la_mot_tep_bao_ro_thay_vi_os_error_183() {
        let d = tmpdir("dirisfile");
        let f = d.join("la-tep.pdf");
        std::fs::write(&f, b"%PDF-1.4\n").unwrap();
        let e = check_output_dir(&f.to_string_lossy()).unwrap_err();
        assert!(e.contains("tệp"), "{e}");
        assert!(!e.contains("os error"), "{e}");
    }

    #[test]
    fn thu_muc_tu_tao_duoc_chi_chan_khi_dang_la_mot_tep() {
        let d = tmpdir("creatable");
        let f = d.join("la-tep.pdf");
        std::fs::write(&f, b"%PDF-1.4\n").unwrap();
        assert!(check_output_dir_creatable(&f.to_string_lossy()).is_err());
        assert!(check_output_dir_creatable("").is_err());
        // Thư mục chưa có vẫn hợp lệ: engine tự tạo khi xuất ảnh / Office.
        assert!(check_output_dir_creatable(&d.join("se-tao").to_string_lossy()).is_ok());
        assert!(check_output_dir_creatable(&d.to_string_lossy()).is_ok());
    }

    // ---- check_distinct ----

    /// MẤT DỮ LIỆU: các lệnh xuất ra ĐỊNH DẠNG KHÁC (convert_txt, convert_docx,
    /// export_run, formx_export, editx_extract_image…) ghi thẳng đè lên tệp
    /// nguồn khi đích trùng nguồn, rồi báo THÀNH CÔNG — PDF của người dùng bị
    /// thay bằng text/docx/FDF/PNG và không lấy lại được.
    #[test]
    fn xuat_de_len_chinh_tep_nguon_bi_chan() {
        let d = tmpdir("destructive");
        let pdf = d.join("tai-lieu.pdf");
        std::fs::write(&pdf, b"%PDF-1.7\n...").unwrap();
        let p = pdf.to_string_lossy().into_owned();
        assert!(check_distinct(&p, &p).is_err(), "đích == nguồn phải bị chặn");
        // Đích khác (đuôi khác, cùng thư mục) vẫn phải chạy được.
        assert!(check_distinct(&p, &d.join("tai-lieu.txt").to_string_lossy()).is_ok());
        assert!(check_distinct(&p, &d.join("tai-lieu.docx").to_string_lossy()).is_ok());
    }


    /// qpdf từ chối ghi đè tệp nguồn và in ra TRANG TRỢ GIÚP của nó, lọt tới
    /// người dùng thành "qpdf lỗi: qpdf --help general help and a topic list".
    #[test]
    fn nguon_trung_dich_bao_ro_thay_vi_trang_tro_giup_cua_qpdf() {
        let d = tmpdir("same");
        let f = d.join("a.pdf");
        std::fs::write(&f, b"%PDF-1.4\n").unwrap();
        let p = f.to_string_lossy().into_owned();
        let e = check_distinct(&p, &p).unwrap_err();
        assert!(e.contains("phải khác nhau"), "{e}");
        // Cùng một tệp viết theo kiểu đường dẫn khác cũng phải bắt được.
        let other = d.join(".").join("a.pdf").to_string_lossy().into_owned();
        assert!(check_distinct(&p, &other).is_err(), "{other}");
        assert!(check_distinct(&p, &d.join("b.pdf").to_string_lossy()).is_ok());
    }
}
