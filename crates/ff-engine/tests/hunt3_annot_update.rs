//! Hunt3: sửa annotation có sẵn (đổi màu/dời) — nội dung dưới Highlight không được bị che.

use std::path::{Path, PathBuf};

use ff_engine::{AnnotKind, AnnotMeta, AnnotRef, AnnotSaveRequest, AnnotSpec, AnnotUpdate, Rect};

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

/// Số pixel "tối" (chữ đen) trong hộp user-space (1px/pt, trang 612x792).
fn dark_px(pdf: &pdfium_render::prelude::Pdfium, p: &Path, r: Rect) -> usize {
    let img = ff_engine::render::render_page(pdf, p, 0, 612, None).unwrap().image.to_rgba8();
    let mut n = 0;
    for y in (792.0 - r.top) as u32..(792.0 - r.bottom) as u32 {
        for x in r.left as u32..r.right as u32 {
            let q = img.get_pixel(x, y).0;
            if q[0] < 90 && q[1] < 90 && q[2] < 90 {
                n += 1;
            }
        }
    }
    n
}

#[test]
fn highlight_update_color_keeps_text_visible() {
    let pdf = pdfium();
    let src = workspace_root().join("corpus").join("sample-multipage.pdf");
    // tìm vị trí chữ tiêu đề
    let boxes = ff_engine::page_char_boxes(&pdf, &src, 0, None).unwrap();
    let l = boxes.iter().map(|b| b.left).fold(f32::MAX, f32::min);
    let r = boxes.iter().map(|b| b.right).fold(f32::MIN, f32::max).min(l + 150.0);
    let first = &boxes[0];
    let area = Rect { left: l, bottom: first.bottom - 1.0, right: r, top: first.top + 1.0 };
    let before = dark_px(&pdf, &src, area);
    assert!(before > 30, "fixture phải có chữ đen trong vùng: {before}");

    let a = tmp("h3_hl_a.pdf");
    let spec = AnnotSpec::markup(AnnotKind::Highlight, 0, area, [255, 255, 0, 255]);
    ff_engine::save_annotations(&pdf, &src, &a, &AnnotSaveRequest { specs: vec![spec], ..Default::default() }).unwrap();
    let after_create = dark_px(&pdf, &a, area);
    assert!(after_create * 10 >= before * 7, "tạo highlight đã che chữ: {after_create} vs {before}");

    let b = tmp("h3_hl_b.pdf");
    let list = ff_engine::list_annotations_detailed(&pdf, &a).unwrap();
    let idx = list.iter().find(|d| d.subtype == "Highlight").unwrap().annot_index;
    let mut u = AnnotUpdate::new(AnnotRef { page_index: 0, annot_index: idx, nm: None });
    u.color = Some([0, 255, 0]);
    ff_engine::update_annotations(&pdf, &a, &b, &[u], &AnnotMeta::default()).unwrap();
    let after_update = dark_px(&pdf, &b, area);
    assert!(after_update * 10 >= before * 7, "đổi màu highlight làm che chữ: {after_update} vs {before}");
}
