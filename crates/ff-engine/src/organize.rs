//! Tổ chức trang (Phase 3): chèn/xoá/xoay/trích/thay/đảo/merge/split/crop.
//!
//! Mọi thao tác quy về MỘT core: `build_document` dựng tài liệu MỚI bằng cách
//! copy trang theo đúng thứ tự mô tả trong `plan` từ một hoặc nhiều tài liệu
//! nguồn (PDFium `FPDF_ImportPages*` giữ nguyên nội dung + annotation của
//! trang), rồi áp rotation/crop sau khi copy xong. Insert/Delete/Reorder/
//! Replace/Extract/Merge/Split chỉ là cách build `plan` khác nhau ở tầng gọi
//! (Tauri command) — không cần nhiều hàm engine riêng cho từng thao tác.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use pdfium_render::prelude::*;

use crate::text::Rect;
use crate::EngineError;

/// Nguồn của một trang trong tài liệu đích.
#[derive(Clone, Debug)]
pub enum PageSource {
    /// Copy trang `src_index` từ file `source` (None = tài liệu chính truyền
    /// vào `build_document`, đã mở kèm `password` nếu có).
    Existing { source: Option<PathBuf>, src_index: u16 },
    /// Trang trắng mới, kích thước theo điểm PDF.
    Blank { width_pt: f32, height_pt: f32 },
}

/// Một "khe" trang trong tài liệu đích.
#[derive(Clone, Debug)]
pub struct PagePlanEntry {
    pub page: PageSource,
    /// Cộng dồn vào rotation hiện có của trang nguồn (0/90/180/270, có thể âm).
    pub rotation_delta: i32,
    /// Nếu có: đặt làm CropBox mới (điểm PDF, gốc toạ độ dưới-trái trang).
    pub crop: Option<Rect>,
}

impl PagePlanEntry {
    pub fn existing(src_index: u16) -> Self {
        PagePlanEntry { page: PageSource::Existing { source: None, src_index }, rotation_delta: 0, crop: None }
    }

    pub fn from_file(source: PathBuf, src_index: u16) -> Self {
        PagePlanEntry { page: PageSource::Existing { source: Some(source), src_index }, rotation_delta: 0, crop: None }
    }

    pub fn blank(width_pt: f32, height_pt: f32) -> Self {
        PagePlanEntry { page: PageSource::Blank { width_pt, height_pt }, rotation_delta: 0, crop: None }
    }
}

/// Khổ trang nhỏ nhất/lớn nhất cho trang trắng, theo điểm PDF.
///
/// Đặc tả PDF giới hạn mỗi cạnh ở 14400 pt (200 inch); dưới 72 pt (1 inch) thì
/// trang gần như vô dụng. `create::blank_pdf` đã kẹp đúng khoảng này — trước
/// đây `build_document` thì KHÔNG, nên `PageSource::Blank { width_pt: 1e9, .. }`
/// vẫn tạo ra trang vượt xa giới hạn mà hàm vẫn báo thành công.
const BLANK_MIN_PT: f32 = 72.0;
const BLANK_MAX_PT: f32 = 14400.0;

/// Kẹp khổ trang trắng về khoảng hợp lệ (GIỐNG `blank_pdf` — kẹp, không báo
/// lỗi, để thao tác "chèn trang trắng" ở UI không gãy vì một con số lẻ).
/// Riêng NaN/∞ thì không có giá trị kẹp nào có nghĩa → báo lỗi.
fn clamp_blank_size(width_pt: f32, height_pt: f32) -> Result<(f32, f32), EngineError> {
    if !width_pt.is_finite() || !height_pt.is_finite() {
        return Err(EngineError::Pdfium(format!(
            "khổ trang trắng không hợp lệ: {width_pt} x {height_pt} pt"
        )));
    }
    Ok((
        width_pt.clamp(BLANK_MIN_PT, BLANK_MAX_PT),
        height_pt.clamp(BLANK_MIN_PT, BLANK_MAX_PT),
    ))
}

fn rotation_to_enum(deg: i32) -> PdfPageRenderRotation {
    match ((deg % 360) + 360) % 360 {
        90 => PdfPageRenderRotation::Degrees90,
        180 => PdfPageRenderRotation::Degrees180,
        270 => PdfPageRenderRotation::Degrees270,
        _ => PdfPageRenderRotation::None,
    }
}

fn rotation_to_degrees(r: PdfPageRenderRotation) -> i32 {
    match r {
        PdfPageRenderRotation::None => 0,
        PdfPageRenderRotation::Degrees90 => 90,
        PdfPageRenderRotation::Degrees180 => 180,
        PdfPageRenderRotation::Degrees270 => 270,
    }
}

/// Dựng tài liệu mới theo `plan`, ghi ra `output`. `main_input` là tài liệu
/// "đang mở" dùng cho các khe có `source: None`; `password` chỉ áp cho
/// `main_input` (file nguồn khác giả định không mã hoá — đủ cho Phase 3).
pub fn build_document(
    pdfium: &Pdfium,
    main_input: &Path,
    plan: &[PagePlanEntry],
    output: &Path,
    password: Option<&str>,
) -> Result<(), EngineError> {
    build_document_ex(pdfium, main_input, plan, output, password, true)
}

/// `carry` = false: chỉ dựng trang (không ghép bookmark/form) — dùng để ĐO dung
/// lượng khi tách theo dung lượng (nhanh, kích thước gần như nhau).
pub(crate) fn build_document_ex(
    pdfium: &Pdfium,
    main_input: &Path,
    plan: &[PagePlanEntry],
    output: &Path,
    password: Option<&str>,
    carry: bool,
) -> Result<(), EngineError> {
    if plan.is_empty() {
        return Err(EngineError::Pdfium(
            "plan rỗng — tài liệu phải có ít nhất 1 trang".into(),
        ));
    }
    if let Some(e) = plan.iter().find(|e| e.rotation_delta.rem_euclid(90) != 0) {
        return Err(EngineError::Pdfium(format!(
            "góc xoay {}° không hợp lệ — phải là bội số của 90",
            e.rotation_delta
        )));
    }

    // Lớp bảo vệ cần áp lại cho tệp ra (xem `seal_source`). Kiểm TRƯỚC khi dựng
    // để tổ hợp bị từ chối không tốn công. `carry == false` chỉ là bản đo dung
    // lượng (tệp tạm vứt đi) nên bỏ qua.
    let seal_src = if carry { seal_source(main_input, plan)? } else { None };

    // Mở mỗi file nguồn đúng 1 lần, dùng lại cho mọi khe trỏ tới nó.
    let mut cache: HashMap<PathBuf, PdfDocument> = HashMap::new();
    for entry in plan {
        if let PageSource::Existing { source, .. } = &entry.page {
            let path = source.clone().unwrap_or_else(|| main_input.to_path_buf());
            if !cache.contains_key(&path) {
                let pw = if path == main_input { password } else { None };
                let doc = pdfium
                    .load_pdf_from_file(&path, pw)
                    .map_err(|e| EngineError::Pdfium(format!("mở {}: {}", path.display(), crate::pdfium_msg(&e))))?;
                cache.insert(path, doc);
            }
        }
    }

    let mut dest = pdfium
        .create_new_pdf()
        .map_err(|e| EngineError::Pdfium(format!("tạo tài liệu mới: {e}")))?;

    for entry in plan {
        let dest_index = dest.pages().len();
        match &entry.page {
            PageSource::Existing { source, src_index } => {
                let path = source.clone().unwrap_or_else(|| main_input.to_path_buf());
                let src_doc = cache.get(&path).expect("đã mở ở vòng trên");
                if *src_index >= src_doc.pages().len() {
                    return Err(EngineError::Pdfium(format!(
                        "trang {} không tồn tại trong {} ({} trang)",
                        *src_index as u32 + 1,
                        path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
                        src_doc.pages().len()
                    )));
                }
                dest.pages_mut()
                    .copy_page_from_document(src_doc, *src_index, dest_index)
                    .map_err(|e| EngineError::Pdfium(format!("copy trang {src_index}: {e}")))?;
            }
            PageSource::Blank { width_pt, height_pt } => {
                let (w, h) = clamp_blank_size(*width_pt, *height_pt)?;
                dest.pages_mut()
                    .create_page_at_index(
                        PdfPagePaperSize::Custom(PdfPoints::new(w), PdfPoints::new(h)),
                        dest_index,
                    )
                    .map_err(|e| EngineError::Pdfium(format!("tạo trang trắng: {e}")))?;
            }
        }
    }

    // Áp rotation/crop SAU khi đã copy hết toàn bộ (đảm bảo đủ trang & index ổn định).
    for (i, entry) in plan.iter().enumerate() {
        if entry.rotation_delta == 0 && entry.crop.is_none() {
            continue;
        }
        let mut page = dest
            .pages()
            .get(i as u16)
            .map_err(|e| EngineError::Pdfium(format!("lấy trang đích {i}: {e}")))?;
        if entry.rotation_delta != 0 {
            let cur = rotation_to_degrees(page.rotation().unwrap_or(PdfPageRenderRotation::None));
            page.set_rotation(rotation_to_enum(cur + entry.rotation_delta));
        }
        if let Some(c) = &entry.crop {
            page.boundaries_mut()
                .set_crop(PdfRect::new(
                    PdfPoints::new(c.bottom),
                    PdfPoints::new(c.left),
                    PdfPoints::new(c.top),
                    PdfPoints::new(c.right),
                ))
                .map_err(|e| EngineError::Pdfium(format!("crop trang {i}: {e}")))?;
        }
    }

    drop(cache);
    if !carry {
        dest.save_to_file(output)
            .map_err(|e| EngineError::Pdfium(format!("lưu file: {}", crate::pdfium_msg(&e))))?;
        return Ok(());
    }
    // Ghi ra tệp TẠM trước: `output` có thể chính là `main_input` (Lưu đè tệp
    // đang mở) — bước ghép cấu trúc dưới đây còn phải đọc bản GỐC.
    let tmp = output.with_extension(format!("ffbuild{}.tmp", std::process::id()));
    dest.save_to_file(&tmp)
        .map_err(|e| EngineError::Pdfium(format!("lưu file: {}", crate::pdfium_msg(&e))))?;
    drop(dest);

    // FPDF_ImportPages chỉ copy TRANG: bookmark, form (/AcroForm) và named
    // destination nằm ở catalog nên bị mất → xoay 1 trang rồi Lưu từng làm mất
    // toàn bộ bookmark/ô form. Ghép lại ở tầng object (best-effort: lỗi ở bước
    // này không được làm hỏng tệp đã dựng).
    if let Err(e) = carry_over_structure(main_input, plan, &tmp) {
        eprintln!("organize: không giữ được bookmark/form: {e}");
    }
    // Áp lại mã hoá của nguồn lên tệp tạm TRƯỚC khi đổi tên: lúc này `main_input`
    // (có thể chính là `output`) vẫn còn nguyên bản gốc làm khuôn. Lỗi → xoá tệp
    // tạm và báo lỗi, không bao giờ để lọt bản đã tháo bảo vệ.
    if let Some(src) = &seal_src {
        if let Err(e) = crate::qpdf::copy_encryption(src, &tmp) {
            let _ = std::fs::remove_file(&tmp);
            return Err(EngineError::Pdfium(format!(
                "không áp lại được lớp bảo vệ (mã hoá) của tài liệu gốc nên đã huỷ tệp kết quả \
                 — nếu muốn bản không bảo vệ, hãy Bảo vệ ▸ Gỡ mật khẩu trước. Chi tiết: {e}"
            )));
        }
    }
    std::fs::rename(&tmp, output).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        EngineError::Io(e)
    })
}

/// Tệp nguồn nào làm "khuôn" mã hoá cho tệp ra (`None` = tệp ra không mã hoá).
///
/// PDFium dựng tài liệu MỚI nên tệp ra luôn KHÔNG mã hoá — với tài liệu chỉ có
/// mật khẩu chủ (giới hạn quyền sao chép/sửa/in) tức là tự ý tháo bảo vệ. Chính
/// sách:
///
/// * mọi nguồn dùng trong plan đều chỉ-mật-khẩu-chủ VÀ cùng một lớp bảo vệ
///   (cùng thuật toán + cờ quyền /P) → áp lại lớp bảo vệ của nguồn ĐẦU TIÊN
///   (qpdf `--copy-encryption`, giữ cả mật khẩu chủ);
/// * trộn nguồn bảo vệ với nguồn thường, hoặc bảo vệ khác nhau → TỪ CHỐI: áp
///   lớp bảo vệ của một tệp lên trang của tệp kia hoặc nới/siết quyền ngoài ý
///   muốn đều là cách tháo bảo vệ âm thầm;
/// * nguồn có mật khẩu MỞ (người dùng đã nhập mật khẩu): không có mật khẩu
///   rỗng để áp lại → coi như thường, tệp ra không mã hoá — y như trước đây
///   (người dùng chủ động mở khoá tài liệu của chính mình).
fn seal_source(main_input: &Path, plan: &[PagePlanEntry]) -> Result<Option<PathBuf>, EngineError> {
    use crate::qpdf::{source_protection, SourceProtection};
    let mut paths: Vec<PathBuf> = Vec::new();
    for e in plan {
        if let PageSource::Existing { source, .. } = &e.page {
            let p = source.clone().unwrap_or_else(|| main_input.to_path_buf());
            if !paths.contains(&p) {
                paths.push(p);
            }
        }
    }
    let prots: Vec<SourceProtection> = paths.iter().map(|p| source_protection(p)).collect();
    let owner: Vec<&String> = prots
        .iter()
        .filter_map(|p| if let SourceProtection::OwnerOnly(s) = p { Some(s) } else { None })
        .collect();
    if owner.is_empty() {
        return Ok(None);
    }
    if owner.len() == prots.len() && owner.iter().all(|s| *s == owner[0]) {
        let first = prots.iter().position(|p| matches!(p, SourceProtection::OwnerOnly(_))).unwrap_or(0);
        return Ok(Some(paths[first].clone()));
    }
    Err(EngineError::Pdfium(
        "các tệp nguồn có lớp mã hoá/bảo vệ KHÁC nhau (hoặc trộn tệp bảo vệ với tệp thường) — \
         kết quả sẽ làm mất hoặc đổi lớp bảo vệ của một số tệp. Hãy Bảo vệ ▸ Gỡ mật khẩu \
         từng tệp cần thiết rồi thử lại (ENCRYPTED)"
            .into(),
    ))
}

/// Cache tài liệu nguồn đã đọc bằng lopdf (khoá: đường dẫn + cỡ + giờ sửa) —
/// Tách theo bookmark/khoảng trang dựng N phần từ CÙNG 1 tệp: không phân tích
/// lại tệp nguồn N lần.
fn load_source_cached(path: &Path) -> Option<std::sync::Arc<lopdf::Document>> {
    use std::sync::{Arc, Mutex};
    type Key = (PathBuf, u64, Option<std::time::SystemTime>);
    static CACHE: Mutex<Vec<(Key, Arc<lopdf::Document>)>> = Mutex::new(Vec::new());
    let meta = std::fs::metadata(path).ok()?;
    let key: Key = (path.to_path_buf(), meta.len(), meta.modified().ok());
    if let Ok(c) = CACHE.lock() {
        if let Some((_, d)) = c.iter().find(|(k, _)| *k == key) {
            return Some(d.clone());
        }
    }
    // load_readable: tệp chỉ-mật-khẩu-chủ AES-256 (lopdf không tự giải) vẫn đọc
    // được bookmark/form qua qpdf; tệp có mật khẩu MỞ vẫn bị bỏ qua như trước.
    let doc = crate::pdfobj::load_readable(path).ok().filter(|d| !d.is_encrypted())?;
    let doc = Arc::new(doc);
    if let Ok(mut c) = CACHE.lock() {
        c.retain(|(k, _)| k.0 != key.0);
        c.insert(0, (key, doc.clone()));
        c.truncate(2);
    }
    Some(doc)
}

/// Copy sâu 1 object từ `src` sang `dst` (cấp ObjectId mới, nhớ ánh xạ để object
/// dùng chung chỉ copy 1 lần).
fn import_obj(
    src: &lopdf::Document,
    dst: &mut lopdf::Document,
    o: &lopdf::Object,
    map: &mut HashMap<lopdf::ObjectId, lopdf::ObjectId>,
) -> lopdf::Object {
    use lopdf::Object;
    match o {
        Object::Reference(id) => {
            if let Some(n) = map.get(id) {
                return Object::Reference(*n);
            }
            let Ok(target) = src.get_object(*id) else { return Object::Null };
            // Tham chiếu tới TRANG chưa ánh xạ (vd /P của widget không theo sang)
            // → bỏ, tránh kéo cả trang/cây trang nguồn vào tệp đích.
            if let Ok(d) = target.as_dict() {
                if d.has_type(b"Page") || d.has_type(b"Pages") {
                    return Object::Null;
                }
            }
            let target = target.clone();
            let new_id = dst.new_object_id();
            map.insert(*id, new_id);
            let copied = import_obj(src, dst, &target, map);
            dst.objects.insert(new_id, copied);
            Object::Reference(new_id)
        }
        Object::Array(a) => Object::Array(a.iter().map(|x| import_obj(src, dst, x, map)).collect()),
        Object::Dictionary(d) => Object::Dictionary(import_dict(src, dst, d, map)),
        Object::Stream(s) => {
            let mut ns = s.clone();
            ns.dict = import_dict(src, dst, &s.dict, map);
            Object::Stream(ns)
        }
        other => other.clone(),
    }
}

fn import_dict(
    src: &lopdf::Document,
    dst: &mut lopdf::Document,
    d: &lopdf::Dictionary,
    map: &mut HashMap<lopdf::ObjectId, lopdf::ObjectId>,
) -> lopdf::Dictionary {
    let mut nd = lopdf::Dictionary::new();
    for (k, v) in d.iter() {
        nd.set(k.clone(), import_obj(src, dst, v, map));
    }
    nd
}

/// Bookmark trỏ trang đã bị bỏ: giữ nếu còn con/URI (không còn đích), bỏ nếu không.
fn remap_outline(items: Vec<crate::Bookmark>, pages: &HashMap<u32, u32>) -> Vec<crate::Bookmark> {
    items
        .into_iter()
        .filter_map(|mut b| {
            b.children = remap_outline(std::mem::take(&mut b.children), pages);
            match b.page_index {
                Some(p) => match pages.get(&p) {
                    Some(&d) => {
                        b.page_index = Some(d);
                        Some(b)
                    }
                    None if b.children.is_empty() && b.uri.is_none() => None,
                    None => {
                        b.page_index = None;
                        Some(b)
                    }
                },
                None => Some(b),
            }
        })
        .collect()
}

/// Widget đích ↔ widget nguồn ghép theo vị trí trong /Annots (PDFium giữ thứ
/// tự); field cha được copy từ nguồn với /Kids gồm MỌI bản sao widget có trong
/// tệp đích (trang nhân bản / trộn cùng tệp 2 lần → widget của bản sao vẫn
/// thuộc field, không "mồ côi"). Trả true nếu có sửa.
fn reattach_field_parents(
    src: &lopdf::Document,
    out: &mut lopdf::Document,
    pairs: &[(u32, usize)],
    out_pages: &[lopdf::ObjectId],
) -> bool {
    use lopdf::Object;
    let src_pages = src.get_pages();
    let mut map: HashMap<lopdf::ObjectId, lopdf::ObjectId> = HashMap::new();
    let mut wmap: HashMap<lopdf::ObjectId, Vec<lopdf::ObjectId>> = HashMap::new();
    let mut todo: Vec<(lopdf::ObjectId, lopdf::ObjectId)> = Vec::new();
    for &(si, di) in pairs {
        let (Some(&sp), Some(&op)) = (src_pages.get(&(si + 1)), out_pages.get(di)) else { continue };
        map.entry(sp).or_insert(op);
        let sa = crate::pdfobj::page_annots_raw(src, sp);
        let oa = crate::pdfobj::page_annots_raw(out, op);
        if sa.len() != oa.len() {
            continue; // không chắc ghép đúng → không đụng tới
        }
        for (s_ref, o_ref) in sa.iter().zip(oa.iter()) {
            let (Ok(sid), Ok(oid)) = (s_ref.as_reference(), o_ref.as_reference()) else { continue };
            let Some(parent) = src
                .get_dictionary(sid)
                .ok()
                .and_then(|d| d.get(b"Parent").ok())
                .and_then(|o| o.as_reference().ok())
            else {
                continue;
            };
            wmap.entry(sid).or_default().push(oid);
            todo.push((oid, parent));
        }
    }
    if todo.is_empty() {
        return false;
    }
    for (oid, sp) in todo {
        let np = import_field(src, out, sp, &mut map, &wmap);
        if let Ok(d) = out.get_object_mut(oid).and_then(Object::as_dict_mut) {
            d.set("Parent", Object::Reference(np));
        }
    }
    true
}

/// Field nguồn có (con cháu) là widget đã sang tệp đích không.
fn field_has_mapped(
    src: &lopdf::Document,
    fid: lopdf::ObjectId,
    wmap: &HashMap<lopdf::ObjectId, Vec<lopdf::ObjectId>>,
    depth: u32,
) -> bool {
    if wmap.contains_key(&fid) {
        return true;
    }
    if depth > 16 {
        return false;
    }
    let Ok(d) = src.get_dictionary(fid) else { return false };
    let Some(lopdf::Object::Array(kids)) = crate::pdfobj::dict_get(src, d, b"Kids") else { return false };
    kids.iter()
        .filter_map(|k| k.as_reference().ok())
        .any(|k| field_has_mapped(src, k, wmap, depth + 1))
}

fn import_field(
    src: &lopdf::Document,
    out: &mut lopdf::Document,
    fid: lopdf::ObjectId,
    map: &mut HashMap<lopdf::ObjectId, lopdf::ObjectId>,
    wmap: &HashMap<lopdf::ObjectId, Vec<lopdf::ObjectId>>,
) -> lopdf::ObjectId {
    use lopdf::Object;
    if let Some(&n) = map.get(&fid) {
        return n;
    }
    let new_id = out.new_object_id();
    map.insert(fid, new_id);
    let Ok(d) = src.get_dictionary(fid) else {
        out.objects.insert(new_id, Object::Null);
        return new_id;
    };
    let d = d.clone();
    let mut nd = lopdf::Dictionary::new();
    for (k, v) in d.iter() {
        match k.as_slice() {
            b"Kids" => {
                let kids = match crate::pdfobj::deref(src, v) {
                    Object::Array(a) => a.clone(),
                    _ => Vec::new(),
                };
                let mut keep = Vec::new();
                for kid in kids.iter().filter_map(|k| k.as_reference().ok()) {
                    if let Some(copies) = wmap.get(&kid) {
                        keep.extend(copies.iter().map(|o| Object::Reference(*o)));
                    } else if field_has_mapped(src, kid, wmap, 0) {
                        keep.push(Object::Reference(import_field(src, out, kid, map, wmap)));
                    }
                }
                nd.set("Kids", Object::Array(keep));
            }
            b"Parent" => {
                if let Ok(pid) = v.as_reference() {
                    nd.set("Parent", Object::Reference(import_field(src, out, pid, map, wmap)));
                }
            }
            _ => {
                let v = import_obj(src, out, v, map);
                nd.set(k.clone(), v);
            }
        }
    }
    out.objects.insert(new_id, Object::Dictionary(nd));
    new_id
}

/// Một tệp nguồn trong plan: các "lần xuất hiện" (instance — trộn A+A thì A có
/// 2 instance, mỗi instance 1 bảng trang nguồn → trang đích) + mọi cặp trang.
struct CarrySource {
    doc: std::sync::Arc<lopdf::Document>,
    instances: Vec<HashMap<u32, u32>>,
    pairs: Vec<(u32, usize)>,
}

/// Tệp nguồn có gì ở cấp catalog cần mang sang không (bookmark/form/named dest).
fn has_catalog_structure(doc: &lopdf::Document) -> bool {
    let Some(root) = crate::pdfobj::root_id(doc).and_then(|r| doc.get_dictionary(r).ok()) else { return false };
    let outline = crate::pdfobj::dict_of(doc, root, b"Outlines").map(|o| o.has(b"First")).unwrap_or(false);
    let names = crate::pdfobj::dict_of(doc, root, b"Names").map(|n| n.has(b"Dests")).unwrap_or(false);
    outline || names || root.has(b"Dests") || root.has(b"AcroForm")
}

/// Ghép bookmark, form và named destination của các tệp nguồn vào `output`
/// (đã dựng bằng PDFium), đánh lại trang đích theo `plan`.
fn carry_over_structure(main_input: &Path, plan: &[PagePlanEntry], output: &Path) -> Result<(), EngineError> {
    use lopdf::{Dictionary, Object, StringFormat};
    use std::collections::{BTreeMap, HashSet};

    // Gom theo tệp nguồn. Instance mới chỉ khi instance hiện tại đã đủ MỌI trang
    // của tệp mà trang lại xuất hiện (trộn A+A) — nhân bản 1 trang thì vẫn cùng
    // instance (không nhân đôi bookmark).
    let mut paths: Vec<PathBuf> = Vec::new();
    let mut srcs: Vec<Option<CarrySource>> = Vec::new();
    for (di, e) in plan.iter().enumerate() {
        let PageSource::Existing { source, src_index } = &e.page else { continue };
        let path = source.clone().unwrap_or_else(|| main_input.to_path_buf());
        let pos = match paths.iter().position(|p| *p == path) {
            Some(i) => i,
            None => {
                let doc = load_source_cached(&path).filter(|d| has_catalog_structure(d));
                paths.push(path);
                srcs.push(doc.map(|doc| CarrySource { doc, instances: Vec::new(), pairs: Vec::new() }));
                paths.len() - 1
            }
        };
        let Some(s) = srcs[pos].as_mut() else { continue };
        let si = *src_index as u32;
        let total = s.doc.get_pages().len();
        let need_new = match s.instances.last() {
            None => true,
            Some(cur) => cur.contains_key(&si) && cur.len() >= total,
        };
        if need_new {
            s.instances.push(HashMap::new());
        }
        s.instances.last_mut().unwrap().entry(si).or_insert(di as u32);
        s.pairs.push((si, di));
    }
    let srcs: Vec<CarrySource> = srcs.into_iter().flatten().collect();
    if srcs.is_empty() {
        return Ok(()); // không có gì để mang sang → khỏi đọc/ghi lại tệp đích
    }

    let mut out = crate::pdfobj::load(output)?;
    let out_pages: Vec<lopdf::ObjectId> = crate::pdfobj::page_ids(&out);
    let mut changed = false;

    // 1. Bookmark: mỗi instance 1 bản cây (trộn A+A → 2 bản).
    let mut tree = Vec::new();
    for s in &srcs {
        let outline = crate::bookmarks::read_outline_doc(&s.doc);
        for inst in &s.instances {
            tree.extend(remap_outline(outline.clone(), inst));
        }
    }
    if !tree.is_empty() {
        crate::bookmarks::write_outline_doc(&mut out, &tree)?;
        changed = true;
    }

    // 2. Named destination (liên kết nội bộ kiểu hyperref /Dest (name)): dựng lại
    //    name tree phẳng trỏ trang đích mới (instance đầu). Tên trùng giữa các tệp:
    //    tệp đầu thắng.
    let mut dests: BTreeMap<Vec<u8>, Object> = BTreeMap::new();
    for s in &srcs {
        let src: &lopdf::Document = &s.doc;
        let Some(pages) = s.instances.first() else { continue };
        let page_map = crate::bookmarks::page_index_map(src);
        let Some(root) = crate::pdfobj::root_id(src).and_then(|r| src.get_dictionary(r).ok()) else { continue };
        let mut entries: Vec<(Vec<u8>, Object)> = Vec::new();
        if let Some(names) = crate::pdfobj::dict_of(src, root, b"Names") {
            if let Some(node) = crate::pdfobj::dict_of(src, names, b"Dests") {
                entries.extend(crate::pdfobj::name_tree_entries(src, node));
            }
        }
        if let Some(old) = crate::pdfobj::dict_of(src, root, b"Dests") {
            entries.extend(old.iter().map(|(k, v)| (k.clone(), v.clone())));
        }
        for (name, val) in entries {
            if dests.contains_key(&name) {
                continue;
            }
            let Some(r) = crate::bookmarks::resolve_dest(src, &page_map, &val) else { continue };
            let Some(d) = r.page.and_then(|p| pages.get(&p)) else { continue };
            let Some(&pid) = out_pages.get(*d as usize) else { continue };
            dests.insert(name, crate::bookmarks::make_dest(pid, r.fit, r.left, r.top, r.zoom));
        }
    }
    if !dests.is_empty() {
        let mut arr = Vec::with_capacity(dests.len() * 2);
        for (k, v) in dests {
            arr.push(Object::String(k, StringFormat::Literal));
            arr.push(v);
        }
        let mut node = Dictionary::new();
        node.set("Names", Object::Array(arr));
        let node_id = out.add_object(Object::Dictionary(node));
        if let Some(root) = crate::pdfobj::root_id(&out) {
            if let Ok(cat) = out.get_object_mut(root).and_then(Object::as_dict_mut) {
                let mut names = match cat.get(b"Names") {
                    Ok(Object::Dictionary(d)) => d.clone(),
                    _ => Dictionary::new(),
                };
                names.set("Dests", Object::Reference(node_id));
                cat.set("Names", Object::Dictionary(names));
                changed = true;
            }
        }
    }

    // 3. Form. PDFium copy widget theo trang nhưng KHÔNG copy field cha: /Parent
    //    của widget giữ nguyên SỐ object cũ → trỏ nhầm object khác trong tệp mới
    //    (nhóm radio/field phân cấp mất hẳn). Ghép lại cây field từ tệp nguồn,
    //    rồi dựng /AcroForm /Fields từ gốc của mọi widget (catalog cũng bị mất).
    for s in &srcs {
        if reattach_field_parents(&s.doc, &mut out, &s.pairs, &out_pages) {
            changed = true;
        }
    }
    let mut roots: Vec<lopdf::ObjectId> = Vec::new();
    let mut seen = HashSet::new();
    for &pid in &out_pages {
        for (id, d) in crate::pdfobj::page_annots(&out, pid) {
            let Some(mut id) = id else { continue };
            let is_widget = d
                .get(b"Subtype")
                .ok()
                .and_then(|o| o.as_name().ok())
                .map(|n| n == b"Widget")
                .unwrap_or(false);
            if !is_widget {
                continue;
            }
            for _ in 0..32 {
                let parent = out
                    .get_dictionary(id)
                    .ok()
                    .and_then(|d| d.get(b"Parent").ok())
                    .and_then(|o| o.as_reference().ok());
                match parent {
                    Some(p) => id = p,
                    None => break,
                }
            }
            if seen.insert(id) {
                roots.push(id);
            }
        }
    }
    let has_acro = crate::pdfobj::root_id(&out)
        .and_then(|r| out.get_dictionary(r).ok())
        .map(|c| c.has(b"AcroForm"))
        .unwrap_or(false);
    if !roots.is_empty() && !has_acro {
        let mut acro = Dictionary::new();
        acro.set("Fields", Object::Array(roots.iter().map(|r| Object::Reference(*r)).collect()));
        // DA/DR/NeedAppearances/SigFlags của tệp nguồn đầu tiên có form.
        let src_acro = srcs.iter().find_map(|s| {
            let src: &lopdf::Document = &s.doc;
            let root = crate::pdfobj::root_id(src)?;
            let cat = src.get_dictionary(root).ok()?;
            crate::pdfobj::dict_of(src, cat, b"AcroForm").map(|a| (src, a.clone()))
        });
        if let Some((src, a)) = src_acro {
            let mut map = HashMap::new();
            for key in [&b"DA"[..], &b"DR"[..], &b"NeedAppearances"[..], &b"SigFlags"[..], &b"Q"[..]] {
                if let Ok(v) = a.get(key) {
                    let v = import_obj(src, &mut out, v, &mut map);
                    acro.set(key.to_vec(), v);
                }
            }
        }
        let acro_id = out.add_object(Object::Dictionary(acro));
        if let Some(root) = crate::pdfobj::root_id(&out) {
            if let Ok(cat) = out.get_object_mut(root).and_then(Object::as_dict_mut) {
                cat.set("AcroForm", Object::Reference(acro_id));
                changed = true;
            }
        }
    }

    if !changed {
        return Ok(());
    }
    let tmp = output.with_extension("ffcarry.tmp");
    crate::pdfobj::save(&mut out, &tmp)?;
    std::fs::rename(&tmp, output).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        EngineError::Io(e)
    })
}

/// Plan "identity": giữ nguyên toàn bộ trang của `input` theo thứ tự hiện tại
/// (dùng làm điểm khởi đầu cho UI Organize, hoặc test).
pub fn identity_plan(pdfium: &Pdfium, input: &Path, password: Option<&str>) -> Result<Vec<PagePlanEntry>, EngineError> {
    let count = crate::render::page_count(pdfium, input, password)?;
    Ok((0..count).map(PagePlanEntry::existing).collect())
}

/// Xoá các trang có index trong `remove` (0-based) khỏi `input`, ghi ra `output`.
pub fn delete_pages(
    pdfium: &Pdfium,
    input: &Path,
    remove: &[u16],
    output: &Path,
    password: Option<&str>,
) -> Result<(), EngineError> {
    let plan: Vec<PagePlanEntry> = identity_plan(pdfium, input, password)?
        .into_iter()
        .filter(|e| match &e.page {
            PageSource::Existing { src_index, .. } => !remove.contains(src_index),
            _ => true,
        })
        .collect();
    if plan.is_empty() {
        return Err(EngineError::Pdfium("không thể xoá hết toàn bộ trang".into()));
    }
    build_document(pdfium, input, &plan, output, password)
}

/// Xoay các trang trong `pages` (0-based, rỗng = tất cả) thêm `delta_deg` độ.
pub fn rotate_pages(
    pdfium: &Pdfium,
    input: &Path,
    pages: &[u16],
    delta_deg: i32,
    output: &Path,
    password: Option<&str>,
) -> Result<(), EngineError> {
    let mut plan = identity_plan(pdfium, input, password)?;
    for (i, entry) in plan.iter_mut().enumerate() {
        if pages.is_empty() || pages.contains(&(i as u16)) {
            entry.rotation_delta += delta_deg;
        }
    }
    build_document(pdfium, input, &plan, output, password)
}

/// Trích các trang `pages` (0-based, thứ tự giữ nguyên như truyền vào) của
/// `input` ra một file PDF mới `output` (không sửa `input`).
pub fn extract_pages(
    pdfium: &Pdfium,
    input: &Path,
    pages: &[u16],
    output: &Path,
    password: Option<&str>,
) -> Result<(), EngineError> {
    if pages.is_empty() {
        return Err(EngineError::Pdfium("phải chọn ít nhất 1 trang để trích".into()));
    }
    let plan: Vec<PagePlanEntry> = pages.iter().copied().map(PagePlanEntry::existing).collect();
    build_document(pdfium, input, &plan, output, password)
}

/// Trộn nhiều file PDF thành một, theo đúng thứ tự `files` truyền vào (mỗi
/// file lấy toàn bộ trang theo thứ tự gốc). File đầu tiên không cần tồn tại
/// làm "main_input" — chỉ dùng làm tài liệu mở PDFium gốc, không lấy trang từ nó
/// trừ khi nó cũng nằm trong `files`.
pub fn merge_files(pdfium: &Pdfium, files: &[PathBuf], output: &Path) -> Result<(), EngineError> {
    if files.is_empty() {
        return Err(EngineError::Pdfium("phải có ít nhất 1 file để trộn".into()));
    }
    let mut plan = Vec::new();
    for f in files {
        let count = crate::render::page_count(pdfium, f, None)?;
        for i in 0..count {
            plan.push(PagePlanEntry::from_file(f.clone(), i));
        }
    }
    // main_input chỉ cần là 1 đường dẫn hợp lệ (mọi khe đều có `source` riêng).
    build_document(pdfium, &files[0], &plan, output, None)
}

/// Tách `input` thành nhiều file, mỗi file tối đa `pages_per_file` trang liên
/// tiếp. Trả về danh sách đường dẫn đã ghi.
pub fn split_by_page_count(
    pdfium: &Pdfium,
    input: &Path,
    pages_per_file: u16,
    out_dir: &Path,
    base_name: &str,
    password: Option<&str>,
) -> Result<Vec<PathBuf>, EngineError> {
    if pages_per_file == 0 {
        return Err(EngineError::Pdfium("pages_per_file phải > 0".into()));
    }
    // Cùng lõi build_document → mỗi phần giữ bookmark/form/named dest của
    // các trang thuộc phần đó (tệp nguồn lopdf được cache, không đọc lại N lần).
    let count = crate::render::page_count(pdfium, input, password)?;
    let mut outputs = Vec::new();
    let mut start = 0u16;
    let mut part = 1u32;
    while start < count {
        // saturating: `start + pages_per_file` tràn u16 khi tài liệu > 32768
        // trang và mỗi tệp cũng > 32768 trang (tràn số = panic ở bản debug).
        let end = start.saturating_add(pages_per_file).min(count);
        let plan: Vec<PagePlanEntry> = (start..end).map(PagePlanEntry::existing).collect();
        let out = out_dir.join(format!("{base_name}_part{part}.pdf"));
        build_document(pdfium, input, &plan, &out, password)?;
        outputs.push(out);
        start = end;
        part += 1;
    }
    Ok(outputs)
}
