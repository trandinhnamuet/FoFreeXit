//! Hồi quy cho `extract_text` (vòng sửa 2).
//!
//! `all_page_text` từng gọi `PdfPageText::inside_rect` (tức
//! `FPDFText_GetBoundedText`). Hàm đó BỎ HẲN các ký tự ngắt dòng mà PDFium
//! sinh ra giữa hai text object rồi chỉ chèn lại ngắt dòng khi baseline y
//! đổi. Đổi text object GIỮA DÒNG (chỉ số dưới/trên, đổi cỡ chữ) thì baseline
//! gần như không đổi → không ngắt mà cũng không có dấu cách: hai chữ DÍNH
//! LIỀN. PDF đời thực: `perelman.pdf` trang 7 ra `biis a one-form` thay vì
//! `bi is a one-form`.
//!
//! Nay `all_page_text` ghép từ danh sách ký tự THÔ và tự quyết định mỗi dấu
//! ngắt bằng hình học, nên phải đúng cả hai chiều:
//!   1. hở ngang thật sự → một dấu cách (test `subscript_run_does_not_glue`),
//!   2. hai mảnh CÙNG MỘT TỪ sát nhau → không được chèn gì
//!      (test `word_split_across_text_objects_stays_one_word`),
//!   3. xuống dòng thật → vẫn xuống dòng (test `real_line_break_is_kept`).

use std::path::{Path, PathBuf};

use lopdf::{dictionary, Document as LoDoc, Object, Stream};

fn pdfium() -> pdfium_render::prelude::Pdfium {
    if std::env::var("FOFREEXIT_PDFIUM_PATH").is_err() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .canonicalize()
            .expect("gốc workspace");
        std::env::set_var("FOFREEXIT_PDFIUM_PATH", root);
    }
    ff_engine::bind_pdfium().expect("nạp PDFium")
}

fn tmp_dir() -> PathBuf {
    let d = std::env::temp_dir().join(format!("ff_r2_text_{}", std::process::id()));
    std::fs::create_dir_all(&d).expect("tạo thư mục tạm");
    d
}

/// PDF 1 trang với content stream cho sẵn (font Helvetica tên /F1, /F2 nhỏ hơn).
fn build_pdf(path: &Path, body: &[u8]) {
    let mut doc = LoDoc::with_version("1.5");
    let helv = doc.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica",
    });
    let contents = doc.add_object(Stream::new(dictionary! {}, body.to_vec()));
    let pages_id = doc.new_object_id();
    let page_id = doc.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => pages_id,
        "Contents" => contents,
        "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
        "Resources" => dictionary! { "Font" => dictionary! { "F1" => helv, "F2" => helv } },
    });
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => vec![page_id.into()], "Count" => 1 }),
    );
    let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", catalog);
    doc.save(path).expect("ghi PDF");
}

fn text_of(body: &[u8], name: &str) -> String {
    let p = tmp_dir().join(name);
    build_pdf(&p, body);
    ff_engine::extract_text(&pdfium(), &p, 0, None).expect("extract_text")
}

/// `b` + chỉ số dưới `i` + `is a one-form`, mỗi mảnh là một text object riêng
/// (đúng như bộ sinh TeX làm). Cả dòng nằm trên MỘT dòng thị giác và giữa chỉ
/// số dưới với từ sau có hở ~0,34 em → phải ra `bi is a one-form`.
///
/// TRƯỚC khi sửa, PDFium sinh dấu ngắt CR/LF ở đó và `inside_rect` giữ nguyên
/// nó → `bi\r\nis a one-form`: một câu bị xé làm hai dòng giữa chừng. (Trên
/// `perelman.pdf` trang 7, cùng chỗ này `inside_rect` lại BỎ dấu ngắt và cho
/// `biis a one-form` — hai mặt của cùng một lỗi: để PDFium tự đoán.)
#[test]
fn subscript_run_does_not_break_line_or_glue_words() {
    let body = b"BT /F1 12 Tf 72 700 Td (b) Tj ET\n\
                 BT /F2 8 Tf 79 698 Td (i) Tj ET\n\
                 BT /F1 12 Tf 84.9 700 Td (is a one-form) Tj ET\n";
    let t = text_of(body, "subscript.pdf");
    assert!(
        !t.contains("biis"),
        "chữ bị dính liền (lỗi cũ của inside_rect), text = {t:?}"
    );
    assert!(
        t.contains("bi is a one-form"),
        "chỉ số dưới và từ sau phải cùng một dòng, cách nhau đúng 1 dấu cách, text = {t:?}"
    );
}

/// Cùng một TỪ bị bộ sinh cắt làm hai text object sát nhau (mẫu IRS
/// `i1040gi.pdf`: `Futu` + `re`). Không được chèn ngắt dòng/dấu cách nào.
#[test]
fn word_split_across_text_objects_stays_one_word() {
    // Helvetica 12pt: "Futu" rộng ~24.7pt → đặt "re" ngay sau, hở ~0.
    let body = b"BT /F1 12 Tf 72 700 Td (Futu) Tj ET\n\
                 BT /F1 12 Tf 96.7 700 Td (re Developments) Tj ET\n";
    let t = text_of(body, "splitword.pdf");
    assert!(
        t.contains("Future Developments"),
        "từ bị xé làm đôi, text = {t:?}"
    );
}

/// Xuống dòng thật (y khác hẳn) vẫn phải là xuống dòng, không bị gộp.
#[test]
fn real_line_break_is_kept() {
    let body = b"BT /F1 12 Tf 72 700 Td (first line) Tj ET\n\
                 BT /F1 12 Tf 72 680 Td (second line) Tj ET\n";
    let t = text_of(body, "twolines.pdf");
    assert!(
        t.contains("first line") && t.contains("second line"),
        "text = {t:?}"
    );
    let one = t.replace("\r\n", "\n");
    assert!(
        one.contains("first line\nsecond line"),
        "hai dòng phải cách nhau bằng xuống dòng, text = {t:?}"
    );
}

/// PDF 1 trang XOAY 90° có một dòng chữ.
fn build_rotated_pdf(name: &str) -> PathBuf {
    let mut doc = LoDoc::with_version("1.5");
    let helv = doc.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica",
    });
    let contents = doc.add_object(Stream::new(
        dictionary! {},
        b"BT /F1 12 Tf 72 700 Td (rotated text here) Tj ET\n".to_vec(),
    ));
    let pages_id = doc.new_object_id();
    let page_id = doc.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => pages_id,
        "Contents" => contents,
        "Rotate" => 90,
        "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
        "Resources" => dictionary! { "Font" => dictionary! { "F1" => helv } },
    });
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => vec![page_id.into()], "Count" => 1 }),
    );
    let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", catalog);
    let p = tmp_dir().join(name);
    doc.save(&p).expect("ghi PDF");
    p
}

/// Trang xoay 90°: `PdfPageText::all()` (hộp `page_size()`) từng mất sạch
/// text — `all_page_text` không phụ thuộc hộp trang nên vẫn phải đọc được.
#[test]
fn rotated_page_still_has_text() {
    let p = build_rotated_pdf("rotated.pdf");
    let t = ff_engine::extract_text(&pdfium(), &p, 0, None).expect("extract_text");
    assert!(t.contains("rotated text here"), "text = {t:?}");
}

/// `export_text_range` (nút "Xuất → .txt" theo phạm vi trang) vẫn dùng
/// `PdfPageText::all()` nên trang xoay 90° xuất ra tệp RỖNG — trong khi
/// `convert::export_text` (xuất cả tài liệu) thì đúng. Nay cả hai dùng chung
/// một bộ ghép chữ.
#[test]
fn export_text_range_keeps_text_of_rotated_page() {
    let p = build_rotated_pdf("rotated_export.pdf");
    let out = tmp_dir().join("rotated_export.txt");
    ff_engine::export_text_range(&pdfium(), &p, &out, &[0], None).expect("export_text_range");
    let t = std::fs::read_to_string(&out).expect("đọc .txt");
    assert!(
        t.contains("rotated text here"),
        "tệp .txt mất chữ của trang xoay, nội dung = {t:?}"
    );
}
