//! Hunt3: compare trên trang xoay / CropBox lệch gốc — hộp thay đổi phải ở toạ độ HIỂN THỊ
//! (cùng hệ với `old_sizes`/`new_sizes`, gốc dưới-trái), như hộp Graphics & PageInserted.

use std::path::{Path, PathBuf};

use ff_engine::{ChangeKind, CompareMode, CompareOptions};
use lopdf::{dictionary, Document, Object, Stream};

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..").join("..").canonicalize().unwrap()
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
fn arr(a: [f32; 4]) -> Object {
    Object::Array(a.iter().map(|x| Object::Real(*x)).collect())
}

const MEDIA: [f32; 4] = [0.0, 0.0, 600.0, 800.0];
const CROP: [f32; 4] = [100.0, 200.0, 500.0, 700.0];

fn build(path: &Path, rotate: i64, middle: &str) {
    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let font = doc.add_object(dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica" });
    // 4 từ, mỗi từ một dòng riêng, vị trí user-space biết trước. Từ thứ 3 là `middle`.
    let content = format!(
        "BT /F1 14 Tf 150 650 Td (alpha) Tj ET\nBT /F1 14 Tf 150 500 Td (beta) Tj ET\nBT /F1 14 Tf 300 400 Td ({middle}) Tj ET\nBT /F1 14 Tf 150 250 Td (delta) Tj ET\n"
    );
    let c = doc.add_object(Stream::new(dictionary! {}, content.into_bytes()));
    let mut page = dictionary! {
        "Type" => "Page", "Parent" => pages_id, "MediaBox" => arr(MEDIA), "CropBox" => arr(CROP), "Contents" => c,
        "Resources" => dictionary! { "Font" => dictionary! { "F1" => font } },
    };
    if rotate != 0 {
        page.set("Rotate", rotate);
    }
    let p = doc.add_object(page);
    doc.objects.insert(pages_id, Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => vec![p.into()], "Count" => 1 }));
    let cat = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", cat);
    doc.save(path).unwrap();
}

/// user (x,y) → điểm hiển thị, gốc dưới-trái, đơn vị pt.
fn to_display(rotate: i64, x: f32, y: f32) -> (f32, f32) {
    let (w, h) = (CROP[2] - CROP[0], CROP[3] - CROP[1]);
    let (u, v) = (x - CROP[0], y - CROP[1]);
    let (px, py, dh) = match rotate {
        0 => (u, h - v, h),
        90 => (v, u, w),
        180 => (w - u, v, h),
        270 => (h - v, w - u, w),
        _ => unreachable!(),
    };
    (px, dh - py)
}

#[test]
fn text_change_rects_are_in_display_space_on_rotated_cropped_pages() {
    let pdf = pdfium();
    let mut bad = vec![];
    for rot in [0i64, 90, 180, 270] {
        let (old, new) = (tmp("h3_cmp_old.pdf"), tmp("h3_cmp_new.pdf"));
        build(&old, rot, "gamma");
        build(&new, rot, "GAMMAX");
        let mut o = CompareOptions::default();
        o.mode = CompareMode::Both;
        let r = ff_engine::compare_documents(&pdf, &old, &new, &o, &mut |_| true).unwrap();
        let ch: Vec<_> = r.changes.iter().filter(|c| c.kind == ChangeKind::Replaced).collect();
        if ch.len() != 1 {
            bad.push(format!("rot {rot}: {} thay đổi Replaced: {:?}", ch.len(), r.changes));
            continue;
        }
        let (dw, dh) = r.new_sizes[0];
        let rc = ch[0].new_rects[0];
        let (cx, cy) = ((rc.left + rc.right) / 2.0, (rc.bottom + rc.top) / 2.0);
        // Chữ GAMMAX bắt đầu (300,400) rộng ~60pt, cao ~14pt.
        let (ex, ey) = to_display(rot, 330.0, 405.0);
        if (cx - ex).abs() > 30.0 || (cy - ey).abs() > 30.0 || cx < 0.0 || cy < 0.0 || cx > dw || cy > dh {
            bad.push(format!("rot {rot}: tâm hộp ({cx:.0},{cy:.0}) mong đợi ~({ex:.0},{ey:.0}) trang {dw}x{dh}"));
        }
        if r.summary.graphics != 0 {
            bad.push(format!("rot {rot}: có {} thay đổi Graphics thừa (vùng chữ không bị loại khỏi diff ảnh)", r.summary.graphics));
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// Báo cáo so sánh: highlight của chữ đổi phải bao đúng chữ trong user-space (annotation /Rect),
/// kể cả trang xoay + CropBox lệch gốc.
#[test]
fn report_annotation_lands_on_changed_word_on_rotated_cropped_pages() {
    use pdfium_render::prelude::*;
    let pdf = pdfium();
    let mut bad = vec![];
    for rot in [0i64, 90, 180, 270] {
        let (old, new) = (tmp("h3_cmp_old.pdf"), tmp("h3_cmp_new.pdf"));
        build(&old, rot, "gamma");
        build(&new, rot, "GAMMAX");
        let r = ff_engine::compare_documents(&pdf, &old, &new, &CompareOptions::default(), &mut |_| true).unwrap();
        let out = tmp("h3_cmp_report.pdf");
        let info = ff_engine::ReportInfo { old_name: "o.pdf".into(), new_name: "n.pdf".into(), labels: Default::default() };
        ff_engine::export_compare_report(&pdf, &r, &out, &info).unwrap();
        let d = pdf.load_pdf_from_file(&out, None).unwrap();
        // trang 0 = bìa; trang dữ liệu là trang cuối
        let page = d.pages().get(d.pages().len() - 1).unwrap();
        let mut found = false;
        for a in page.annotations().iter() {
            if a.annotation_type() == PdfPageAnnotationType::Highlight {
                let b = a.bounds().unwrap();
                let (cx, cy) = ((b.left().value + b.right().value) / 2.0, (b.bottom().value + b.top().value) / 2.0);
                // GAMMAX vẽ tại user (300,400), rộng ~60, cao ~14
                if (cx - 330.0).abs() < 30.0 && (cy - 405.0).abs() < 20.0 {
                    found = true;
                } else {
                    bad.push(format!("rot {rot}: highlight tâm ({cx:.0},{cy:.0}) mong đợi ~(330,405)"));
                }
            }
        }
        if !found {
            bad.push(format!("rot {rot}: không có highlight đúng chỗ"));
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}
