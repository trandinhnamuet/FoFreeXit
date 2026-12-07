//! Hồi quy cho các lỗi phát hiện khi kiểm thử bản portable:
//! 1. corpus/*.pdf có xref hỏng → lopdf (bảng Bookmark) không đọc được.
//! 2. Ghi chú (/Contents) của Highlight/Underline/Strikeout/Square bị mất khi lưu.
//! 3. Xoá metadata / Làm sạch tài liệu: trailer /Size ≠ số object thật + 1
//!    (`qpdf --check` cảnh báo) vì lopdf không hạ `max_id` sau khi xoá object.

use std::path::{Path, PathBuf};

use ff_engine::{AnnotKind, AnnotSpec, Rect, SanitizeOptions};

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .canonicalize()
        .expect("workspace root")
}

fn corpus(name: &str) -> PathBuf {
    workspace_root().join("corpus").join(name)
}

fn pdfium() -> pdfium_render::prelude::Pdfium {
    if std::env::var("FOFREEXIT_PDFIUM_PATH").is_err() {
        std::env::set_var("FOFREEXIT_PDFIUM_PATH", workspace_root());
    }
    ff_engine::bind_pdfium().expect("nạp PDFium")
}

fn tmp(name: &str) -> PathBuf {
    let p = std::env::temp_dir().join(name);
    let _ = std::fs::remove_file(&p);
    p
}

/// Trailer /Size phải bằng số hiệu object lớn nhất + 1 (đúng như qpdf kiểm).
fn assert_trailer_size_consistent(path: &Path) {
    let doc = lopdf::Document::load(path).expect("lopdf đọc file đầu ra");
    let size = doc.trailer.get(b"Size").and_then(|o| o.as_i64()).expect("trailer /Size");
    let max = doc.objects.keys().map(|(id, _)| *id).max().unwrap_or(0) as i64;
    assert_eq!(size, max + 1, "{}: /Size {size} ≠ object lớn nhất {max} + 1", path.display());
}

#[test]
fn corpus_files_have_valid_xref_for_lopdf() {
    for name in ["hello.pdf", "sample-multipage.pdf", "big-1000.pdf"] {
        let raw = std::fs::read(corpus(name)).unwrap();
        assert!(!raw.contains(&b'\r'), "{name}: có CR — git autocrlf đã đổi xuống dòng (xem .gitattributes)");
        lopdf::Document::load(corpus(name)).unwrap_or_else(|e| panic!("{name}: lopdf không đọc được: {e}"));
    }
    // Bảng Bookmark đọc đủ outline của file mẫu.
    let tree = ff_engine::get_outline(&corpus("sample-multipage.pdf")).expect("get_outline");
    let titles: Vec<&str> = tree.iter().map(|b| b.title.as_str()).collect();
    assert_eq!(titles, ["Chapter 1", "Chapter 2", "Chapter 3"]);
    assert_eq!(tree.iter().map(|b| b.page_index).collect::<Vec<_>>(), [Some(0), Some(1), Some(2)]);
}

#[test]
fn markup_contents_survive_save() {
    let pdf = pdfium();
    let input = corpus("sample-multipage.pdf");
    let output = tmp("ff_regress_markup_contents.pdf");

    let mut hl = AnnotSpec::markup(
        AnnotKind::Highlight,
        0,
        Rect { left: 155.0, bottom: 690.0, right: 213.0, top: 706.0 },
        [255, 255, 0, 255],
    );
    hl.contents = Some("Test highlight".into());
    let plain = AnnotSpec::markup(
        AnnotKind::Underline,
        0,
        Rect { left: 72.0, bottom: 660.0, right: 200.0, top: 676.0 },
        [0, 0, 255, 255],
    );
    let mut so = AnnotSpec::markup(
        AnnotKind::Strikeout,
        1,
        Rect { left: 72.0, bottom: 715.0, right: 250.0, top: 735.0 },
        [255, 0, 0, 255],
    );
    so.contents = Some("Ghi chú tiếng Việt".into());
    let mut note = AnnotSpec::markup(
        AnnotKind::Note,
        0,
        Rect { left: 400.0, bottom: 600.0, right: 420.0, top: 620.0 },
        [255, 200, 0, 255],
    );
    note.contents = Some("Sticky".into());

    ff_engine::apply_annotations(&pdf, &input, &output, &[hl, plain, so, note]).expect("apply_annotations");
    let list = ff_engine::list_annotations(&pdf, &output).expect("list_annotations");
    let find = |page: u16, kind: &str| {
        list.iter()
            .find(|a| a.page_index == page && a.kind.contains(kind))
            .unwrap_or_else(|| panic!("thiếu {kind} trang {page}: {list:?}"))
    };
    assert_eq!(find(0, "Highlight").contents.as_deref(), Some("Test highlight"));
    assert_eq!(find(1, "Strikeout").contents.as_deref(), Some("Ghi chú tiếng Việt"));
    assert!(find(0, "Underline").contents.as_deref().unwrap_or("").is_empty());
    assert_eq!(list.iter().filter(|a| a.contents.as_deref() == Some("Sticky")).count(), 1);
    assert_trailer_size_consistent(&output);
}

/// File có /Info là object số LỚN NHẤT — trường hợp làm lệch /Size khi xoá.
fn fixture_with_info(out: &Path) {
    let mut doc = lopdf::Document::load(corpus("sample-multipage.pdf")).unwrap();
    let mut info = lopdf::Dictionary::new();
    info.set("Author", lopdf::Object::string_literal("SECRETAUTHOR"));
    info.set("Producer", lopdf::Object::string_literal("FixtureMaker"));
    let id = doc.add_object(lopdf::Object::Dictionary(info));
    doc.trailer.set("Info", lopdf::Object::Reference(id));
    doc.save(out).unwrap();
}

#[test]
fn strip_metadata_keeps_trailer_size_consistent() {
    let fx = tmp("ff_regress_info.pdf");
    fixture_with_info(&fx);
    let out = tmp("ff_regress_info_stripped.pdf");
    ff_engine::strip_metadata(&fx, &out).expect("strip_metadata");
    assert_trailer_size_consistent(&out);
    let raw = std::fs::read(&out).unwrap();
    assert!(!raw.windows(12).any(|w| w == b"SECRETAUTHOR"), "metadata vẫn còn");

    // File nguồn có xref hỏng cũng xử lý được (chuẩn hoá qua QPDF nếu cần).
    let out2 = tmp("ff_regress_hello_stripped.pdf");
    ff_engine::strip_metadata(&corpus("hello.pdf"), &out2).expect("strip_metadata hello");
    assert_trailer_size_consistent(&out2);
}

#[test]
fn sanitize_keeps_trailer_size_consistent() {
    let fx = tmp("ff_regress_info_sanitize.pdf");
    fixture_with_info(&fx);
    let out = tmp("ff_regress_info_sanitized.pdf");
    ff_engine::sanitize_document(&fx, &out, &SanitizeOptions::all()).expect("sanitize");
    assert_trailer_size_consistent(&out);
}
