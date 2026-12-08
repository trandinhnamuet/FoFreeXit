//! Hồi quy: redact theo VÙNG trên trang vẽ chữ bằng font Type3 (vòng sửa 2).
//!
//! `redact_areas_styled` kết thúc bằng `page.regenerate_content()`. Bộ sinh
//! content stream của PDFium KHÔNG ghi lại nổi lệnh vẽ chữ Type3 (bỏ dở sau
//! `BT … Tm`), nên bôi đen một dòng trên trang như vậy sẽ XOÁ SẠCH chữ Type3
//! của CẢ TRANG — kể cả phần người dùng muốn giữ — mà hàm vẫn trả `Ok` và báo
//! "đã redact n object". `apply_edits` đã chặn đúng lỗ hổng này từ vòng trước;
//! redact thì chưa, dù ở đây mất dữ liệu ngay trong thao tác bảo mật.
//!
//! Chrome/Edge "In ra PDF" xuất chữ Trung–Nhật–Hàn bằng font Type3 nên lớp tài
//! liệu này rất phổ biến. Lối thoát cho người dùng: bôi đen NGUYÊN TRANG (xoá
//! mọi object rồi phủ khối màu) — chế độ đó không bị chặn.

use std::path::{Path, PathBuf};

use ff_engine::{redact_areas, redact_areas_styled, Rect, RedactStyle};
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
    let d = std::env::temp_dir().join(format!("ff_r2_redact_{}", std::process::id()));
    std::fs::create_dir_all(&d).expect("tạo thư mục tạm");
    d
}

/// PDF 1 trang: chữ Type3 ở trên, chữ Helvetica thường ở dưới.
fn build_type3_pdf(path: &Path) {
    let mut doc = LoDoc::with_version("1.5");
    let proc_id = doc.add_object(Stream::new(
        dictionary! {},
        b"1000 0 0 0 1000 1000 d1 0 0 1000 1000 re f".to_vec(),
    ));
    let t3 = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type3",
        "FontBBox" => vec![0.into(), 0.into(), 1000.into(), 1000.into()],
        "FontMatrix" => vec![0.001.into(), 0.into(), 0.into(), 0.001.into(), 0.into(), 0.into()],
        "CharProcs" => dictionary! { "a" => proc_id },
        "Encoding" => dictionary! {
            "Type" => "Encoding",
            "Differences" => vec![97.into(), "a".into()],
        },
        "FirstChar" => 97,
        "LastChar" => 97,
        "Widths" => vec![1000.into()],
    });
    let helv = doc.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica",
    });
    let body = b"BT /T3 24 Tf 72 700 Td (a) Tj ET\nBT /F1 12 Tf 72 600 Td (SECRET 123) Tj ET\n";
    let contents = doc.add_object(Stream::new(dictionary! {}, body.to_vec()));
    let pages_id = doc.new_object_id();
    let page_id = doc.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => pages_id,
        "Contents" => contents,
        "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
        "Resources" => dictionary! { "Font" => dictionary! { "T3" => t3, "F1" => helv } },
    });
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => vec![page_id.into()], "Count" => 1 }),
    );
    let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", catalog);
    doc.save(path).expect("ghi PDF Type3");
}

/// Số object vẽ CHỮ còn lại trên trang.
fn text_objects(pdfium: &pdfium_render::prelude::Pdfium, p: &Path) -> usize {
    ff_engine::list_objects(pdfium, p, 0, None)
        .map(|objs| objs.iter().filter(|o| o.kind == ff_engine::ObjectKind::Text).count())
        .unwrap_or(0)
}

#[test]
fn area_redact_on_type3_page_is_refused_not_silently_wiped() {
    let dir = tmp_dir();
    let src = dir.join("type3.pdf");
    build_type3_pdf(&src);
    let pdfium = pdfium();
    assert_eq!(text_objects(&pdfium, &src), 2, "fixture phải có 2 object chữ");

    // Vùng chỉ phủ dòng Helvetica, KHÔNG chạm chữ Type3 ở y≈700.
    let area = Rect { left: 60.0, bottom: 590.0, right: 300.0, top: 615.0 };
    let out = dir.join("redacted.pdf");
    let _ = std::fs::remove_file(&out);

    let err = redact_areas(&pdfium, &src, 0, &[area], &out, None)
        .expect_err("phải từ chối bôi đen theo vùng trên trang có chữ Type3");
    assert!(
        err.to_string().contains("Type3"),
        "thông báo lỗi phải nói rõ lý do, nhận: {err}"
    );
    assert!(!out.exists(), "không được để lại file đã mất chữ");

    // Bản `_styled` (đường đi của UI) cũng vậy.
    let err = redact_areas_styled(
        &pdfium,
        &src,
        0,
        &[area],
        false,
        &RedactStyle::default(),
        &out,
        None,
    )
    .expect_err("bản styled cũng phải từ chối");
    assert!(err.to_string().contains("Type3"), "nhận: {err}");
    assert!(!out.exists());

    // Tệp gốc còn nguyên vẹn.
    assert_eq!(text_objects(&pdfium, &src), 2, "file gốc không được đụng tới");
}

/// Lối thoát: bôi đen NGUYÊN TRANG vẫn phải chạy trên trang Type3 — ở chế độ
/// đó mọi object đều bị xoá theo chủ đích nên không có gì để mất thêm.
#[test]
fn whole_page_redact_on_type3_page_still_works() {
    let dir = tmp_dir();
    let src = dir.join("type3_whole.pdf");
    build_type3_pdf(&src);
    let pdfium = pdfium();

    let out = dir.join("whole.pdf");
    let _ = std::fs::remove_file(&out);
    redact_areas_styled(&pdfium, &src, 0, &[], true, &RedactStyle::default(), &out, None)
        .expect("bôi đen nguyên trang phải chạy được trên trang Type3");
    assert!(out.exists(), "phải ghi ra file");
    assert_eq!(text_objects(&pdfium, &out), 0, "nguyên trang: không còn chữ nào");
    let t = ff_engine::extract_text(&pdfium, &out, 0, None).unwrap_or_default();
    assert!(!t.contains("SECRET"), "nội dung mật phải biến mất, text = {t:?}");
}

/// Trang KHÔNG dùng Type3 vẫn redact theo vùng bình thường (chốt chặn không
/// được bắt nhầm mọi tài liệu).
#[test]
fn area_redact_on_normal_page_still_works() {
    let dir = tmp_dir();
    let src = dir.join("plain.pdf");
    let mut doc = LoDoc::with_version("1.5");
    let helv = doc.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica",
    });
    let contents = doc.add_object(Stream::new(
        dictionary! {},
        b"BT /F1 12 Tf 72 700 Td (KEEP ME) Tj ET\nBT /F1 12 Tf 72 600 Td (SECRET 123) Tj ET\n".to_vec(),
    ));
    let pages_id = doc.new_object_id();
    let page_id = doc.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => pages_id,
        "Contents" => contents,
        "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
        "Resources" => dictionary! { "Font" => dictionary! { "F1" => helv } },
    });
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => vec![page_id.into()], "Count" => 1 }),
    );
    let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", catalog);
    doc.save(&src).expect("ghi PDF");

    let pdfium = pdfium();
    let out = dir.join("plain_redacted.pdf");
    let area = Rect { left: 60.0, bottom: 590.0, right: 300.0, top: 615.0 };
    redact_areas(&pdfium, &src, 0, &[area], &out, None).expect("redact trang thường");
    let t = ff_engine::extract_text(&pdfium, &out, 0, None).unwrap_or_default();
    assert!(t.contains("KEEP ME"), "chữ ngoài vùng phải còn, text = {t:?}");
    assert!(!t.contains("SECRET"), "chữ trong vùng phải mất, text = {t:?}");
}
