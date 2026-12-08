//! Hunt3: create — text → PDF với dữ liệu lạ; ảnh PNG kiểu màu lạ → PDF.

use std::path::{Path, PathBuf};

use ff_engine::{ImagePdfOptions, TextPdfOptions};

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
fn qpdf_check(p: &Path) -> String {
    let q = std::env::var("FOFREEXIT_QPDF_PATH").unwrap_or_else(|_| "qpdf".into());
    let o = std::process::Command::new(q).arg("--check").arg(p).output().unwrap();
    format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr))
}

#[test]
fn text_to_pdf_odd_input() {
    let pdf = pdfium();
    let long_word = "x".repeat(200_000);
    let text = format!(
        "Dòng một: Việt Nam\r\n\tthụt đầu dòng bằng tab\r\n\u{0}\u{7}\u{1b}ctrl chars\u{c}Trang hai sau form feed\r\n{long_word}\r\nemoji 😀👍🏽 và العربية עברית mixed\r\n\r\n\r\n   \r\nCuối",
    );
    let src = tmp("h3_txt_src.txt");
    std::fs::write(&src, text.as_bytes()).unwrap();
    let out = tmp("h3_txt_out.pdf");
    let t0 = std::time::Instant::now();
    let n = ff_engine::text_to_pdf(&src, &TextPdfOptions::default(), &out).unwrap();
    eprintln!("text_to_pdf {n} pages in {:?}", t0.elapsed());
    assert!(n >= 2);
    // Trước khi đo tăng dần bề rộng: ~50 s (debug) cho 1 token 200k ký tự.
    assert!(t0.elapsed() < std::time::Duration::from_secs(30), "text_to_pdf quá chậm: {:?}", t0.elapsed());
    let chk = qpdf_check(&out);
    assert!(chk.contains("No syntax or stream encoding errors"), "{chk}");
    let t = ff_engine::extract_text(&pdf, &out, 0, None).unwrap();
    assert!(t.contains("Dòng một: Việt Nam"), "{t:?}");
    assert!(t.contains("thụt đầu dòng bằng tab"), "{t:?}");
    assert!(t.contains("ctrl chars"), "{t:?}");
    // trang 2 phải có chữ sau form feed (có thể muộn hơn nếu dòng dài chiếm trang)
    let mut all = String::new();
    for p in 0..n as u16 {
        all.push_str(&ff_engine::extract_text(&pdf, &out, p, None).unwrap());
    }
    assert!(all.contains("Trang hai sau form feed"), "mất chữ sau form feed");
    assert!(all.contains("Cuối"), "mất dòng cuối");
    assert!(all.matches('x').count() >= 190_000, "mất chữ trong dòng dài: {}", all.matches('x').count());
}

/// PNG nhiều kiểu màu → PDF: nền trong suốt phải ra TRẮNG (không đen), 16-bit/xám giữ màu.
#[test]
fn images_with_alpha_and_16bit_render_correctly() {
    use image::{DynamicImage, ImageBuffer, Luma, LumaA, Rgba};
    let pdf = pdfium();
    let dir = std::env::temp_dir();
    // 1) RGBA8: nửa trái đỏ đục, nửa phải trong suốt (RGB = đen)
    let rgba = DynamicImage::ImageRgba8(ImageBuffer::from_fn(40, 20, |x, _| if x < 20 { Rgba([255, 0, 0, 255]) } else { Rgba([0, 0, 0, 0]) }));
    // 2) LumaA8: nửa trái xám 100 đục, nửa phải trong suốt
    let lumaa = DynamicImage::ImageLumaA8(ImageBuffer::from_fn(40, 20, |x, _| if x < 20 { LumaA([100, 255]) } else { LumaA([0, 0]) }));
    // 3) Luma16: nửa trái 0x8000 (xám 128), phải 0xFFFF
    let l16 = DynamicImage::ImageLuma16(ImageBuffer::from_fn(40, 20, |x, _| if x < 20 { Luma([0x8000u16]) } else { Luma([0xFFFFu16]) }));
    // 4) Rgba16 đỏ nửa trong suốt
    let rgba16 = DynamicImage::ImageRgba16(ImageBuffer::from_fn(40, 20, |x, _| if x < 20 { image::Rgba([0xFFFFu16, 0, 0, 0xFFFF]) } else { image::Rgba([0u16, 0, 0, 0]) }));
    let cases: Vec<(&str, DynamicImage, [u8; 3], [u8; 3])> = vec![
        ("rgba8", rgba, [255, 0, 0], [255, 255, 255]),
        ("lumaa8", lumaa, [100, 100, 100], [255, 255, 255]),
        ("luma16", l16, [128, 128, 128], [255, 255, 255]),
        ("rgba16", rgba16, [255, 0, 0], [255, 255, 255]),
    ];
    let mut bad = vec![];
    for (name, img, left, right) in cases {
        let p = dir.join(format!("h3_img_{name}.png"));
        img.save(&p).unwrap();
        let out = tmp(&format!("h3_img_{name}.pdf"));
        ff_engine::images_to_pdf(&[p], &ImagePdfOptions::default(), &out).unwrap();
        let r = ff_engine::render::render_page(&pdf, &out, 0, 200, None).unwrap().image.to_rgb8();
        let (w, h) = r.dimensions();
        let lp = r.get_pixel(w / 4, h / 2).0;
        let rp = r.get_pixel(3 * w / 4, h / 2).0;
        let close = |a: [u8; 3], b: [u8; 3]| (0..3).all(|i| (a[i] as i16 - b[i] as i16).abs() < 30);
        if !close(lp, left) || !close(rp, right) {
            bad.push(format!("{name}: trái={lp:?} (mong {left:?}), phải={rp:?} (mong {right:?})"));
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}
