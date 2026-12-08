//! Kiểm toán bảo mật — Redaction: nội dung "đã bôi đen" phải BIẾN MẤT KHỎI
//! BYTE CỦA FILE, không chỉ khỏi trang.
//!
//! Lỗ hổng từng có: redact xoá widget khỏi /Annots của trang nhưng field
//! tương ứng vẫn nằm trong /AcroForm cùng /V → giá trị người dùng vừa che
//! vẫn đọc được nguyên văn bằng `list_form_fields` hoặc bằng mắt trong file.

use std::path::{Path, PathBuf};

use ff_engine::*;
use lopdf::{dictionary, Dictionary, Document, Object, Stream};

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
    let p = std::env::temp_dir().join(name);
    let _ = std::fs::remove_file(&p);
    p
}

/// Chuỗi còn nằm trong file? (tìm cả trong stream đã giải nén)
fn deep_contains(p: &Path, needle: &str) -> bool {
    let raw = std::fs::read(p).unwrap();
    if raw.windows(needle.len()).any(|w| w == needle.as_bytes()) {
        return true;
    }
    let Ok(doc) = Document::load(p) else { return false };
    doc.objects.values().any(|o| match o {
        Object::Stream(s) => {
            let d = s.decompressed_content().unwrap_or_else(|_| s.content.clone());
            d.windows(needle.len()).any(|w| w == needle.as_bytes())
        }
        _ => false,
    })
}

/// 1 trang + AcroForm: 1 ô text đã điền `secret`, widget nằm trong vùng redact.
fn acroform_pdf(out: &Path, secret: &str) {
    let mut doc = Document::with_version("1.6");
    let font = doc.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica", "Encoding" => "WinAnsiEncoding",
    });
    let ap = doc.add_object(Stream::new(
        dictionary! {
            "Type" => "XObject", "Subtype" => "Form",
            "BBox" => vec![0.into(), 0.into(), 200.into(), 20.into()],
            "Resources" => dictionary! { "Font" => dictionary! { "Helv" => font } },
        },
        format!("/Tx BMC q BT /Helv 12 Tf 0 g 2 4 Td ({secret}) Tj ET Q EMC").into_bytes(),
    ));
    let pages_id = doc.new_object_id();
    let widget_id = doc.new_object_id();
    let content = doc.add_object(Stream::new(Dictionary::new(), b"".to_vec()));
    let page = doc.add_object(dictionary! {
        "Type" => "Page", "Parent" => pages_id, "Contents" => content,
        "Annots" => vec![Object::Reference(widget_id)],
        "Resources" => dictionary! { "Font" => dictionary! { "Helv" => font } },
        "MediaBox" => vec![0.into(), 0.into(), 300.into(), 200.into()],
    });
    doc.objects.insert(widget_id, Object::Dictionary(dictionary! {
        "Type" => "Annot", "Subtype" => "Widget", "FT" => "Tx", "F" => 4,
        "T" => Object::string_literal("so_tai_khoan"),
        "V" => Object::string_literal(secret.to_string()),
        "Rect" => vec![50.into(), 100.into(), 250.into(), 120.into()],
        "P" => page, "AP" => dictionary! { "N" => ap },
        "DA" => Object::string_literal("/Helv 12 Tf 0 g"),
    }));
    doc.objects.insert(pages_id, Object::Dictionary(dictionary! {
        "Type" => "Pages", "Kids" => vec![Object::Reference(page)], "Count" => 1,
    }));
    let acro = doc.add_object(dictionary! {
        "Fields" => vec![Object::Reference(widget_id)],
        "DA" => Object::string_literal("/Helv 12 Tf 0 g"),
        "DR" => dictionary! { "Font" => dictionary! { "Helv" => font } },
    });
    let cat = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id, "AcroForm" => acro });
    doc.trailer.set("Root", cat);
    doc.max_id = doc.objects.keys().map(|(i, _)| *i).max().unwrap_or(0);
    doc.save(out).unwrap();
}

/// Redact vùng chứa một ô form đã điền → giá trị /V phải biến mất khỏi file.
#[test]
fn redact_removes_form_field_value_from_file() {
    let pdf = pdfium();
    let fx = tmp("ff_sa_redact_field.pdf");
    let out = tmp("ff_sa_redact_field_out.pdf");
    acroform_pdf(&fx, "SOTK0123456789");
    assert!(deep_contains(&fx, "SOTK0123456789"), "fixture phải chứa giá trị");

    let area = Rect { left: 40.0, bottom: 95.0, right: 260.0, top: 125.0 };
    redact_areas(&pdf, &fx, 0, &[area], &out, None).expect("redact");

    assert!(
        extract_text(&pdf, &out, 0, None).unwrap_or_default().trim().is_empty(),
        "trang không được còn chữ sau redact"
    );
    assert!(
        list_form_fields(&out).expect("list").is_empty(),
        "field mồ côi (còn /V) vẫn nằm trong /AcroForm sau redact"
    );
    assert!(
        !deep_contains(&out, "SOTK0123456789"),
        "RÒ RỈ: giá trị field đã redact vẫn còn nguyên văn trong byte của file"
    );
}

/// Ảnh thu nhỏ trang (/Thumb) được chụp TRƯỚC khi redact — phải bị gỡ, nếu
/// không người xem mở file bằng trình khác vẫn thấy lại nguyên nội dung.
#[test]
fn redact_removes_stale_page_thumbnail() {
    let pdf = pdfium();
    let fx = tmp("ff_sa_redact_thumb.pdf");
    let out = tmp("ff_sa_redact_thumb_out.pdf");
    let mut doc = Document::load(workspace_root().join("corpus").join("sample-multipage.pdf")).unwrap();
    let t = doc.add_object(Object::Stream(Stream::new(
        dictionary! {
            "Type" => "XObject", "Subtype" => "Image", "Width" => 4, "Height" => 4,
            "ColorSpace" => "DeviceGray", "BitsPerComponent" => 8,
        },
        b"PIXELTRUOCKHIREDACT".to_vec(),
    )));
    let pid = *doc.get_pages().get(&1).unwrap();
    doc.get_dictionary_mut(pid).unwrap().set("Thumb", Object::Reference(t));
    doc.max_id = doc.objects.keys().map(|(i, _)| *i).max().unwrap_or(0);
    doc.save(&fx).unwrap();

    redact_areas_styled(&pdf, &fx, 0, &[], true, &RedactStyle::default(), &out, None).expect("redact");
    assert!(
        !deep_contains(&out, "PIXELTRUOCKHIREDACT"),
        "RÒ RỈ: ảnh thu nhỏ chụp trước khi redact vẫn còn trong file"
    );
}

/// Chữ trong cây thẻ (/ActualText, /Alt) của trang bị redact: trình đọc màn
/// hình và lệnh "sao chép có trợ năng" đọc được y như text thường.
#[test]
fn redact_removes_tagged_text_of_the_page() {
    let pdf = pdfium();
    let fx = tmp("ff_sa_redact_tag.pdf");
    let out = tmp("ff_sa_redact_tag_out.pdf");
    let mut doc = Document::with_version("1.6");
    let font = doc.add_object(dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica" });
    let pages_id = doc.new_object_id();
    let c = doc.add_object(Stream::new(
        Dictionary::new(),
        b"/P <</MCID 0>> BDC BT /F1 20 Tf 50 100 Td (CHUHIENTHI) Tj ET EMC".to_vec(),
    ));
    let st_root = doc.new_object_id();
    let page = doc.add_object(dictionary! {
        "Type" => "Page", "Parent" => pages_id, "Contents" => c,
        "Resources" => dictionary! { "Font" => dictionary! { "F1" => font } },
        "MediaBox" => vec![0.into(), 0.into(), 300.into(), 200.into()],
    });
    // Con KHÔNG tự khai /Pg → kế thừa từ cha (rất phổ biến trong file gắn thẻ).
    let child = doc.add_object(dictionary! {
        "Type" => "StructElem", "S" => "Span", "K" => 0,
        "ActualText" => Object::string_literal("KETHUAPGBIMAT"),
    });
    let elem = doc.add_object(dictionary! {
        "Type" => "StructElem", "S" => "P", "P" => st_root, "Pg" => page,
        "K" => vec![Object::Reference(child)],
        "ActualText" => Object::string_literal("ACTUALTEXTBIMAT"),
        "Alt" => Object::string_literal("ALTTEXTBIMAT"),
    });
    if let Ok(d) = doc.get_dictionary_mut(child) {
        d.set("P", Object::Reference(elem));
    }
    doc.objects.insert(st_root, Object::Dictionary(dictionary! {
        "Type" => "StructTreeRoot", "K" => vec![Object::Reference(elem)],
    }));
    doc.objects.insert(pages_id, Object::Dictionary(dictionary! {
        "Type" => "Pages", "Kids" => vec![Object::Reference(page)], "Count" => 1,
    }));
    let cat = doc.add_object(dictionary! {
        "Type" => "Catalog", "Pages" => pages_id, "StructTreeRoot" => st_root,
        "MarkInfo" => dictionary! { "Marked" => true },
    });
    doc.trailer.set("Root", cat);
    doc.max_id = doc.objects.keys().map(|(i, _)| *i).max().unwrap_or(0);
    doc.save(&fx).unwrap();

    let area = Rect { left: 40.0, bottom: 90.0, right: 280.0, top: 130.0 };
    redact_areas(&pdf, &fx, 0, &[area], &out, None).expect("redact");
    assert!(!deep_contains(&out, "CHUHIENTHI"), "chữ hiển thị phải biến mất");
    assert!(
        !deep_contains(&out, "ACTUALTEXTBIMAT") && !deep_contains(&out, "ALTTEXTBIMAT"),
        "RÒ RỈ: /ActualText hoặc /Alt của trang đã redact vẫn còn trong file"
    );
    assert!(
        !deep_contains(&out, "KETHUAPGBIMAT"),
        "RÒ RỈ: /ActualText của phần tử con (kế thừa /Pg) vẫn còn trong file"
    );
}

/// Trang không có form thì redact vẫn không đụng tới /AcroForm của trang khác.
#[test]
fn redact_keeps_live_form_fields() {
    let pdf = pdfium();
    let fx = tmp("ff_sa_redact_keep.pdf");
    let out = tmp("ff_sa_redact_keep_out.pdf");
    acroform_pdf(&fx, "GIUNGUYEN123");
    // Vùng redact nằm xa widget → field phải còn nguyên.
    let area = Rect { left: 10.0, bottom: 10.0, right: 40.0, top: 40.0 };
    redact_areas(&pdf, &fx, 0, &[area], &out, None).expect("redact");
    assert_eq!(list_form_fields(&out).expect("list").len(), 1, "field ngoài vùng redact phải còn");
}
