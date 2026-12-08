//! Redaction THẬT (Phase 5): xoá nội dung khỏi file — không phải vẽ đè.
//!
//! Nguyên tắc an toàn (nghiêng về XOÁ THỪA, không bao giờ xoá thiếu):
//! - Text/path/shading/form GIAO vùng redact → xoá NGUYÊN object (v1 xoá cả
//!   run text bị chạm — cắt theo ký tự là nâng cấp v2; xoá thừa an toàn hơn
//!   sót chữ).
//! - Ảnh giao vùng → đọc pixel gốc, BÔI ĐEN đúng phần giao rồi thay ảnh
//!   (nội dung gốc không còn trong file); không đọc được pixel → xoá cả ảnh.
//! - Sau khi xoá, vẽ khối đen phủ mỗi vùng (dấu hiệu thị giác chuẩn redaction).
//!
//! Kiểm chứng: caller (test/UI) extract_text + render lại để xác nhận nội
//! dung đã biến mất thật — xem `tests/redact_roundtrip.rs`.

use std::path::Path;

use pdfium_render::prelude::*;

use crate::text::{CharBox, Rect};
use crate::{fontmatch, EngineError};

/// 1 đoạn chữ GIỮ LẠI sau khi tỉa các ký tự thuộc vùng redact.
struct KeptSegment {
    text: String,
    left: f32,
    baseline: f32,
}

/// Ký tự có thuộc vùng redact không. Hộp ký tự (loose_bounds: đủ ascent/
/// descent + advance) và vùng tìm-che đều "phình" chạm sang dòng/ký tự kề bên
/// → chỉ chạm mép KHÔNG tính (trước đây xoá oan chữ ở dòng trên/dưới mà không
/// có ô đen nào phủ). Phải chồng ≥50% chiều cao và ≥30% chiều rộng (của ký tự
/// hoặc của vùng, lấy cái nhỏ hơn — vùng quét nhỏ hơn chữ vẫn xoá chữ đó).
fn rect_hits_box(r: &Rect, b: &CharBox) -> bool {
    let ov_x = r.right.min(b.right) - r.left.max(b.left);
    let ov_y = r.top.min(b.top) - r.bottom.max(b.bottom);
    let min_w = (b.right - b.left).min(r.right - r.left).max(0.0);
    let min_h = (b.top - b.bottom).min(r.top - r.bottom).max(0.0);
    ov_x > 0.0 && ov_y > 0.0 && ov_x >= 0.3 * min_w && ov_y >= 0.5 * min_h
}

fn intersection(a: &Rect, b: &Rect) -> Option<Rect> {
    let r = Rect {
        left: a.left.max(b.left),
        bottom: a.bottom.max(b.bottom),
        right: a.right.min(b.right),
        top: a.top.min(b.top),
    };
    (r.left < r.right && r.bottom < r.top).then_some(r)
}

fn obj_rect(obj: &PdfPageObject) -> Option<Rect> {
    obj.bounds().ok().map(|q| Rect {
        left: q.left().value,
        bottom: q.bottom().value,
        right: q.right().value,
        top: q.top().value,
    })
}

/// Căn lề chữ phủ trên vùng redact.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RedactAlign {
    Left,
    Center,
    Right,
}

/// Giao diện vùng đã redact (Foxit: Redaction Properties › Appearance): màu
/// tô, chữ phủ ("[ĐÃ XOÁ]"…), màu/cỡ chữ (None = tự co), lặp chữ phủ kín vùng,
/// căn lề. Mặc định: khối đen, không chữ.
#[derive(Debug, Clone, PartialEq)]
pub struct RedactStyle {
    pub fill: [u8; 3],
    pub overlay_text: Option<String>,
    pub text_color: [u8; 3],
    pub font_size: Option<f32>,
    pub repeat: bool,
    pub align: RedactAlign,
}

impl Default for RedactStyle {
    fn default() -> Self {
        RedactStyle {
            fill: [0, 0, 0],
            overlay_text: None,
            text_color: [255, 255, 255],
            font_size: None,
            repeat: false,
            align: RedactAlign::Center,
        }
    }
}

/// CHẶN redact theo VÙNG trên trang vẽ chữ bằng font Type3.
///
/// Cuối hàm redact là `page.regenerate_content()`: PDFium dựng lại content
/// stream của trang, mà bộ sinh của nó KHÔNG ghi lại nổi lệnh vẽ chữ Type3 (bỏ
/// dở sau `BT … Tm`, mất cả `Tf` lẫn `Tj`). Hậu quả: bôi đen một dòng trên
/// trang như vậy là XOÁ SẠCH chữ của cả trang — kể cả phần người dùng muốn
/// giữ — mà hàm vẫn trả `Ok` và báo "đã redact". Đây đúng lỗ hổng mà
/// `apply_edits` đã chặn (xem `edit.rs`), chỉ khác là ở đây nó mất dữ liệu
/// trong chính thao tác bảo mật. Chrome/Edge "In ra PDF" xuất chữ Trung–Nhật–
/// Hàn bằng Type3 nên lớp tài liệu này rất phổ biến.
///
/// Vì sao TỪ CHỐI chứ không âm thầm làm tiếp / không tự rasterise:
/// - Để nguyên = mất chữ im lặng, không thể hoàn tác.
/// - Rasterise cả trang (render ra ảnh, bôi đen pixel) nghe hợp lý nhưng phải
///   tự ánh xạ điểm PDF ↔ pixel qua CropBox + `/Rotate`; sai một bước là
///   vùng bôi đen LỆCH và nội dung mật còn nguyên trong ảnh — hỏng âm thầm,
///   tệ hơn hẳn báo lỗi, nên không làm ở vòng này.
/// - Người dùng VẪN redact được trang đó: chế độ **nguyên trang**
///   (`whole_page`, nút "Bôi đen cả trang" của UI) xoá mọi object rồi phủ khối
///   màu, không còn gì để Type3 làm mất — nên chế độ đó không bị chặn.
///
/// Dùng `page_or_form_uses_type3_font` (tính cả Form XObject) cho khớp với
/// `apply_edits`: thà chặn thừa còn hơn ghi ra file mất chữ.
fn refuse_type3_page(input: &Path, page_index: u16, whole_page: bool) -> Result<(), EngineError> {
    if whole_page || !crate::tounicode::page_or_form_uses_type3_font(input, page_index) {
        return Ok(());
    }
    Err(EngineError::Pdfium(
        "trang này vẽ chữ bằng font Type3 (thường gặp ở PDF in từ Chrome/Edge có chữ Trung–Nhật–Hàn): \
         bôi đen theo vùng sẽ làm MẤT TOÀN BỘ chữ của trang, nên đã dừng để giữ nguyên file. \
         Hãy dùng chế độ bôi đen NGUYÊN TRANG cho trang này."
            .into(),
    ))
}

/// Xoá thật nội dung trong các vùng `areas` (điểm PDF) trên trang `page_index`,
/// ghi ra `output`. Trả về số object đã xoá/bôi đen (để UI báo cáo).
///
/// Trang vẽ chữ bằng font Type3 bị từ chối — xem `refuse_type3_page`.
pub fn redact_areas(
    pdfium: &Pdfium,
    input: &Path,
    page_index: u16,
    areas: &[Rect],
    output: &Path,
    password: Option<&str>,
) -> Result<usize, EngineError> {
    redact_areas_styled(pdfium, input, page_index, areas, false, &RedactStyle::default(), output, password)
}

/// Như `redact_areas` nhưng có giao diện tuỳ chọn (`style`) và chế độ bôi đen
/// NGUYÊN TRANG (`whole_page`: xoá mọi object + chú thích của trang, phủ khối
/// màu toàn MediaBox — Foxit "Redact Page"). Chú thích (comment/link/field)
/// chạm vùng redact cũng bị xoá khỏi trang.
///
/// Trang vẽ chữ bằng font **Type3** bị TỪ CHỐI ở chế độ vùng (xem
/// `refuse_type3_page`); chế độ nguyên trang vẫn chạy.
#[allow(clippy::too_many_arguments)]
pub fn redact_areas_styled(
    pdfium: &Pdfium,
    input: &Path,
    page_index: u16,
    areas: &[Rect],
    whole_page: bool,
    style: &RedactStyle,
    output: &Path,
    password: Option<&str>,
) -> Result<usize, EngineError> {
    refuse_type3_page(input, page_index, whole_page)?;
    let err = |e: PdfiumError| EngineError::Pdfium(format!("redact: {e}"));
    let mut areas_owned: Vec<Rect> = areas.to_vec();
    if whole_page {
        let doc = pdfium
            .load_pdf_from_file(input, password)
            .map_err(|e| EngineError::Pdfium(e.to_string()))?;
        let page = doc
            .pages()
            .get(page_index)
            .map_err(|e| EngineError::Pdfium(format!("không lấy được trang {page_index}: {e}")))?;
        let r = page.boundaries().media().map(|b| b.bounds).unwrap_or_else(|_| page.page_size());
        areas_owned = vec![Rect { left: r.left().value, bottom: r.bottom().value, right: r.right().value, top: r.top().value }];
    }
    let areas: &[Rect] = &areas_owned;

    // Char boxes của trang (đọc TRƯỚC khi mở document ghi) — để tỉa text theo
    // KÝ TỰ: chỉ xoá ký tự nằm trong vùng redact, giữ phần còn lại đúng chỗ.
    let char_boxes = crate::text::page_char_boxes(pdfium, input, page_index, password)?;

    let mut document = pdfium
        .load_pdf_from_file(input, password)
        .map_err(|e| EngineError::Pdfium(e.to_string()))?;

    struct NewImg {
        source_index: usize,
        bounds: Rect,
        img: image::DynamicImage,
    }
    let mut to_remove: Vec<usize> = Vec::new();
    let mut new_imgs: Vec<NewImg> = Vec::new();
    let mut text_trims: Vec<TextTrimPlan> = Vec::new();

    // ---- Pha ĐỌC (mượn trang, chỉ đọc): phân loại + chụp dữ liệu cần dựng lại.
    {
        let page = document
            .pages()
            .get(page_index)
            .map_err(|e| EngineError::Pdfium(format!("không lấy được trang {page_index}: {e}")))?;
        for (i, obj) in page.objects().iter().enumerate() {
            if whole_page {
                // Nguyên trang: xoá MỌI object (kể cả nằm ngoài MediaBox).
                to_remove.push(i);
                continue;
            }
            let Some(b) = obj_rect(&obj) else { continue };
            let cuts: Vec<Rect> = areas.iter().filter_map(|a| intersection(a, &b)).collect();
            if cuts.is_empty() {
                continue;
            }
            match obj.object_type() {
                PdfPageObjectType::Image => {
                    // Đọc pixel gốc, tô đen phần giao. Không đọc được → xoá cả ảnh.
                    match obj.as_image_object().and_then(|io| io.get_raw_image().ok()) {
                        Some(img) => {
                            let mut rgba = img.to_rgba8();
                            let (w, h) = (rgba.width() as f32, rgba.height() as f32);
                            let bw = (b.right - b.left).max(0.01);
                            let bh = (b.top - b.bottom).max(0.01);
                            for cut in &cuts {
                                let x0 = (((cut.left - b.left) / bw) * w).floor().max(0.0) as u32;
                                let x1 = (((cut.right - b.left) / bw) * w).ceil().min(w) as u32;
                                let y0 = (((b.top - cut.top) / bh) * h).floor().max(0.0) as u32;
                                let y1 = (((b.top - cut.bottom) / bh) * h).ceil().min(h) as u32;
                                for y in y0..y1 {
                                    for x in x0..x1 {
                                        rgba.put_pixel(x, y, image::Rgba([0, 0, 0, 255]));
                                    }
                                }
                            }
                            new_imgs.push(NewImg { source_index: i, bounds: b, img: image::DynamicImage::ImageRgba8(rgba) });
                            to_remove.push(i);
                        }
                        None => to_remove.push(i),
                    }
                }
                PdfPageObjectType::Text => {
                    // Tỉa theo KÝ TỰ; không chắc chắn (xoay/không đọc được font)
                    // → xoá NGUYÊN object (an toàn: thà thừa còn hơn sót).
                    to_remove.push(i);
                    if let Some(trim) = plan_text_trim(i, &obj, &b, areas, &char_boxes) {
                        if !trim.segments.is_empty() {
                            text_trims.push(trim);
                        }
                    }
                }
                _ => to_remove.push(i),
            }
        }
    }

    // ---- Nạp font cho các đoạn chữ giữ lại (cần fonts_mut → ngoài mượn trang).
    let mut trim_tokens: Vec<PdfFontToken> = Vec::with_capacity(text_trims.len());
    for trim in &text_trims {
        let token = document
            .fonts_mut()
            .load_true_type_from_bytes(&trim.font_bytes, true)
            .map_err(|e| EngineError::Pdfium(format!("nạp font tỉa redact: {e}")))?;
        trim_tokens.push(token);
    }

    // Font cho chữ phủ (Noto đóng gói / font hệ thống có tiếng Việt).
    let overlay: Option<String> = style.overlay_text.as_ref().map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    let mut overlay_font: Option<(PdfFontToken, Vec<u8>)> = None;
    if overlay.is_some() {
        let bytes = crate::annot::find_font_bytes(false, false)
            .ok_or_else(|| EngineError::Pdfium("không tìm thấy font để vẽ chữ phủ redact".into()))?;
        let token = document
            .fonts_mut()
            .load_true_type_from_bytes(&bytes, true)
            .map_err(|e| EngineError::Pdfium(format!("nạp font chữ phủ: {e}")))?;
        overlay_font = Some((token, bytes));
    }
    let mut removed_annots = 0usize;

    let touched = to_remove.len();
    // ---- Pha GHI (mượn trang mut).
    {
        let mut page = document
            .pages()
            .get(page_index)
            .map_err(|e| EngineError::Pdfium(format!("trang {page_index}: {e}")))?;
        page.set_content_regeneration_strategy(PdfPageContentRegenerationStrategy::Manual);

        // Xoá theo index GIẢM DẦN (bẫy Drop của PDFium → mem::forget).
        to_remove.sort_unstable();
        to_remove.dedup();
        for &idx in to_remove.iter().rev() {
            let removed = page.objects_mut().remove_object_at_index(idx).map_err(err)?;
            std::mem::forget(removed);
        }

        // PDFium thêm object mới ở CUỐI trang; đặt chúng lại vào vị trí gốc
        // để thứ tự copy/tìm chữ và lớp vẽ của ảnh không bị đảo.
        enum Replacement { Text(usize), Image(usize) }
        let mut replacements: Vec<(usize, Replacement)> = text_trims.iter().enumerate()
            .map(|(i, t)| (t.source_index, Replacement::Text(i)))
            .chain(new_imgs.iter().enumerate().map(|(i, img)| (img.source_index, Replacement::Image(i))))
            .collect();
        replacements.sort_by_key(|(index, _)| *index);
        let mut inserted = 0;
        for (source_index, replacement) in replacements {
            let removed_before = to_remove.partition_point(|&index| index < source_index);
            let mut position = source_index - removed_before + inserted;
            match replacement {
                Replacement::Text(i) => {
                    let trim = &text_trims[i];
                    let (a, b, c, d) = trim.linear;
                    for seg in &trim.segments {
                        let mut o = page.objects_mut().create_text_object(
                            PdfPoints::ZERO, PdfPoints::ZERO, seg.text.clone(), trim_tokens[i], PdfPoints::new(trim.tf),
                        ).map_err(err)?;
                        o.apply_matrix(PdfMatrix::new(a, b, c, d, seg.left, seg.baseline)).map_err(err)?;
                        o.set_fill_color(trim.color).map_err(err)?;
                        drop(o);
                        let last = page.objects().len() - 1;
                        let detached = page.objects_mut().remove_object_at_index(last).map_err(err)?;
                        page.objects_mut().insert_object_at_index(position, detached).map_err(err)?;
                        position += 1;
                        inserted += 1;
                    }
                }
                Replacement::Image(i) => {
                    let ni = &new_imgs[i];
                    let w = (ni.bounds.right - ni.bounds.left).max(1.0);
                    let h = (ni.bounds.top - ni.bounds.bottom).max(1.0);
                    let o = page.objects_mut().create_image_object(
                        PdfPoints::new(ni.bounds.left), PdfPoints::new(ni.bounds.bottom), &ni.img,
                        Some(PdfPoints::new(w)), Some(PdfPoints::new(h)),
                    ).map_err(err)?;
                    drop(o);
                    let last = page.objects().len() - 1;
                    let detached = page.objects_mut().remove_object_at_index(last).map_err(err)?;
                    page.objects_mut().insert_object_at_index(position, detached).map_err(err)?;
                    inserted += 1;
                }
            }
        }

        // Khối màu phủ mỗi vùng — dấu hiệu thị giác chuẩn của redaction.
        let [fr, fg, fb] = style.fill;
        for a in areas {
            page.objects_mut()
                .create_path_object_rect(
                    PdfRect::new_from_values(a.bottom, a.left, a.top, a.right),
                    None,
                    None,
                    Some(PdfColor::new(fr, fg, fb, 255)),
                )
                .map_err(err)?;
        }

        // Chữ phủ (overlay text) vẽ SAU khối màu.
        if let (Some(text), Some((token, face_bytes))) = (overlay.as_deref(), overlay_font.as_ref()) {
            if let Ok(face) = ttf_parser::Face::parse(face_bytes, 0) {
                let [tr, tg, tb] = style.text_color;
                for a in areas {
                    for (s, x, y, size) in layout_overlay(text, &face, a, style) {
                        let mut o = page
                            .objects_mut()
                            .create_text_object(PdfPoints::new(x), PdfPoints::new(y), s, *token, PdfPoints::new(size))
                            .map_err(err)?;
                        o.set_fill_color(PdfColor::new(tr, tg, tb, 255)).map_err(err)?;
                    }
                }
            }
        }

        page.regenerate_content().map_err(err)?;

        // Chú thích chạm vùng redact (comment, link, field…) cũng phải đi —
        // nội dung/giá trị của chúng nằm ngay trong file.
        loop {
            let victim = page.annotations().iter().position(|an| {
                whole_page
                    || an
                        .bounds()
                        .map(|q| {
                            let r = Rect { left: q.left().value, bottom: q.bottom().value, right: q.right().value, top: q.top().value };
                            areas.iter().any(|a| intersection(a, &r).is_some())
                        })
                        .unwrap_or(false)
            });
            let Some(idx) = victim else { break };
            let Ok(an) = page.annotations().get(idx) else { break };
            if page.annotations_mut().delete_annotation(an).is_err() {
                break;
            }
            removed_annots += 1;
        }
    }
    document
        .save_to_file(output)
        .map_err(|e| EngineError::Pdfium(format!("lưu file: {}", crate::pdfium_msg(&e))))?;
    // Xoá object khỏi trang là CHƯA ĐỦ: giá trị field, ảnh thu nhỏ trang và
    // chữ trong cây thẻ vẫn nằm nguyên trong file (xem `scrub_after_redact`).
    // Best-effort: lỗi/panic thì giữ nguyên kết quả của PDFium.
    let _ = std::panic::catch_unwind(|| scrub_after_redact(output, page_index));
    Ok(touched + removed_annots)
}

/// Dọn dữ liệu CÒN SÓT sau khi PDFium ghi file đã redact:
/// - `/AcroForm`: field không còn widget nào trên trang vẫn giữ `/V` = đúng
///   giá trị vừa bị bôi đen;
/// - `/Thumb`: ảnh thu nhỏ của trang được chụp TRƯỚC khi redact — mở bằng
///   trình duyệt PDF khác là thấy lại nguyên nội dung;
/// - `/ActualText` + `/Alt` của các phần tử cây thẻ thuộc trang vừa redact:
///   đây là chữ dành cho trình đọc màn hình, chép ra được y như text thường.
///   Xoá cả trang (thà thừa còn hơn sót — đúng nguyên tắc của module này; sau
///   khi PDFium dựng lại nội dung thì marked-content của trang cũng đã mất).
///
/// Bỏ qua file mã hoá: lopdf sẽ ghi lại KHÔNG mã hoá, làm mất bảo vệ.
fn scrub_after_redact(path: &Path, page_index: u16) -> Option<()> {
    use std::collections::BTreeSet;

    use lopdf::{Dictionary, Document, Object, ObjectId};

    let raw = std::fs::read(path).ok()?;
    if raw.windows(8).any(|w| w == b"/Encrypt") {
        return None;
    }
    let mut doc = Document::load_mem(&raw).ok()?;
    let mut changed = false;

    // --- /Thumb + chữ cây thẻ của trang vừa redact.
    let page_id = doc.get_pages().get(&(page_index as u32 + 1)).copied();
    if let Some(pid) = page_id {
        if let Ok(p) = doc.get_dictionary_mut(pid) {
            if p.has(b"Thumb") {
                p.remove(b"Thumb");
                changed = true;
            }
        }
        let mut victims: BTreeSet<ObjectId> = doc
            .objects
            .iter()
            .filter(|(_, o)| {
                o.as_dict()
                    .map(|d| {
                        (d.has(b"ActualText") || d.has(b"Alt"))
                            && d.get(b"Pg").and_then(Object::as_reference).ok() == Some(pid)
                    })
                    .unwrap_or(false)
            })
            .map(|(id, _)| *id)
            .collect();
        // /Pg được KẾ THỪA từ phần tử cha → phải duyệt cây thẻ mới biết hết
        // phần tử nào thuộc trang vừa redact.
        if let Some(root) = doc
            .trailer
            .get(b"Root")
            .and_then(Object::as_reference)
            .ok()
            .and_then(|r| doc.get_dictionary(r).ok())
            .and_then(|c| c.get(b"StructTreeRoot").ok())
            .cloned()
        {
            let mut seen = BTreeSet::new();
            collect_tagged_on_page(&doc, &root, None, pid, &mut victims, &mut seen, 0);
        }
        for id in victims {
            if let Ok(d) = doc.get_dictionary_mut(id) {
                d.remove(b"ActualText");
                d.remove(b"Alt");
                changed = true;
            }
        }
    }

    // Annotation còn sống = còn nằm trong /Annots của một trang nào đó.
    let mut live: BTreeSet<ObjectId> = BTreeSet::new();
    for (_, pid) in doc.get_pages() {
        let Ok(page) = doc.get_dictionary(pid) else { continue };
        let annots = match page.get(b"Annots") {
            Ok(Object::Reference(r)) => doc.get_object(*r).and_then(Object::as_array).ok(),
            Ok(Object::Array(a)) => Some(a),
            _ => None,
        };
        if let Some(a) = annots {
            live.extend(a.iter().filter_map(|o| o.as_reference().ok()));
        }
    }
    fn alive(doc: &Document, id: ObjectId, live: &BTreeSet<ObjectId>, depth: u32) -> bool {
        if live.contains(&id) {
            return true;
        }
        if depth > 32 {
            return false;
        }
        let Ok(d) = doc.get_dictionary(id) else { return false };
        d.get(b"Kids")
            .and_then(Object::as_array)
            .map(|kids| kids.iter().filter_map(|k| k.as_reference().ok()).any(|k| alive(doc, k, live, depth + 1)))
            .unwrap_or(false)
    }

    // --- Field mồ côi trong /AcroForm (phần còn lại của tài liệu giữ nguyên).
    let acro_info = (|| -> Option<(ObjectId, Option<ObjectId>, Dictionary, Option<ObjectId>, Vec<Object>)> {
        let root = doc.trailer.get(b"Root").and_then(Object::as_reference).ok()?;
        let acro_ref = doc.get_dictionary(root).ok()?.get(b"AcroForm").ok()?.as_reference().ok();
        let acro: Dictionary = match acro_ref {
            Some(id) => doc.get_dictionary(id).ok()?.clone(),
            None => doc.get_dictionary(root).ok()?.get(b"AcroForm").and_then(Object::as_dict).ok()?.clone(),
        };
        let fields_ref = acro.get(b"Fields").and_then(Object::as_reference).ok();
        let fields: Vec<Object> = match fields_ref {
            Some(id) => doc.get_object(id).and_then(Object::as_array).ok()?.clone(),
            None => acro.get(b"Fields").and_then(Object::as_array).ok()?.clone(),
        };
        Some((root, acro_ref, acro, fields_ref, fields))
    })();
    if let Some((root, acro_ref, acro, fields_ref, fields)) = acro_info {
        let kept: Vec<Object> = fields
            .iter()
            .filter(|f| f.as_reference().map(|id| alive(&doc, id, &live, 0)).unwrap_or(true))
            .cloned()
            .collect();
        if kept.len() != fields.len() {
            changed = true;
            if kept.is_empty() {
                if let Ok(c) = doc.get_dictionary_mut(root) {
                    c.remove(b"AcroForm");
                }
            } else {
                match fields_ref {
                    Some(id) => {
                        if let Some(o) = doc.objects.get_mut(&id) {
                            *o = Object::Array(kept);
                        }
                    }
                    None => {
                        let mut a = acro.clone();
                        a.set("Fields", Object::Array(kept));
                        match acro_ref {
                            Some(id) => {
                                if let Ok(d) = doc.get_dictionary_mut(id) {
                                    *d = a;
                                }
                            }
                            None => {
                                if let Ok(c) = doc.get_dictionary_mut(root) {
                                    c.set("AcroForm", Object::Dictionary(a));
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    if !changed {
        return None; // không có gì sót → giữ nguyên file PDFium đã ghi
    }
    doc.prune_objects();
    crate::pdfobj::sync_max_id(&mut doc);
    doc.save(path).ok()?;
    Some(())
}

/// Duyệt cây thẻ, gom phần tử có /ActualText hoặc /Alt thuộc trang `page`
/// (/Pg kế thừa từ cha khi phần tử không tự khai).
fn collect_tagged_on_page(
    doc: &lopdf::Document,
    node: &lopdf::Object,
    inherited_pg: Option<lopdf::ObjectId>,
    page: lopdf::ObjectId,
    out: &mut std::collections::BTreeSet<lopdf::ObjectId>,
    seen: &mut std::collections::BTreeSet<lopdf::ObjectId>,
    depth: u32,
) {
    use lopdf::Object;

    if depth > 64 {
        return;
    }
    match node {
        Object::Array(a) => {
            for x in a {
                collect_tagged_on_page(doc, x, inherited_pg, page, out, seen, depth + 1);
            }
        }
        Object::Reference(id) => {
            if !seen.insert(*id) {
                return;
            }
            if let Ok(d) = doc.get_dictionary(*id) {
                let pg = d.get(b"Pg").and_then(Object::as_reference).ok().or(inherited_pg);
                if pg == Some(page) && (d.has(b"ActualText") || d.has(b"Alt")) {
                    out.insert(*id);
                }
                if let Ok(k) = d.get(b"K") {
                    collect_tagged_on_page(doc, &k.clone(), pg, page, out, seen, depth + 1);
                }
            }
        }
        Object::Dictionary(d) => {
            let pg = d.get(b"Pg").and_then(Object::as_reference).ok().or(inherited_pg);
            if let Ok(k) = d.get(b"K") {
                collect_tagged_on_page(doc, &k.clone(), pg, page, out, seen, depth + 1);
            }
        }
        _ => {}
    }
}

/// Bề rộng chuỗi (điểm) ở cỡ `size` theo metrics font.
fn text_width(face: &ttf_parser::Face, s: &str, size: f32) -> f32 {
    let upem = face.units_per_em().max(1) as f32;
    s.chars()
        .map(|c| {
            face.glyph_index(c)
                .and_then(|g| face.glyph_hor_advance(g))
                .map(|a| a as f32)
                .unwrap_or(upem * 0.5)
        })
        .sum::<f32>()
        * size
        / upem
}

/// Dàn chữ phủ trong vùng `a`: trả các (chuỗi, x, baseline, cỡ). Cỡ None →
/// tự co vừa vùng (như Foxit "Auto-size text to fit redaction region"); lặp →
/// nhiều hàng, mỗi hàng lặp chữ kín bề ngang.
fn layout_overlay(text: &str, face: &ttf_parser::Face, a: &Rect, style: &RedactStyle) -> Vec<(String, f32, f32, f32)> {
    let w = (a.right - a.left).max(0.0);
    let h = (a.top - a.bottom).max(0.0);
    if w < 2.0 || h < 2.0 {
        return Vec::new();
    }
    let pad = (h * 0.08).clamp(0.5, 3.0);
    let unit_w = text_width(face, text, 1.0).max(0.01);
    let fit_w = (w - 2.0 * pad) / unit_w;
    let mut size = match style.font_size {
        Some(s) if s > 0.0 => s,
        _ => ((h - 2.0 * pad) * 0.8).min(if style.repeat { f32::MAX } else { fit_w }).min(48.0),
    };
    // Cỡ cố định mà không vừa → co lại (không để chữ tràn khỏi vùng).
    size = size.min(fit_w).min((h - 2.0 * pad) * 0.9);
    if size < 3.0 {
        return Vec::new();
    }
    let asc = face.ascender() as f32 / face.units_per_em().max(1) as f32;
    let desc = -(face.descender() as f32) / face.units_per_em().max(1) as f32;
    let line_h = size * (asc + desc).max(1.0) * 1.05;
    let place = |s: String, y: f32| {
        let tw = text_width(face, &s, size);
        let x = match style.align {
            RedactAlign::Left => a.left + pad,
            RedactAlign::Center => a.left + (w - tw) / 2.0,
            RedactAlign::Right => a.right - pad - tw,
        };
        (s, x, y, size)
    };
    if !style.repeat {
        // Căn giữa theo chiều dọc (theo hộp ascent+descent).
        let y = a.bottom + (h - size * (asc + desc)) / 2.0 + size * desc;
        return vec![place(text.to_string(), y)];
    }
    let sep = " ";
    let unit = format!("{text}{sep}");
    let per_row = (((w - 2.0 * pad) + text_width(face, sep, size)) / text_width(face, &unit, size)).floor().max(1.0) as usize;
    let rows = ((h - 2.0 * pad) / line_h).floor().max(1.0) as usize;
    let row_str = vec![text; per_row].join(sep);
    let block_h = rows as f32 * line_h;
    let top0 = a.top - (h - block_h) / 2.0;
    (0..rows)
        .map(|r| {
            let y = top0 - line_h * r as f32 - size * asc;
            place(row_str.clone(), y)
        })
        .collect()
}

/// Lập kế hoạch tỉa 1 text object theo ký tự. Trả None nếu không chắc chắn
/// (xoay/nghiêng, không đọc được font, không map được char box) → caller xoá cả.
fn plan_text_trim(
    source_index: usize,
    obj: &PdfPageObject,
    bounds: &Rect,
    areas: &[Rect],
    char_boxes: &[CharBox],
) -> Option<TextTrimPlan> {
    let t = obj.as_text_object()?;
    let m = obj.matrix().ok()?;
    // Guard: có xoay/nghiêng (b,c đáng kể) → không tỉa (đặt lại theo trục ngang
    // sẽ sai). Xoá nguyên object cho an toàn.
    if m.b().abs() > 0.01 || m.c().abs() > 0.01 {
        return None;
    }
    let font_bytes = pick_font_bytes(t)?;
    let tf = t.unscaled_font_size().value.max(1.0);
    let color = t.fill_color().unwrap_or(PdfColor::new(0, 0, 0, 255));

    // Char box thuộc object này ≈ box có tâm nằm trong bounds (nới nhẹ).
    let pad = 1.0;
    let mut chars: Vec<&CharBox> = char_boxes
        .iter()
        .filter(|cb| {
            let cx = (cb.left + cb.right) / 2.0;
            let cy = (cb.bottom + cb.top) / 2.0;
            cx >= bounds.left - pad
                && cx <= bounds.right + pad
                && cy >= bounds.bottom - pad
                && cy <= bounds.top + pad
        })
        .collect();
    if chars.is_empty() {
        return None;
    }
    chars.sort_by(|a, b| a.left.partial_cmp(&b.left).unwrap_or(std::cmp::Ordering::Equal));

    // Gom các ký tự KHÔNG bị vùng redact chạm thành đoạn liên tiếp.
    let baseline = m.f();
    let mut segments: Vec<KeptSegment> = Vec::new();
    let mut cur = String::new();
    let mut cur_left = 0.0f32;
    for cb in &chars {
        let cut = areas.iter().any(|a| rect_hits_box(a, cb));
        if cut {
            if !cur.is_empty() {
                segments.push(KeptSegment { text: std::mem::take(&mut cur), left: cur_left, baseline });
            }
        } else {
            // Ký tự sinh của PDFium (\r, \n, gạch nối U+0002…) không có glyph:
            // ghi lại vào text object mới sẽ vẽ ra ô "▯" (.notdef).
            if cb.ch.chars().all(char::is_control) {
                continue;
            }
            if cur.is_empty() {
                cur_left = cb.left;
            }
            cur.push_str(&cb.ch);
        }
    }
    if !cur.is_empty() {
        segments.push(KeptSegment { text: cur, left: cur_left, baseline });
    }

    Some(TextTrimPlan { source_index, segments, tf, linear: (m.a(), m.b(), m.c(), m.d()), color, font_bytes })
}

/// Chọn bytes font để dựng lại đoạn giữ: ưu tiên font NHÚNG gốc, sau đó font
/// hệ thống cùng họ, cuối cùng font mặc định.
fn pick_font_bytes(t: &PdfPageTextObject) -> Option<Vec<u8>> {
    if t.font().is_embedded().unwrap_or(false) {
        if let Ok(bytes) = t.font().data() {
            if ttf_parser::Face::parse(&bytes, 0).is_ok() {
                return Some(bytes);
            }
        }
    }
    let raw = t.font().name();
    let (family, bold, italic) = fontmatch::clean_font_name(&raw);
    fontmatch::find_family_font_bytes(&family, bold, italic)
        .or_else(|| crate::annot::find_font_bytes(bold, italic))
}

/// Kết quả `plan_text_trim` (đặt ngoài để dùng trong chữ ký hàm trên).
struct TextTrimPlan {
    source_index: usize,
    segments: Vec<KeptSegment>,
    tf: f32,
    linear: (f32, f32, f32, f32),
    color: PdfColor,
    font_bytes: Vec<u8>,
}
