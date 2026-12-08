//! Hunt3: lớp chữ OCR phải nằm đúng chỗ trên trang xoay / CropBox lệch gốc. Dùng "tesseract giả"
//! (script .bat ghi TSV cố định) nên chạy được cả khi máy không cài Tesseract.

use std::path::{Path, PathBuf};

use ff_engine::OcrOptions;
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

fn build_blank(path: &Path, rotate: i64) {
    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    // vẽ 1 ô xám để trang không rỗng
    let c = doc.add_object(Stream::new(dictionary! {}, b"0.9 g 150 250 100 100 re f\n".to_vec()));
    let mut page = dictionary! {
        "Type" => "Page", "Parent" => pages_id, "MediaBox" => arr(MEDIA), "CropBox" => arr(CROP), "Contents" => c,
        "Resources" => dictionary! {},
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

/// hiển thị (gốc dưới-trái) → user-space
fn to_user(rotate: i64, x: f32, y: f32) -> (f32, f32) {
    let (w, h) = (CROP[2] - CROP[0], CROP[3] - CROP[1]);
    let (u, v) = match rotate {
        0 => (x, y),
        90 => (w - y, x),
        180 => (w - x, h - y),
        270 => (y, h - x),
        _ => unreachable!(),
    };
    (CROP[0] + u, CROP[1] + v)
}

#[test]
#[cfg(windows)]
fn ocr_text_layer_lands_on_word_on_rotated_cropped_pages() {
    let fake = tmp("h3_fake_tesseract.bat");
    std::fs::write(
        &fake,
        "@echo off\r\nset OUT=%~2.tsv\r\n> \"%OUT%\" echo level\tpage_num\tblock_num\tpar_num\tline_num\tword_num\tleft\ttop\twidth\theight\tconf\ttext\r\n>> \"%OUT%\" echo 5\t1\t1\t1\t1\t1\t300\t200\t600\t100\t95\tHELLO\r\n",
    )
    .unwrap();
    std::env::set_var("FOFREEXIT_TESSERACT_PATH", &fake);
    let pdf = pdfium();
    let mut bad = vec![];
    for rot in [0i64, 90, 180, 270] {
        let src = tmp("h3_ocr_src.pdf");
        build_blank(&src, rot);
        let out = tmp("h3_ocr_out.pdf");
        let rep = ff_engine::ocr_document(&pdf, &src, &OcrOptions { lang: "eng".into(), ..Default::default() }, &out, None).unwrap();
        assert_eq!(rep.words, 1, "fake tesseract phải ra 1 từ");
        let dims = ff_engine::page_dims(&pdf, &out, None).unwrap();
        let (dw, dh) = (dims[0].width_pt, dims[0].height_pt);
        // Từ ở px (300..900, 200..300) @300dpi → hộp hiển thị (pt), rồi → user-space.
        let s = dw / (dw / 72.0 * 300.0).round();
        let (l, r, t, b) = (300.0 * s, 900.0 * s, dh - 200.0 * s, dh - 300.0 * s);
        let (x0, y0) = to_user(rot, l, b);
        let (x1, y1) = to_user(rot, r, t);
        let (rl, rr, rb, rt) = (x0.min(x1), x0.max(x1), y0.min(y1), y0.max(y1));
        let boxes = ff_engine::page_char_boxes(&pdf, &out, 0, None).unwrap();
        let hello: Vec<_> = boxes.iter().filter(|c| "HELO".contains(c.ch.as_str())).collect();
        if hello.is_empty() {
            bad.push(format!("rot {rot}: không thấy chữ OCR"));
            continue;
        }
        let ux = hello.iter().map(|c| (c.left + c.right) / 2.0).sum::<f32>() / hello.len() as f32;
        let uy = hello.iter().map(|c| (c.bottom + c.top) / 2.0).sum::<f32>() / hello.len() as f32;
        // tâm chữ phải nằm trong hộp từ (nới 8pt); nếu quay sai hướng, tâm chữ nằm ngoài hộp dọc/ngang.
        if ux < rl - 8.0 || ux > rr + 8.0 || uy < rb - 8.0 || uy > rt + 8.0 {
            bad.push(format!("rot {rot}: chữ OCR tâm user=({ux:.0},{uy:.0}) ngoài hộp từ ({rl:.0},{rb:.0})-({rr:.0},{rt:.0})"));
        }
        // hướng chữ: trải dài theo trục DÀI của hộp từ
        let (bw, bh) = (hello.iter().map(|c| c.right).fold(f32::MIN, f32::max) - hello.iter().map(|c| c.left).fold(f32::MAX, f32::min),
                        hello.iter().map(|c| c.top).fold(f32::MIN, f32::max) - hello.iter().map(|c| c.bottom).fold(f32::MAX, f32::min));
        if (bw > bh) != ((rr - rl) > (rt - rb)) {
            bad.push(format!("rot {rot}: chữ OCR không xoay theo trang ({bw:.0}x{bh:.0})"));
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}
