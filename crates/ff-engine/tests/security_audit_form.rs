//! Kiểm toán bảo mật — Làm phẳng biểu mẫu: "làm phẳng rồi gửi đi" không được
//! để lại giá trị đã điền trong file.
//!
//! Lỗ hổng từng có: `flatten_form` dùng PDFium — PDFium gỡ widget khỏi
//! /Annots và làm rỗng /AcroForm /Fields nhưng KHÔNG thu gom object, nên dict
//! của từng field (kèm `/V` = giá trị người dùng nhập) và cả cây `/XFA` (dữ
//! liệu form dạng XML) vẫn nằm nguyên trong file. Kiểm được trên mẫu IRS W-9
//! thật lẫn fixture dưới đây.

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

/// Giá trị còn nằm trong CẤU TRÚC form (dict /V, /XFA) chứ không phải chỉ là
/// chữ đã được "in" vào nội dung trang?
fn value_in_form_data(p: &Path, needle: &str) -> bool {
    let Ok(doc) = Document::load(p) else { return false };
    let hit_obj = |o: &Object| match o {
        Object::String(b, _) => b.windows(needle.len()).any(|w| w == needle.as_bytes()),
        _ => false,
    };
    for (_, o) in doc.objects.iter() {
        if let Some(d) = o.as_dict().ok() {
            if d.get(b"V").map(hit_obj).unwrap_or(false) || d.get(b"DV").map(hit_obj).unwrap_or(false) {
                return true;
            }
        }
        // XFA datasets (XML) nằm trong stream.
        if let Object::Stream(s) = o {
            let data = s.decompressed_content().unwrap_or_else(|_| s.content.clone());
            if data.windows(7).any(|w| w == b"<xfa:da") && data.windows(needle.len()).any(|w| w == needle.as_bytes()) {
                return true;
            }
        }
    }
    false
}

fn has_xfa(p: &Path) -> bool {
    let Ok(doc) = Document::load(p) else { return false };
    doc.objects.values().any(|o| o.as_dict().map(|d| d.has(b"XFA")).unwrap_or(false))
}

fn widget_count(p: &Path) -> usize {
    let Ok(doc) = Document::load(p) else { return 0 };
    doc.objects
        .values()
        .filter(|o| {
            o.as_dict()
                .map(|d| d.get(b"Subtype").and_then(Object::as_name).ok() == Some(b"Widget"))
                .unwrap_or(false)
        })
        .count()
}

/// AcroForm kiểu "thật": field CHA giữ /V, widget con riêng, kèm cây /XFA có
/// datasets chứa chính giá trị đó (như mẫu của cơ quan thuế).
fn parent_field_form(out: &Path, secret: &str) {
    let mut doc = Document::with_version("1.7");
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
    let parent_id = doc.new_object_id();
    let widget_id = doc.new_object_id();
    let c = doc.add_object(Stream::new(Dictionary::new(), b"".to_vec()));
    let page = doc.add_object(dictionary! {
        "Type" => "Page", "Parent" => pages_id, "Contents" => c,
        "Annots" => vec![Object::Reference(widget_id)],
        "Resources" => dictionary! { "Font" => dictionary! { "Helv" => font } },
        "MediaBox" => vec![0.into(), 0.into(), 300.into(), 200.into()],
    });
    doc.objects.insert(parent_id, Object::Dictionary(dictionary! {
        "FT" => "Tx", "T" => Object::string_literal("so_bhxh"),
        "V" => Object::string_literal(secret.to_string()),
        "Kids" => vec![Object::Reference(widget_id)],
    }));
    doc.objects.insert(widget_id, Object::Dictionary(dictionary! {
        "Type" => "Annot", "Subtype" => "Widget", "Parent" => parent_id, "F" => 4,
        "Rect" => vec![50.into(), 100.into(), 250.into(), 120.into()],
        "P" => page, "AP" => dictionary! { "N" => ap },
        "DA" => Object::string_literal("/Helv 12 Tf 0 g"),
    }));
    doc.objects.insert(pages_id, Object::Dictionary(dictionary! {
        "Type" => "Pages", "Kids" => vec![Object::Reference(page)], "Count" => 1,
    }));
    let datasets = doc.add_object(Stream::new(
        Dictionary::new(),
        format!("<xfa:datasets><so_bhxh>{secret}</so_bhxh></xfa:datasets>").into_bytes(),
    ));
    let acro = doc.add_object(dictionary! {
        "Fields" => vec![Object::Reference(parent_id)],
        "DA" => Object::string_literal("/Helv 12 Tf 0 g"),
        "DR" => dictionary! { "Font" => dictionary! { "Helv" => font } },
        "XFA" => vec![Object::string_literal("datasets"), Object::Reference(datasets)],
    });
    let cat = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id, "AcroForm" => acro });
    doc.trailer.set("Root", cat);
    doc.max_id = doc.objects.keys().map(|(i, _)| *i).max().unwrap_or(0);
    doc.save(out).unwrap();
}

#[test]
fn flatten_does_not_leave_field_values_in_file() {
    let pdf = pdfium();
    let fx = tmp("ff_sa_form_fx.pdf");
    let out = tmp("ff_sa_form_out.pdf");
    parent_field_form(&fx, "BHXH-0102030405");
    assert!(value_in_form_data(&fx, "BHXH-0102030405"), "fixture phải chứa giá trị trong /V + XFA");

    flatten_form(&pdf, &fx, &out, None).expect("flatten");

    // Giá trị vẫn phải HIỆN trên trang (flatten = in appearance vào nội dung).
    let text = extract_text(&pdf, &out, 0, None).unwrap_or_default();
    assert!(text.contains("BHXH-0102030405"), "flatten làm mất giá trị đang hiển thị: {text:?}");
    // …nhưng không còn ở dạng dữ liệu form.
    assert!(list_form_fields(&out).expect("list").is_empty(), "còn field tương tác sau flatten");
    assert_eq!(widget_count(&out), 0, "còn object /Widget sau flatten");
    assert!(!has_xfa(&out), "RÒ RỈ: cây /XFA (dữ liệu form XML) vẫn còn sau flatten");
    assert!(
        !value_in_form_data(&out, "BHXH-0102030405"),
        "RÒ RỈ: giá trị đã điền vẫn đọc được từ /V hoặc /XFA sau khi làm phẳng"
    );
}

/// Mẫu AcroForm thật (IRS W-9) — chỉ chạy khi có tệp mẫu trên máy.
#[test]
fn flatten_real_world_form_leaves_no_field_data() {
    let pdf = pdfium();
    // Chỉ chạy khi có mẫu: đặt FOFREEXIT_TEST_FW9 trỏ tới tệp, hoặc để
    // fw9.pdf trong corpus/.
    let fw9 = std::env::var("FOFREEXIT_TEST_FW9")
        .map(PathBuf::from)
        .unwrap_or_else(|_| workspace_root().join("corpus").join("fw9.pdf"));
    if !fw9.exists() {
        return;
    }
    let name = list_form_fields(&fw9)
        .expect("list")
        .into_iter()
        .find(|f| f.kind == FieldKind::Text)
        .expect("ô text")
        .name;
    let filled = tmp("ff_sa_form_fw9_filled.pdf");
    fill_form_fields(&fw9, &[FieldValue { name, value: "MST-0101234567".into() }], &filled).expect("điền");
    let flat = tmp("ff_sa_form_fw9_flat.pdf");
    flatten_form(&pdf, &filled, &flat, None).expect("flatten");
    assert!(list_form_fields(&flat).expect("list").is_empty());
    assert!(
        !value_in_form_data(&flat, "MST-0101234567"),
        "RÒ RỈ: giá trị đã điền vẫn nằm trong /V của object field sau khi làm phẳng"
    );
    assert!(!has_xfa(&flat), "RÒ RỈ: /XFA vẫn còn sau khi làm phẳng");
    assert_eq!(widget_count(&flat), 0, "object /Widget mồ côi vẫn còn sau khi làm phẳng");
}
