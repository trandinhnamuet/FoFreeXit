//! Kiểm toán bảo mật — Sanitize: hạng mục được chọn phải thật sự rời khỏi
//! BYTE CỦA FILE.
//!
//! Lỗ hổng từng có:
//! 1. "Lớp ẩn": chỉ bỏ lệnh vẽ `Do`, còn Form XObject chứa chữ/ảnh của lớp ẩn
//!    vẫn nằm nguyên trong file (mở bằng trình soạn PDF là đọc được).
//! 2. "Tệp đính kèm": chỉ xử lý name tree /EmbeddedFiles, /AF và chú thích
//!    FileAttachment — tệp nhúng treo ở /FS của chú thích khác (/Screen,
//!    /RichMedia…) không được đếm cũng không bị xoá.

use std::path::{Path, PathBuf};

use ff_engine::*;
use lopdf::{dictionary, Dictionary, Document, Object, Stream};

fn tmp(name: &str) -> PathBuf {
    let p = std::env::temp_dir().join(name);
    let _ = std::fs::remove_file(&p);
    p
}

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

fn sync(doc: &mut Document) {
    doc.max_id = doc.objects.keys().map(|(i, _)| *i).max().unwrap_or(0);
}

/// Lớp (OCG) đang TẮT, nội dung nằm trong Form XObject gắn /OC.
fn hidden_layer_pdf(out: &Path, secret: &str) {
    let mut doc = Document::with_version("1.6");
    let font = doc.add_object(dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica" });
    let ocg = doc.add_object(dictionary! { "Type" => "OCG", "Name" => Object::string_literal("Lop an") });
    let fm = doc.add_object(Stream::new(
        dictionary! {
            "Type" => "XObject", "Subtype" => "Form",
            "BBox" => vec![0.into(), 0.into(), 300.into(), 200.into()],
            "OC" => ocg,
            "Resources" => dictionary! { "Font" => dictionary! { "F1" => font } },
        },
        format!("BT /F1 20 Tf 20 100 Td ({secret}) Tj ET").into_bytes(),
    ));
    let pages_id = doc.new_object_id();
    let c = doc.add_object(Stream::new(Dictionary::new(), b"q /Fm1 Do Q".to_vec()));
    let page = doc.add_object(dictionary! {
        "Type" => "Page", "Parent" => pages_id, "Contents" => c,
        "Resources" => dictionary! { "XObject" => dictionary! { "Fm1" => fm } },
        "MediaBox" => vec![0.into(), 0.into(), 300.into(), 200.into()],
    });
    doc.objects.insert(pages_id, Object::Dictionary(dictionary! {
        "Type" => "Pages", "Kids" => vec![Object::Reference(page)], "Count" => 1,
    }));
    let cat = doc.add_object(dictionary! {
        "Type" => "Catalog", "Pages" => pages_id,
        "OCProperties" => dictionary! {
            "OCGs" => vec![Object::Reference(ocg)],
            "D" => dictionary! { "OFF" => vec![Object::Reference(ocg)], "Order" => vec![Object::Reference(ocg)] },
        },
    });
    doc.trailer.set("Root", cat);
    sync(&mut doc);
    doc.save(out).unwrap();
}

/// Lớp ẩn + lớp HIỆN dùng CHUNG một Form XObject → không được xoá nội dung.
fn shared_layer_pdf(out: &Path, secret: &str) {
    let mut doc = Document::with_version("1.6");
    let font = doc.add_object(dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica" });
    let ocg = doc.add_object(dictionary! { "Type" => "OCG", "Name" => Object::string_literal("Lop an") });
    let fm = doc.add_object(Stream::new(
        dictionary! {
            "Type" => "XObject", "Subtype" => "Form",
            "BBox" => vec![0.into(), 0.into(), 300.into(), 200.into()],
            "Resources" => dictionary! { "Font" => dictionary! { "F1" => font } },
        },
        format!("BT /F1 20 Tf 20 100 Td ({secret}) Tj ET").into_bytes(),
    ));
    let pages_id = doc.new_object_id();
    // vẽ 1 lần trong vùng lớp ẩn, 1 lần ngoài lớp (luôn hiện)
    let c = doc.add_object(Stream::new(
        Dictionary::new(),
        b"/OC /L1 BDC q /Fm1 Do Q EMC\nq 1 0 0 1 0 -60 cm /Fm1 Do Q".to_vec(),
    ));
    let page = doc.add_object(dictionary! {
        "Type" => "Page", "Parent" => pages_id, "Contents" => c,
        "Resources" => dictionary! {
            "XObject" => dictionary! { "Fm1" => fm },
            "Properties" => dictionary! { "L1" => ocg },
        },
        "MediaBox" => vec![0.into(), 0.into(), 300.into(), 200.into()],
    });
    doc.objects.insert(pages_id, Object::Dictionary(dictionary! {
        "Type" => "Pages", "Kids" => vec![Object::Reference(page)], "Count" => 1,
    }));
    let cat = doc.add_object(dictionary! {
        "Type" => "Catalog", "Pages" => pages_id,
        "OCProperties" => dictionary! {
            "OCGs" => vec![Object::Reference(ocg)],
            "D" => dictionary! { "OFF" => vec![Object::Reference(ocg)], "Order" => vec![Object::Reference(ocg)] },
        },
    });
    doc.trailer.set("Root", cat);
    sync(&mut doc);
    doc.save(out).unwrap();
}

/// Tệp nhúng CHỈ treo ở /FS của chú thích /Screen.
fn screen_attachment_pdf(out: &Path, secret: &str) {
    let mut doc = Document::with_version("1.7");
    let ef = doc.add_object(Stream::new(dictionary! { "Type" => "EmbeddedFile" }, secret.as_bytes().to_vec()));
    let fs = doc.add_object(dictionary! {
        "Type" => "Filespec", "F" => Object::string_literal("payload.txt"),
        "UF" => Object::string_literal("payload.txt"),
        "EF" => dictionary! { "F" => ef },
    });
    let pages_id = doc.new_object_id();
    let annot = doc.add_object(dictionary! {
        "Type" => "Annot", "Subtype" => "Screen",
        "Rect" => vec![10.into(), 10.into(), 100.into(), 50.into()],
        "FS" => fs,
    });
    let c = doc.add_object(Stream::new(Dictionary::new(), b"".to_vec()));
    let page = doc.add_object(dictionary! {
        "Type" => "Page", "Parent" => pages_id, "Contents" => c,
        "Annots" => vec![Object::Reference(annot)],
        "MediaBox" => vec![0.into(), 0.into(), 300.into(), 200.into()],
    });
    doc.objects.insert(pages_id, Object::Dictionary(dictionary! {
        "Type" => "Pages", "Kids" => vec![Object::Reference(page)], "Count" => 1,
    }));
    let cat = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", cat);
    sync(&mut doc);
    doc.save(out).unwrap();
}

#[test]
fn sanitize_hidden_layer_removes_xobject_content() {
    let fx = tmp("ff_sa_hl.pdf");
    let out = tmp("ff_sa_hl_out.pdf");
    hidden_layer_pdf(&fx, "NOIDUNGLOPAN");
    assert!(deep_contains(&fx, "NOIDUNGLOPAN"));
    let opts = SanitizeOptions { hidden_layers: true, ..Default::default() };
    let r = sanitize_document(&fx, &out, &opts).expect("sanitize");
    assert_eq!(r.hidden_layers, 1);
    assert!(
        !deep_contains(&out, "NOIDUNGLOPAN"),
        "RÒ RỈ: nội dung lớp ẩn vẫn nằm trong Form XObject của file sau khi sanitize"
    );
}

#[test]
fn sanitize_hidden_layer_keeps_shared_visible_xobject() {
    let fx = tmp("ff_sa_hl2.pdf");
    let out = tmp("ff_sa_hl2_out.pdf");
    shared_layer_pdf(&fx, "NOIDUNGDUNGCHUNG");
    let opts = SanitizeOptions { hidden_layers: true, ..Default::default() };
    sanitize_document(&fx, &out, &opts).expect("sanitize");
    assert!(
        deep_contains(&out, "NOIDUNGDUNGCHUNG"),
        "XObject còn được vẽ ở lớp HIỆN thì không được xoá nội dung"
    );
}

#[test]
fn sanitize_removes_embedded_file_on_any_annotation() {
    let fx = tmp("ff_sa_att.pdf");
    let out = tmp("ff_sa_att_out.pdf");
    screen_attachment_pdf(&fx, "NOIDUNGTEPNHUNG");
    let ex = examine_document(&fx).expect("examine");
    assert!(ex.attachments >= 1, "examine phải đếm tệp nhúng treo ở /FS chú thích: {ex:?}");
    let opts = SanitizeOptions { attachments: true, ..Default::default() };
    let r = sanitize_document(&fx, &out, &opts).expect("sanitize");
    assert!(r.attachments >= 1);
    assert!(
        !deep_contains(&out, "NOIDUNGTEPNHUNG"),
        "RÒ RỈ: tệp nhúng treo ở /FS chú thích vẫn còn trong file sau khi sanitize"
    );
    assert_eq!(examine_document(&out).expect("examine lại").attachments, 0);
}
