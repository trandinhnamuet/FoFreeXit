//! Fix 5b — danh sách object bị chặn ở 4000 mục (`FORM_WALK_MAX_ENTRIES`): object
//! vượt trần không được liệt kê nhưng KHÔNG được mất khi lưu, và UI phải biết để
//! báo (`edit::objects_truncated`).

use std::path::{Path, PathBuf};

use ff_engine::EditOp;
use pdfium_render::prelude::*;
use lopdf::{dictionary, Document, Object, Stream};

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..").join("..").canonicalize().expect("workspace root")
}

fn pdfium() -> pdfium_render::prelude::Pdfium {
    if std::env::var("FOFREEXIT_PDFIUM_PATH").is_err() {
        std::env::set_var("FOFREEXIT_PDFIUM_PATH", workspace_root());
    }
    ff_engine::bind_pdfium().expect("nạp PDFium")
}

fn tmp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join("ff_fix5b_edit_cap");
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join(name);
    let _ = std::fs::remove_file(&p);
    p
}

/// Trang chứa `n` hình chữ nhật 1×1 (mỗi cái 1 path object).
fn rects_pdf(path: &Path, n: usize) {
    let mut c = String::new();
    for i in 0..n {
        c.push_str(&format!("{} {} 1 1 re f\n", (i % 90) * 4, (i / 90) * 4));
    }
    let mut doc = Document::with_version("1.5");
    let pages_id = doc.new_object_id();
    let c1 = doc.add_object(Stream::new(dictionary! {}, c.into_bytes()));
    let p1 = doc.add_object(dictionary! {
        "Type" => "Page", "Parent" => pages_id, "MediaBox" => vec![0.into(), 0.into(), 400.into(), 400.into()],
        "Contents" => c1,
    });
    doc.objects.insert(pages_id, Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => vec![p1.into()], "Count" => 1 }));
    let cat = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", cat);
    doc.save(path).expect("lưu fixture");
}

fn page_object_count(pdf: &pdfium_render::prelude::Pdfium, p: &Path) -> usize {
    let doc = pdf.load_pdf_from_file(p, None).unwrap();
    let n = doc.pages().get(0).unwrap().objects().len();
    n
}

#[test]
fn truncation_is_reported_and_unlisted_objects_survive_a_save() {
    let pdf = pdfium();
    let big = tmp("big.pdf");
    let small = tmp("small.pdf");
    rects_pdf(&big, 4100);
    rects_pdf(&small, 50);

    let listed = ff_engine::list_objects(&pdf, &big, 0, None).unwrap();
    assert_eq!(listed.len(), 4000, "trần liệt kê");
    assert!(ff_engine::edit::objects_truncated(&pdf, &big, 0, None).unwrap(), "trang 4100 object phải báo bị cắt");
    assert!(!ff_engine::edit::objects_truncated(&pdf, &small, 0, None).unwrap(), "trang nhỏ không bị cắt");
    assert_eq!(ff_engine::list_objects(&pdf, &small, 0, None).unwrap().len(), 50);

    // Sửa một object trong phần liệt kê: phần KHÔNG liệt kê vẫn còn nguyên khi lưu.
    let out = tmp("big_out.pdf");
    ff_engine::apply_edits(&pdf, &big, 0, &[EditOp::Transform { index: 0, dx: 5.0, dy: 5.0, sx: 1.0, sy: 1.0 }], &out, None).unwrap();
    assert_eq!(page_object_count(&pdf, &out), 4100, "object vượt trần không được mất khi lưu");
}
