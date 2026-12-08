//! Render PDF qua PDFium (tải động pdfium.dll qua pdfium-render).

use std::path::{Path, PathBuf};

use pdfium_render::prelude::*;

use crate::EngineError;

/// Ảnh một trang đã render (RGBA8).
pub struct PageImage {
    pub width: u32,
    pub height: u32,
    pub image: image::DynamicImage,
}

/// Khởi tạo PDFium: tìm và nạp thư viện động.
///
/// Thứ tự tìm: biến môi trường `FOFREEXIT_PDFIUM_PATH` (thư mục chứa lib) →
/// thư mục làm việc hiện tại → thư mục chứa file thực thi → thư viện hệ thống.
pub fn bind_pdfium() -> Result<Pdfium, EngineError> {
    let mut tried: Vec<String> = Vec::new();

    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(dir) = std::env::var("FOFREEXIT_PDFIUM_PATH") {
        candidates.push(PathBuf::from(dir));
    }
    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(cwd.clone());
        candidates.push(cwd.join("pdfium"));
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.to_path_buf());
        }
    }

    for dir in candidates {
        let lib = Pdfium::pdfium_platform_library_name_at_path(&dir);
        match Pdfium::bind_to_library(&lib) {
            Ok(bindings) => return Ok(Pdfium::new(bindings)),
            Err(e) => tried.push(format!("{} ({e})", lib.display())),
        }
    }

    // Cuối cùng thử thư viện hệ thống.
    match Pdfium::bind_to_system_library() {
        Ok(bindings) => Ok(Pdfium::new(bindings)),
        Err(e) => {
            tried.push(format!("system library ({e})"));
            Err(EngineError::PdfiumNotFound(tried.join("; ")))
        }
    }
}

/// Đếm số trang của tài liệu.
pub fn page_count(pdfium: &Pdfium, input: &Path, password: Option<&str>) -> Result<u16, EngineError> {
    let document = pdfium
        .load_pdf_from_file(input, password)
        .map_err(|e| EngineError::Pdfium(e.to_string()))?;
    Ok(loadable_page_count(&document))
}

/// Số trang MỞ ĐƯỢC THẬT.
///
/// `FPDF_GetPageCount` tin vào `/Count` của cây trang. File hỏng khai `/Count 5`
/// nhưng chỉ có 1 kid thật (hoặc có kid là nút `/Pages` lồng sai, hoặc cây trang
/// có vòng lặp) thì PDFium vẫn báo 5 trang, còn `FPDF_LoadPage` trả null từ
/// trang thứ 2 → `identity_plan` dựng kế hoạch 5 khe và MỌI thao tác dựng lại
/// tài liệu (Xoay / Xoá trang / Tổ chức / Tách) chết ở `copy_page` với
/// "lỗi xử lý PDF (Unknown)": tệp không làm được gì nữa.
///
/// PDFium duyệt cây theo thứ tự nên các trang mở được luôn là một ĐOẠN ĐẦU →
/// tệp lành chỉ tốn thêm 1 lần nạp trang (trang cuối), tệp hỏng tìm nhị phân.
pub(crate) fn loadable_page_count(document: &PdfDocument) -> u16 {
    let n = document.pages().len();
    if n == 0 || document.pages().get(n - 1).is_ok() {
        return n;
    }
    if document.pages().get(0).is_err() {
        return 0;
    }
    // Bất biến: trang `lo` mở được, trang `hi` không.
    let (mut lo, mut hi) = (0u16, n - 1);
    while hi - lo > 1 {
        let mid = lo + (hi - lo) / 2;
        if document.pages().get(mid).is_ok() {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    lo + 1
}

/// Tổng số pixel tối đa của MỘT ảnh render (200 triệu ≈ 800 MB RGBA).
///
/// Giao diện đã tự kẹp ở 48 triệu (`MAX_RENDER_PIXELS` trong main.js); đây là
/// lớp bảo vệ cho mọi đường vào KHÁC của engine (xuất ảnh theo DPI, so sánh,
/// OCR, lệnh Tauri…): trước đây `target_width` 30000 trên trang A4 cấp bitmap
/// ~4.6 GB rồi chết vì hết bộ nhớ thay vì báo lỗi. Ngưỡng ở đây rộng hơn nhiều
/// (A2 ở 600 DPI ≈ 139 triệu vẫn xuất được): chỉ chặn ca vô lý kiểu 30000 px.
pub const MAX_RENDER_PIXELS: u64 = 200_000_000;

/// Kích thước ảnh (px) mà `render_page` sẽ tạo ra cho trang khổ `page_w_pt` ×
/// `page_h_pt` với bề rộng mục tiêu `target_width` — cùng luật với cấu hình
/// render: giữ tỉ lệ trang, chiều cao tối đa = 4 × bề rộng mục tiêu.
pub(crate) fn render_size_px(page_w_pt: f32, page_h_pt: f32, target_width: u32) -> (u64, u64) {
    let tw = target_width as f64;
    if !(page_w_pt > 0.0 && page_h_pt > 0.0) {
        return (target_width as u64, target_width as u64);
    }
    let aspect = page_h_pt as f64 / page_w_pt as f64;
    let h = tw * aspect;
    let max_h = tw * 4.0;
    if h > max_h {
        // PDFium thu cả hai cạnh cho vừa chiều cao tối đa.
        ((max_h / aspect).ceil() as u64, max_h.ceil() as u64)
    } else {
        (target_width as u64, h.ceil() as u64)
    }
}

/// Từ chối ảnh render vượt [`MAX_RENDER_PIXELS`] bằng thông báo rõ ràng.
pub(crate) fn check_render_pixels(w: u64, h: u64) -> Result<(), EngineError> {
    let px = w.saturating_mul(h);
    if px > MAX_RENDER_PIXELS {
        return Err(EngineError::Pdfium(format!(
            "ảnh render quá lớn: {w} × {h} px (~{} triệu pixel), tối đa {} triệu — \
             hãy giảm độ phân giải (DPI) hoặc mức phóng đại",
            px / 1_000_000,
            MAX_RENDER_PIXELS / 1_000_000
        )));
    }
    Ok(())
}

/// Render một trang (0-based) ra ảnh với chiều rộng mục tiêu `target_width` px.
///
/// Ảnh kết quả không vượt [`MAX_RENDER_PIXELS`] pixel — quá thì trả lỗi (không
/// cấp bộ nhớ).
pub fn render_page(
    pdfium: &Pdfium,
    input: &Path,
    page_index: u16,
    target_width: u32,
    password: Option<&str>,
) -> Result<PageImage, EngineError> {
    let document = pdfium
        .load_pdf_from_file(input, password)
        .map_err(|e| EngineError::Pdfium(e.to_string()))?;

    let mut page = document
        .pages()
        .get(page_index)
        .map_err(|e| EngineError::Pdfium(format!("không lấy được trang {page_index}: {e}")))?;

    // CropBox rời hẳn MediaBox → PDFium giao ra hộp rỗng, trang thành 0×0 và
    // `render` trả lỗi "Unknown": trang không xem được chút nào. Đặt lại
    // CropBox = MediaBox TRONG BỘ NHỚ (không ghi file) để hiện phần thật của
    // trang, giống Acrobat/Foxit.
    if page.width().value <= 0.0 || page.height().value <= 0.0 {
        if let Ok(media) = page.boundaries().media() {
            if media.bounds.width().value > 0.0 && media.bounds.height().value > 0.0 {
                let _ = page.boundaries_mut().set_crop(media.bounds);
            }
        }
    }

    let (w_px, h_px) = render_size_px(page.width().value, page.height().value, target_width);
    check_render_pixels(w_px, h_px)?;

    let config = PdfRenderConfig::new()
        .set_target_width(target_width as i32)
        // (w as i32) * 4 TRÀN i32 khi w >= 2^29 → panic trên luồng render; lệnh
        // async nuốt panic nên giao diện treo mãi. saturating_* để không tràn.
        .set_maximum_height(target_width.saturating_mul(4).min(i32::MAX as u32) as i32);

    let bitmap = page
        .render_with_config(&config)
        .map_err(|e| EngineError::Pdfium(format!("render trang {page_index} thất bại: {e}")))?;

    let image = bitmap.as_image();
    Ok(PageImage {
        width: image.width(),
        height: image.height(),
        image,
    })
}

/// Tỉ lệ pixel KHÁC NHAU (0.0–1.0) giữa cùng 1 trang của 2 file, render cùng
/// bề rộng. Dùng làm CỔNG AN TOÀN cho các phép biến đổi phải giữ nguyên hiển
/// thị (mở gói Form XObject…): lệch quá ngưỡng → từ chối biến đổi thay vì âm
/// thầm làm hỏng file. Sai khác ≤12/255 mỗi kênh bỏ qua (nhiễu anti-alias).
pub fn page_render_mismatch(
    pdfium: &Pdfium,
    a: &Path,
    b: &Path,
    page_index: u16,
    target_width: u32,
) -> Result<f32, EngineError> {
    let ia = render_page(pdfium, a, page_index, target_width, None)?.image.to_rgba8();
    let ib = render_page(pdfium, b, page_index, target_width, None)?.image.to_rgba8();
    if ia.dimensions() != ib.dimensions() {
        return Ok(1.0);
    }
    let (w, h) = ia.dimensions();
    let total = (w as u64 * h as u64).max(1);
    let mut diff = 0u64;
    for (pa, pb) in ia.pixels().zip(ib.pixels()) {
        let d = pa
            .0
            .iter()
            .zip(pb.0.iter())
            .map(|(x, y)| (*x as i16 - *y as i16).unsigned_abs())
            .max()
            .unwrap_or(0);
        if d > 12 {
            diff += 1;
        }
    }
    Ok(diff as f32 / total as f32)
}

/// Như [page_render_mismatch] nhưng BỎ QUA pixel trong các ô `exclude_px`
/// ((x0,y0,x1,y1) theo pixel ảnh render) — dùng cho sửa-trong-form: vùng khối
/// sửa được phép đổi, phần còn lại của trang phải y nguyên.
pub fn page_render_mismatch_masked(
    pdfium: &Pdfium,
    a: &Path,
    b: &Path,
    page_index: u16,
    target_width: u32,
    exclude_px: &[(u32, u32, u32, u32)],
) -> Result<f32, EngineError> {
    let ia = render_page(pdfium, a, page_index, target_width, None)?.image.to_rgba8();
    let ib = render_page(pdfium, b, page_index, target_width, None)?.image.to_rgba8();
    if ia.dimensions() != ib.dimensions() {
        return Ok(1.0);
    }
    let (w, h) = ia.dimensions();
    let mut total = 0u64;
    let mut diff = 0u64;
    for y in 0..h {
        for x in 0..w {
            if exclude_px
                .iter()
                .any(|&(x0, y0, x1, y1)| x >= x0 && x < x1 && y >= y0 && y < y1)
            {
                continue;
            }
            total += 1;
            let pa = ia.get_pixel(x, y);
            let pb = ib.get_pixel(x, y);
            let d = pa
                .0
                .iter()
                .zip(pb.0.iter())
                .map(|(p, q)| (*p as i16 - *q as i16).unsigned_abs())
                .max()
                .unwrap_or(0);
            if d > 12 {
                diff += 1;
            }
        }
    }
    if total == 0 {
        return Ok(0.0);
    }
    Ok(diff as f32 / total as f32)
}

/// Render một trang và ghi ra file PNG.
pub fn render_page_png(
    pdfium: &Pdfium,
    input: &Path,
    page_index: u16,
    output: &Path,
    target_width: u32,
    password: Option<&str>,
) -> Result<PageImage, EngineError> {
    let rendered = render_page(pdfium, input, page_index, target_width, password)?;
    rendered
        .image
        .save(output)
        .map_err(|e| EngineError::Pdfium(format!("ghi PNG thất bại: {e}")))?;
    Ok(rendered)
}
