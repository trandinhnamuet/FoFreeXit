//! Fix 5b — `EditOp::AddImageDisplay`: ảnh thêm ở chế độ Sửa nội dung trên trang
//! /Rotate 90/180/270 (và CropBox lệch gốc) phải hiện THẲNG ĐỨNG ở màn hình,
//! đúng chỗ đã bấm. Kiểm bằng render điểm ảnh: ảnh 4 góc màu khác nhau.

use std::path::{Path, PathBuf};

use ff_engine::EditOp;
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
    let dir = std::env::temp_dir().join("ff_fix5b_edit_image");
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join(name);
    let _ = std::fs::remove_file(&p);
    p
}

fn blank_pdf(path: &Path, media: [i64; 4], crop: Option<[i64; 4]>, rotate: i64) {
    let mut doc = Document::with_version("1.5");
    let pages_id = doc.new_object_id();
    let content = doc.add_object(Stream::new(dictionary! {}, b"q Q".to_vec()));
    let mut page = dictionary! {
        "Type" => "Page", "Parent" => pages_id,
        "MediaBox" => media.iter().map(|v| Object::Integer(*v)).collect::<Vec<_>>(),
        "Contents" => content,
    };
    if let Some(c) = crop {
        page.set("CropBox", c.iter().map(|v| Object::Integer(*v)).collect::<Vec<_>>());
    }
    if rotate != 0 {
        page.set("Rotate", rotate);
    }
    let page_id = doc.add_object(page);
    doc.objects.insert(pages_id, Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => vec![page_id.into()], "Count" => 1 }));
    let cat = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", cat);
    doc.save(path).expect("lưu fixture");
}

/// Ảnh 40×20: TL đỏ, TR xanh lá, BL xanh dương, BR vàng.
fn quad_png(path: &Path) {
    let mut im = image::RgbaImage::new(40, 20);
    for (x, y, p) in im.enumerate_pixels_mut() {
        *p = match (x < 20, y < 10) {
            (true, true) => image::Rgba([255, 0, 0, 255]),
            (false, true) => image::Rgba([0, 255, 0, 255]),
            (true, false) => image::Rgba([0, 0, 255, 255]),
            (false, false) => image::Rgba([255, 255, 0, 255]),
        };
    }
    im.save(path).unwrap();
}

/// hiển thị (y lên, gốc dưới-trái của trang đã xoay & cắt CropBox) → user space.
fn to_user(rot: i64, l: f32, b: f32, bw: f32, bh: f32, xd: f32, yd: f32) -> (f32, f32) {
    match rot {
        90 => (l + bw - yd, b + xd),
        180 => (l + bw - xd, b + bh - yd),
        270 => (l + yd, b + bh - xd),
        _ => (l + xd, b + yd),
    }
}

fn near(p: [u8; 3], want: [u8; 3]) -> bool {
    p.iter().zip(want.iter()).all(|(a, b)| (*a as i32 - *b as i32).abs() < 40)
}

fn check(rot: i64, crop: Option<[i64; 4]>, name: &str) {
    let pdf = pdfium();
    let media = [0, 0, 400, 300];
    let input = tmp(&format!("{name}_in.pdf"));
    let out = tmp(&format!("{name}_out.pdf"));
    let png = tmp(&format!("{name}.png"));
    blank_pdf(&input, media, crop, rot);
    quad_png(&png);
    let cb = crop.unwrap_or(media);
    let (l, b) = (cb[0] as f32, cb[1] as f32);
    let (bw, bh) = ((cb[2] - cb[0]) as f32, (cb[3] - cb[1]) as f32);
    let (dw, dh) = if rot == 90 || rot == 270 { (bh, bw) } else { (bw, bh) };

    // Bấm tại góc TRÊN-TRÁI hiển thị (px=80, py=50 tính từ mép trên của ảnh render).
    let (px, py, w, h) = (80.0_f32, 50.0_f32, 120.0_f32, 60.0_f32);
    let (ux, uy) = to_user(rot, l, b, bw, bh, px, dh - py);
    ff_engine::apply_edits(
        &pdf, &input, 0,
        &[EditOp::AddImageDisplay { x: ux, y: uy, width_pt: w, height_pt: h, image_path: png.to_string_lossy().into_owned() }],
        &out, None,
    )
    .expect("add image");

    let img = ff_engine::render::render_page(&pdf, &out, 0, dw as u32, None).expect("render").image.to_rgb8();
    assert_eq!((img.width(), img.height()), (dw as u32, dh as u32), "{name}: kích thước render");
    let at = |x: f32, y: f32| img.get_pixel(x as u32, y as u32).0;
    // 4 góc phần tư của ảnh trên màn hình: TL đỏ, TR xanh lá, BL xanh dương, BR vàng.
    assert!(near(at(px + w * 0.25, py + h * 0.25), [255, 0, 0]), "{name}: TL {:?}", at(px + w * 0.25, py + h * 0.25));
    assert!(near(at(px + w * 0.75, py + h * 0.25), [0, 255, 0]), "{name}: TR {:?}", at(px + w * 0.75, py + h * 0.25));
    assert!(near(at(px + w * 0.25, py + h * 0.75), [0, 0, 255]), "{name}: BL {:?}", at(px + w * 0.25, py + h * 0.75));
    assert!(near(at(px + w * 0.75, py + h * 0.75), [255, 255, 0]), "{name}: BR {:?}", at(px + w * 0.75, py + h * 0.75));
    // Ngoài khung 120×60 phải còn trắng (ảnh không bị lệch/dọc).
    for (x, y) in [(px - 6.0, py + h * 0.5), (px + w + 6.0, py + h * 0.5), (px + w * 0.5, py - 6.0), (px + w * 0.5, py + h + 6.0)] {
        assert!(near(at(x, y), [255, 255, 255]), "{name}: ({x},{y}) lẽ ra trắng, thấy {:?}", at(x, y));
    }
}

#[test]
fn image_upright_rot0() {
    check(0, None, "r0");
}
#[test]
fn image_upright_rot90() {
    check(90, None, "r90");
}
#[test]
fn image_upright_rot180() {
    check(180, None, "r180");
}
#[test]
fn image_upright_rot270() {
    check(270, None, "r270");
}
#[test]
fn image_upright_rot0_cropbox_offset() {
    check(0, Some([50, 40, 350, 260]), "r0c");
}
#[test]
fn image_upright_rot90_cropbox_offset() {
    check(90, Some([50, 40, 350, 260]), "r90c");
}
#[test]
fn image_upright_rot180_cropbox_offset() {
    check(180, Some([50, 40, 350, 260]), "r180c");
}
#[test]
fn image_upright_rot270_cropbox_offset() {
    check(270, Some([50, 40, 350, 260]), "r270c");
}

/// `AddImage` giữ nguyên nghĩa cũ (khung ở user space, điểm ảnh vẽ nguyên): Điền &
/// Ký xoay sẵn ảnh rồi dùng op này, đổi nghĩa sẽ xoay đúp.
#[test]
fn plain_add_image_is_still_raw_user_space() {
    let pdf = pdfium();
    let input = tmp("raw_in.pdf");
    let out = tmp("raw_out.pdf");
    let png = tmp("raw.png");
    blank_pdf(&input, [0, 0, 400, 300], None, 90);
    quad_png(&png);
    ff_engine::apply_edits(
        &pdf, &input, 0,
        &[EditOp::AddImage { x: 100.0, y: 100.0, width_pt: 80.0, height_pt: 40.0, image_path: png.to_string_lossy().into_owned() }],
        &out, None,
    )
    .unwrap();
    let objs = ff_engine::list_objects(&pdf, &out, 0, None).unwrap();
    let im = objs.iter().find(|o| o.kind == ff_engine::ObjectKind::Image).expect("ảnh");
    assert!((im.rect.right - im.rect.left - 80.0).abs() < 1.0 && (im.rect.top - im.rect.bottom - 40.0).abs() < 1.0, "{:?}", im.rect);
}
