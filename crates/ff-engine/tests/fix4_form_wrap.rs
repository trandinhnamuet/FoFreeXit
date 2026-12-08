//! Vòng sửa 4: bẻ dòng trường multiline phải tuyến tính theo độ dài giá trị
//! (trước đây `wrap_lines` đo lại cả dòng cho từng từ → O(n²): 45k ký tự ~45 s).

use std::path::{Path, PathBuf};
use std::time::Instant;

use ff_engine::formx::{FieldSpec, FillValue};
use ff_engine::FieldKind;
use lopdf::{dictionary, Document, Object};

fn tmp_dir(name: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("ff_fix4_{name}"));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).unwrap();
    p
}

fn blank(path: &Path) {
    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let page = doc.add_object(dictionary! {
        "Type" => "Page", "Parent" => pages_id,
        "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
    });
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => vec![page.into()], "Count" => 1 }),
    );
    let cat = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", cat);
    doc.save(path).unwrap();
}

fn big_text(chars: usize) -> String {
    // Có dấu tiếng Việt → buộc dùng font Unicode nhúng (đo từng ký tự qua cmap, đắt).
    let words = ["lorem", "ipsum", "đường", "sit", "amet", "Việt", "Nam", "người"];
    let mut s = String::new();
    let mut i = 0;
    let mut n = 0;
    while n < chars {
        let w = words[i % words.len()];
        s.push_str(w);
        s.push(' ');
        n += w.chars().count() + 1;
        i += 1;
    }
    s.chars().take(chars).collect()
}

fn multiline_spec(font_size: f32) -> FieldSpec {
    FieldSpec {
        name: "ghiChu".into(),
        kind: FieldKind::Text,
        rect: [20.0, 100.0, 575.0, 800.0],
        multiline: true,
        font_size,
        ..Default::default()
    }
}

/// Giá trị 45k ký tự: điền vào field có sẵn (cỡ chữ cố định VÀ tự co) < vài giây.
#[test]
fn fill_45k_chars_multiline_is_fast() {
    let dir = tmp_dir("wrap_fill");
    for (tag, fs) in [("fixed", 10.0f32), ("auto", 0.0f32)] {
        let input = dir.join(format!("{tag}_in.pdf"));
        let form = dir.join(format!("{tag}_form.pdf"));
        let out = dir.join(format!("{tag}_out.pdf"));
        blank(&input);
        ff_engine::formx::create_fields(&input, &[multiline_spec(fs)], &form).unwrap();
        let v = big_text(45_000);
        let t = Instant::now();
        let n = ff_engine::formx::fill_form(&form, &[FillValue { name: "ghiChu".into(), value: v, values: vec![] }], &out).unwrap();
        let el = t.elapsed();
        assert_eq!(n, 1);
        assert!(el.as_secs_f32() < 10.0, "fill 45k ký tự ({tag}) mất {el:?} (O(n²)?)");
    }
}

/// Đường tạo field kèm giá trị lớn (create_fields dùng cùng bộ dựng AP).
#[test]
fn create_with_45k_chars_multiline_is_fast() {
    let dir = tmp_dir("wrap_create");
    let input = dir.join("in.pdf");
    let out = dir.join("out.pdf");
    blank(&input);
    let mut spec = multiline_spec(10.0);
    spec.value = big_text(45_000);
    let t = Instant::now();
    ff_engine::formx::create_fields(&input, &[spec], &out).unwrap();
    let el = t.elapsed();
    assert!(el.as_secs_f32() < 10.0, "create 45k ký tự mất {el:?} (O(n²)?)");
}

// ---------------------------------------------------------------- flatten + password

fn annot_subtypes(path: &Path) -> Vec<String> {
    let doc = Document::load(path).unwrap();
    let mut v = Vec::new();
    for (_, pid) in doc.get_pages() {
        let p = doc.get_dictionary(pid).unwrap();
        let annots: Vec<Object> = match p.get(b"Annots") {
            Ok(Object::Array(a)) => a.clone(),
            Ok(Object::Reference(r)) => doc.get_object(*r).unwrap().as_array().unwrap().clone(),
            _ => vec![],
        };
        for a in annots {
            let d = match &a {
                Object::Reference(r) => doc.get_dictionary(*r).unwrap(),
                Object::Dictionary(d) => d,
                _ => continue,
            };
            v.push(String::from_utf8_lossy(d.get(b"Subtype").and_then(|o| o.as_name()).unwrap_or(b"?")).into_owned());
        }
    }
    v
}

/// Form có 1 widget có giá trị + Link + Highlight + ghi chú Text.
fn form_with_annots(path: &Path) {
    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let page_id = doc.new_object_id();
    let r = |a: [i64; 4]| Object::Array(a.iter().map(|x| Object::Integer(*x)).collect());
    let ap = doc.add_object(lopdf::Stream::new(
        dictionary! { "Type" => "XObject", "Subtype" => "Form", "BBox" => r([0, 0, 200, 20]) },
        b"0 0 1 rg 0 0 200 20 re f".to_vec(),
    ));
    let widget = doc.add_object(dictionary! {
        "Type" => "Annot", "Subtype" => "Widget", "FT" => "Tx", "T" => Object::string_literal("f1"),
        "V" => Object::string_literal("hello"), "Rect" => r([100, 100, 300, 120]), "F" => 4,
        "P" => page_id, "AP" => dictionary! { "N" => ap },
    });
    let link = doc.add_object(dictionary! {
        "Type" => "Annot", "Subtype" => "Link", "Rect" => r([50, 500, 200, 520]),
        "A" => dictionary! { "S" => "URI", "URI" => Object::string_literal("https://example.com/") },
    });
    let note = doc.add_object(dictionary! {
        "Type" => "Annot", "Subtype" => "Text", "Rect" => r([20, 700, 40, 720]), "F" => 28,
        "Contents" => Object::string_literal("sticky"), "Name" => "Comment",
    });
    doc.objects.insert(page_id, Object::Dictionary(dictionary! {
        "Type" => "Page", "Parent" => pages_id, "MediaBox" => r([0, 0, 612, 792]),
        "Annots" => vec![link.into(), widget.into(), note.into()],
    }));
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => vec![page_id.into()], "Count" => 1 }),
    );
    let cat = doc.add_object(dictionary! {
        "Type" => "Catalog", "Pages" => pages_id,
        "AcroForm" => dictionary! { "Fields" => vec![widget.into()] },
    });
    doc.trailer.set("Root", cat);
    doc.save(path).unwrap();
}

fn pdfium() -> pdfium_render::prelude::Pdfium {
    if std::env::var("FOFREEXIT_PDFIUM_PATH").is_err() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..").join("..").canonicalize().unwrap();
        std::env::set_var("FOFREEXIT_PDFIUM_PATH", root);
    }
    ff_engine::bind_pdfium().expect("nạp PDFium")
}

/// Đường có mật khẩu mở tài liệu phải giữ Link/ghi chú y như đường không mật khẩu.
#[test]
fn flatten_form_with_password_keeps_non_widget_annotations() {
    let dir = tmp_dir("flat_pw");
    let plain = dir.join("plain.pdf");
    let enc = dir.join("enc.pdf");
    let out = dir.join("out.pdf");
    form_with_annots(&plain);
    ff_engine::qpdf::encrypt_with_password(&plain, &enc, "user-pw", "owner-pw").unwrap();
    let pdf = pdfium();
    // Đối chứng: không mật khẩu → giữ Link + Text, bỏ Widget.
    let out_plain = dir.join("out_plain.pdf");
    ff_engine::flatten_form(&pdf, &plain, &out_plain, None).unwrap();
    let s = annot_subtypes(&out_plain);
    assert!(s.contains(&"Link".to_string()) && s.contains(&"Text".to_string()) && !s.contains(&"Widget".to_string()), "{s:?}");

    ff_engine::flatten_form(&pdf, &enc, &out, Some("user-pw")).unwrap();
    // Mở kết quả (bản giải mã qua qpdf nếu còn mã hoá) để kiểm.
    let dec = dir.join("dec.pdf");
    ff_engine::qpdf::decrypt_remove_password(&out, "user-pw", &dec).unwrap();
    let s = annot_subtypes(&dec);
    assert!(s.contains(&"Link".to_string()), "mất Link ở đường mật khẩu: {s:?}");
    assert!(s.contains(&"Text".to_string()), "mất ghi chú ở đường mật khẩu: {s:?}");
    assert!(!s.contains(&"Widget".to_string()), "widget phải bị làm phẳng: {s:?}");
}

/// Kết quả vẫn mã hoá y như tệp gốc (không rơi bản rõ), không để tệp tạm.
#[test]
fn flatten_form_with_password_output_stays_encrypted() {
    let dir = tmp_dir("flat_pw_enc");
    let plain = dir.join("plain.pdf");
    let enc = dir.join("enc.pdf");
    let out = dir.join("out.pdf");
    form_with_annots(&plain);
    ff_engine::qpdf::encrypt_with_password(&plain, &enc, "user-pw", "owner-pw").unwrap();
    ff_engine::flatten_form(&pdfium(), &enc, &out, Some("user-pw")).unwrap();
    let dec = dir.join("dec.pdf");
    assert!(ff_engine::qpdf::decrypt_remove_password(&out, "", &dec).is_err(), "kết quả phải đòi mật khẩu");
    assert!(ff_engine::qpdf::decrypt_remove_password(&out, "wrong", &dec).is_err());
    ff_engine::qpdf::decrypt_remove_password(&out, "user-pw", &dec).expect("đúng mật khẩu mở được");
    ff_engine::qpdf::decrypt_remove_password(&out, "owner-pw", &dec).expect("mật khẩu chủ vẫn mở được");
    let leftovers: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.ends_with(".tmp"))
        .collect();
    assert!(leftovers.is_empty(), "còn tệp tạm: {leftovers:?}");
}

/// Sai mật khẩu vẫn báo lỗi (không âm thầm ra tệp rỗng/rõ).
#[test]
fn flatten_form_with_wrong_password_errors() {
    let dir = tmp_dir("flat_pw_bad");
    let plain = dir.join("plain.pdf");
    let enc = dir.join("enc.pdf");
    form_with_annots(&plain);
    ff_engine::qpdf::encrypt_with_password(&plain, &enc, "user-pw", "owner-pw").unwrap();
    let out = dir.join("out.pdf");
    assert!(ff_engine::flatten_form(&pdfium(), &enc, &out, Some("nope")).is_err());
}
