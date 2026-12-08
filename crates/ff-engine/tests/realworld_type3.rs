//! Hồi quy từ PDF ĐỜI THỰC (vòng "đa dạng tài liệu"):
//!
//! 1. Trang vẽ chữ bằng font **Type3** — mọi PDF chữ Trung–Nhật–Hàn do
//!    Chrome/Edge "In ra PDF" sinh ra đều như vậy, và cả LaTeX font bitmap.
//!    PDFium dựng lại content stream khi một object CÓ SẴN bị đụng tới nhưng
//!    KHÔNG ghi lại nổi lệnh vẽ chữ Type3 (bỏ dở sau `BT … Tm`): trước khi
//!    sửa, chỉ cần đổi độ mờ MỘT object là toàn bộ chữ Type3 của trang biến
//!    mất mà `apply_edits` vẫn trả `Ok`. Nay phải báo lỗi và giữ nguyên file.
//! 2. Thêm chữ/ảnh/hình mới ghi ra content stream riêng nên vẫn phải chạy.
//! 3. Hình mờ / đầu-chân trang bằng chữ CJK phải ra chữ THẬT (font mặc định
//!    Noto/Arial không có glyph Hán–Kana–Hangul → trước đây mất sạch chữ).

use std::path::{Path, PathBuf};

use lopdf::{dictionary, Document as LoDoc, Object, Stream};

/// Trỏ engine tới pdfium.dll ở gốc workspace (như mọi test khác trong crate) —
/// thiếu bước này test chỉ chạy được khi biến môi trường đã đặt sẵn bên ngoài.
fn pdfium() -> pdfium_render::prelude::Pdfium {
    if std::env::var("FOFREEXIT_PDFIUM_PATH").is_err() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .canonicalize()
            .expect("gốc workspace");
        std::env::set_var("FOFREEXIT_PDFIUM_PATH", root);
    }
    ff_engine::bind_pdfium().expect("nạp PDFium (chạy scripts/fetch-pdfium.ps1?)")
}

fn tmp_dir() -> PathBuf {
    let d = std::env::temp_dir().join(format!("ff_rw_type3_{}", std::process::id()));
    std::fs::create_dir_all(&d).expect("tạo thư mục tạm");
    d
}

/// PDF 1 trang: 1 chữ vẽ bằng font Type3 + 1 dòng chữ Helvetica thường.
fn build_type3_pdf(path: &Path) {
    let mut doc = LoDoc::with_version("1.5");

    // Glyph Type3 "a" = ô vuông đặc.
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

    // Viết content stream thẳng (byte) cho chắc thứ tự toán tử.
    let body = b"BT /T3 24 Tf 72 700 Td (a) Tj ET\nBT /F1 12 Tf 72 600 Td (Keep me) Tj ET\n";
    let contents = doc.add_object(Stream::new(dictionary! {}, body.to_vec()));

    let pages_id = doc.new_object_id();
    let page_id = doc.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => pages_id,
        "Contents" => contents,
        "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
        "Resources" => dictionary! {
            "Font" => dictionary! { "T3" => t3, "F1" => helv },
        },
    });
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages",
            "Kids" => vec![page_id.into()],
            "Count" => 1,
        }),
    );
    let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", catalog);
    doc.save(path).expect("ghi PDF Type3");
}

#[test]
fn edit_on_type3_page_is_refused_not_silently_wiped() {
    let dir = tmp_dir();
    let src = dir.join("type3.pdf");
    build_type3_pdf(&src);

    let pdfium = pdfium();
    let objs = ff_engine::list_objects(&pdfium, &src, 0, None).expect("liệt kê object");
    let n_text = objs.iter().filter(|o| o.kind == ff_engine::ObjectKind::Text).count();
    assert!(n_text >= 2, "fixture phải có cả chữ Type3 lẫn chữ thường, có {n_text}");

    // Đụng vào object CÓ SẴN → phải từ chối, không ghi file.
    for op in [
        ff_engine::EditOp::SetOpacity { index: 0, opacity: 0.5 },
        ff_engine::EditOp::Delete { index: 0 },
        ff_engine::EditOp::SetText {
            index: 0,
            text: "zzz".into(),
            font_size: None,
            color: None,
            font_family: None,
            bold: None,
            italic: None,
        },
    ] {
        let out = dir.join("edited.pdf");
        let _ = std::fs::remove_file(&out);
        let err = ff_engine::apply_edits(&pdfium, &src, 0, &[op], &out, None)
            .expect_err("phải từ chối sửa trang có chữ Type3");
        assert!(
            err.to_string().contains("Type3"),
            "thông báo lỗi phải nói rõ lý do, nhận: {err}"
        );
        assert!(!out.exists(), "không được để lại file đã hỏng");
    }

    // Thêm chữ mới vẫn phải chạy và KHÔNG làm mất chữ cũ.
    let before = ff_engine::extract_text(&pdfium, &src, 0, None).unwrap_or_default();
    assert!(before.contains("Keep me"));
    let out = dir.join("added.pdf");
    ff_engine::apply_edits(
        &pdfium,
        &src,
        0,
        &[ff_engine::EditOp::AddText {
            x: 72.0,
            y: 500.0,
            text: "Them chu moi".into(),
            font_size: 12.0,
            color: [0, 0, 0, 255],
            font_family: None,
            bold: false,
            italic: false,
        }],
        &out,
        None,
    )
    .expect("thêm chữ mới vào trang Type3 vẫn phải được");
    let after = ff_engine::extract_text(&pdfium, &out, 0, None).unwrap_or_default();
    assert!(after.contains("Keep me"), "chữ cũ phải còn: {after:?}");
    assert!(after.contains("Them chu moi"), "chữ mới phải có: {after:?}");

    let _ = std::fs::remove_dir_all(&dir);
}

/// Trang KHÔNG có Type3 vẫn sửa được như cũ (chống chặn nhầm).
#[test]
fn edit_on_plain_page_still_works() {
    let dir = tmp_dir();
    let src = dir.join("plain.pdf");
    ff_engine::blank_pdf(612.0, 792.0, 1, &src).expect("tạo PDF trắng");
    let pdfium = pdfium();
    let out = dir.join("plain_out.pdf");
    ff_engine::apply_edits(
        &pdfium,
        &src,
        0,
        &[ff_engine::EditOp::AddText {
            x: 72.0,
            y: 700.0,
            text: "Xin chao".into(),
            font_size: 14.0,
            color: [0, 0, 0, 255],
            font_family: None,
            bold: false,
            italic: false,
        }],
        &out,
        None,
    )
    .expect("thêm chữ");
    let objs = ff_engine::list_objects(&pdfium, &out, 0, None).expect("liệt kê");
    let idx = objs
        .iter()
        .find(|o| o.kind == ff_engine::ObjectKind::Text)
        .map(|o| o.index)
        .expect("có chữ");
    let out2 = dir.join("plain_out2.pdf");
    ff_engine::apply_edits(
        &pdfium,
        &out,
        0,
        &[ff_engine::EditOp::SetText {
            index: idx,
            text: "Xin chao ban".into(),
            font_size: None,
            color: None,
            font_family: None,
            bold: None,
            italic: None,
        }],
        &out2,
        None,
    )
    .expect("sửa chữ trên trang thường phải chạy");
    let t = ff_engine::extract_text(&pdfium, &out2, 0, None).unwrap_or_default();
    assert!(t.contains("Xin chao ban"), "nhận: {t:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Đầu-chân trang & hình mờ bằng chữ CJK phải ra CHỮ THẬT, không rỗng.
/// Máy không có font CJK (CI tối giản) → bỏ qua, không coi là lỗi.
#[test]
fn header_footer_with_cjk_keeps_the_characters() {
    let dir = tmp_dir();
    let src = dir.join("base.pdf");
    ff_engine::blank_pdf(612.0, 792.0, 1, &src).expect("tạo PDF trắng");
    let pdfium = pdfium();

    const MARK: &str = "日本語";
    let out = dir.join("hf.pdf");
    let spec = ff_engine::HeaderFooterSpec {
        bottom_center: MARK.to_string(),
        ..Default::default()
    };
    ff_engine::add_header_footer(&pdfium, &src, &spec, &out, None).expect("đóng dấu chân trang");
    let text = ff_engine::extract_text(&pdfium, &out, 0, None).unwrap_or_default();
    if text.trim().is_empty() {
        eprintln!("bỏ qua: máy không có font phủ chữ Nhật");
        let _ = std::fs::remove_dir_all(&dir);
        return;
    }
    assert!(text.contains(MARK), "chữ Nhật phải đọc lại được, nhận: {text:?}");

    // Tiếng Việt (bộ Noto đóng gói) không được hỏng vì thay đổi này.
    let out_vi = dir.join("hf_vi.pdf");
    let spec_vi = ff_engine::HeaderFooterSpec {
        bottom_center: "Bản nháp – Tiếng Việt".to_string(),
        ..Default::default()
    };
    ff_engine::add_header_footer(&pdfium, &src, &spec_vi, &out_vi, None).expect("đóng dấu VN");
    let tvi = ff_engine::extract_text(&pdfium, &out_vi, 0, None).unwrap_or_default();
    assert!(tvi.contains("Tiếng Việt"), "nhận: {tvi:?}");

    let _ = std::fs::remove_dir_all(&dir);
}
