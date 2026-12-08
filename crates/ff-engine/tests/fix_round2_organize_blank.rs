//! Hồi quy: khổ trang trắng vô lý trong `build_document` (vòng sửa 2).
//!
//! `create::blank_pdf` đã kẹp khổ trang về [72, 14400] pt (đặc tả PDF giới hạn
//! 14400 pt = 200 inch mỗi cạnh), nhưng `organize::build_document` thì KHÔNG:
//! `PageSource::Blank { width_pt: 1e9, height_pt: 1e9 }` chạy lọt và sinh ra
//! trang vượt xa giới hạn (trình xem khác mở ra sai/không mở được), mà hàm vẫn
//! báo thành công. `organize_materialize` ở UI đi qua đúng hàm này.

use std::path::PathBuf;

use ff_engine::{build_document, PagePlanEntry};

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
    let d = std::env::temp_dir().join(format!("ff_r2_blank_{}", std::process::id()));
    std::fs::create_dir_all(&d).expect("tạo thư mục tạm");
    d
}

/// Tài liệu 1 trang A4 làm `main_input` (build_document cần một tệp nguồn).
fn seed(name: &str) -> PathBuf {
    let p = tmp_dir().join(name);
    ff_engine::blank_pdf(595.0, 842.0, 1, &p).expect("tạo PDF nền");
    p
}

#[test]
fn absurd_blank_size_is_clamped_like_blank_pdf() {
    let pdfium = pdfium();
    let src = seed("seed_big.pdf");
    let out = tmp_dir().join("huge.pdf");
    build_document(
        &pdfium,
        &src,
        &[PagePlanEntry::blank(1.0e9, 1.0e9)],
        &out,
        None,
    )
    .expect("dựng tài liệu");

    let dims = ff_engine::page_dims(&pdfium, &out, None).expect("đọc khổ trang");
    assert_eq!(dims.len(), 1);
    assert!(
        dims[0].width_pt <= 14400.0 && dims[0].height_pt <= 14400.0,
        "khổ trang vượt giới hạn PDF (14400 pt): {} x {}",
        dims[0].width_pt,
        dims[0].height_pt
    );
    // Kẹp, không thu nhỏ tuỳ tiện: phải đúng bằng trần.
    assert!((dims[0].width_pt - 14400.0).abs() < 1.0, "w = {}", dims[0].width_pt);
    assert!((dims[0].height_pt - 14400.0).abs() < 1.0, "h = {}", dims[0].height_pt);
}

#[test]
fn tiny_blank_size_is_clamped_up() {
    let pdfium = pdfium();
    let src = seed("seed_small.pdf");
    let out = tmp_dir().join("tiny.pdf");
    build_document(&pdfium, &src, &[PagePlanEntry::blank(0.0, -5.0)], &out, None)
        .expect("dựng tài liệu");
    let dims = ff_engine::page_dims(&pdfium, &out, None).expect("đọc khổ trang");
    assert!(
        dims[0].width_pt >= 72.0 && dims[0].height_pt >= 72.0,
        "khổ trang nhỏ hơn 1 inch: {} x {}",
        dims[0].width_pt,
        dims[0].height_pt
    );
}

#[test]
fn non_finite_blank_size_is_rejected() {
    let pdfium = pdfium();
    let src = seed("seed_nan.pdf");
    let out = tmp_dir().join("nan.pdf");
    let _ = std::fs::remove_file(&out);
    let err = build_document(
        &pdfium,
        &src,
        &[PagePlanEntry::blank(f32::NAN, 842.0)],
        &out,
        None,
    )
    .expect_err("NaN không có giá trị kẹp nào có nghĩa → phải báo lỗi");
    assert!(
        err.to_string().contains("khổ trang trắng"),
        "thông báo lỗi phải nói rõ lý do, nhận: {err}"
    );
}

/// Khổ bình thường KHÔNG được đụng tới.
#[test]
fn normal_blank_size_is_untouched() {
    let pdfium = pdfium();
    let src = seed("seed_ok.pdf");
    let out = tmp_dir().join("ok.pdf");
    build_document(&pdfium, &src, &[PagePlanEntry::blank(595.0, 842.0)], &out, None)
        .expect("dựng tài liệu");
    let dims = ff_engine::page_dims(&pdfium, &out, None).expect("đọc khổ trang");
    assert!((dims[0].width_pt - 595.0).abs() < 1.0, "w = {}", dims[0].width_pt);
    assert!((dims[0].height_pt - 842.0).abs() < 1.0, "h = {}", dims[0].height_pt);
}
