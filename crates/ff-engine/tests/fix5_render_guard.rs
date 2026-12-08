//! Lớp bảo vệ tổng số pixel của `render_page_png`: yêu cầu vô lý (30000 px bề rộng
//! trên trang A4 ≈ 1,2 tỉ pixel ≈ 4,6 GB) phải trả lỗi NGAY, không cấp bộ nhớ;
//! cỡ bình thường và cỡ lớn-nhưng-hợp-lý (A3 ở 600 DPI) vẫn render được.

use std::path::PathBuf;

fn pdfium() -> pdfium_render::prelude::Pdfium {
    if std::env::var("FOFREEXIT_PDFIUM_PATH").is_err() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..").join("..").canonicalize().expect("gốc workspace");
        std::env::set_var("FOFREEXIT_PDFIUM_PATH", root);
    }
    ff_engine::bind_pdfium().expect("nạp PDFium (chạy scripts/fetch-pdfium.ps1?)")
}

fn sample() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..").join("..").join("corpus").join("sample-multipage.pdf")
}

fn out() -> PathBuf {
    std::env::temp_dir().join(format!("ff_fix5_render_{}.png", std::process::id()))
}

#[test]
fn absurd_render_size_is_rejected_fast_without_allocating() {
    let pdfium = pdfium();
    let t = std::time::Instant::now();
    let err = ff_engine::render_page_png(&pdfium, &sample(), 0, &out(), 30_000, None).err().expect("phải báo lỗi");
    assert!(t.elapsed().as_secs() < 5, "mất {:?} — nghi đã cấp bitmap", t.elapsed());
    let m = err.to_string();
    assert!(m.contains("quá lớn"), "thông báo không rõ nghĩa: {m}");
}

#[test]
fn normal_and_big_but_sane_sizes_still_render() {
    let pdfium = pdfium();
    assert!(ff_engine::render_page_png(&pdfium, &sample(), 0, &out(), 800, None).is_ok());
    // 4000 px bề rộng ≈ khổ A3 ở ~340 DPI: vẫn phải qua (≪ 200 triệu pixel).
    assert!(ff_engine::render_page_png(&pdfium, &sample(), 0, &out(), 4000, None).is_ok());
}
