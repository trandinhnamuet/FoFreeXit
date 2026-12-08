//! Hunt3: AcroForm — fill/flatten/list trên form dựng tay (widget xoay, cây field lạ, Unicode...).

use std::path::{Path, PathBuf};

use ff_engine::formx::FillValue;
use lopdf::{dictionary, Dictionary, Document, Object, ObjectId, Stream};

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

fn rect(r: [i64; 4]) -> Object {
    Object::Array(r.iter().map(|x| Object::Integer(*x)).collect())
}

fn ap_stream(doc: &mut Document, w: i64, h: i64, content: &str) -> ObjectId {
    let mut d = dictionary! { "Type" => "XObject", "Subtype" => "Form" };
    d.set("BBox", rect([0, 0, w, h]));
    doc.add_object(Stream::new(d, content.as_bytes().to_vec()))
}

struct Fx {
    doc: Document,
    pages_id: ObjectId,
    page_id: ObjectId,
    fields: Vec<Object>,
    annots: Vec<Object>,
}

fn fx_new(page_rotate: i64) -> Fx {
    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let cid = doc.add_object(Stream::new(dictionary! {}, b"0 g\n".to_vec()));
    let mut page = dictionary! {
        "Type" => "Page", "Parent" => pages_id, "MediaBox" => rect([0, 0, 612, 792]), "Contents" => cid, "Resources" => dictionary! {},
    };
    if page_rotate != 0 {
        page.set("Rotate", page_rotate);
    }
    let page_id = doc.add_object(page);
    Fx { doc, pages_id, page_id, fields: vec![], annots: vec![] }
}

fn fx_save(mut fx: Fx, path: &Path, acro_extra: Dictionary) {
    {
        let p = fx.doc.get_object_mut(fx.page_id).unwrap().as_dict_mut().unwrap();
        p.set("Annots", Object::Array(fx.annots.clone()));
    }
    fx.doc.objects.insert(
        fx.pages_id,
        Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => vec![fx.page_id.into()], "Count" => 1 }),
    );
    let helv = fx.doc.add_object(dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica" });
    let mut acro = dictionary! {
        "Fields" => Object::Array(fx.fields.clone()),
        "DA" => Object::string_literal("/Helv 0 Tf 0 g"),
        "DR" => dictionary! { "Font" => dictionary! { "Helv" => helv } },
    };
    for (k, v) in acro_extra.iter() {
        acro.set(k.clone(), v.clone());
    }
    let acro_id = fx.doc.add_object(acro);
    let cat = fx.doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => fx.pages_id, "AcroForm" => acro_id });
    fx.doc.trailer.set("Root", cat);
    fx.doc.save(path).unwrap();
}

fn all_stream_text(path: &Path) -> String {
    let doc = Document::load(path).unwrap();
    let mut s = String::new();
    for (_, o) in doc.objects.iter() {
        if let Object::Stream(st) = o {
            let data = st.decompressed_content().unwrap_or_else(|_| st.content.clone());
            s.push_str(&String::from_utf8_lossy(&data));
            s.push('\n');
        }
    }
    s
}

/// Text field widget xoay /MK /R 90 (trang landscape) có AP cũ "OLDVALUE": điền "NEWVALUE" phải
/// khiến hoặc AP mới chứa giá trị mới, hoặc NeedAppearances=true. Trước khi sửa: AP cũ giữ
/// nguyên, V đổi → viewer (PDFium/Foxit) vẫn hiển thị OLDVALUE.
#[test]
fn fill_rotated_widget_does_not_leave_stale_appearance() {
    let mut fx = fx_new(90);
    let ap = ap_stream(&mut fx.doc, 20, 200, "BT /Helv 10 Tf 2 2 Td (OLDVALUE) Tj ET");
    let field = fx.doc.add_object(dictionary! {
        "Type" => "Annot", "Subtype" => "Widget", "FT" => "Tx", "T" => Object::string_literal("f1"),
        "V" => Object::string_literal("OLDVALUE"),
        "Rect" => rect([100, 100, 120, 300]), "F" => 4, "P" => fx.page_id,
        "MK" => dictionary! { "R" => 90 },
        "AP" => dictionary! { "N" => ap },
    });
    fx.fields.push(field.into());
    fx.annots.push(field.into());
    let src = tmp("h3_form_rot_src.pdf");
    fx_save(fx, &src, Dictionary::new());
    let out = tmp("h3_form_rot_out.pdf");
    let n = ff_engine::formx::fill_form(&src, &[FillValue { name: "f1".into(), value: "NEWVALUE".into(), values: vec![] }], &out).unwrap();
    assert_eq!(n, 1);
    let doc = Document::load(&out).unwrap();
    let cat = doc.catalog().unwrap();
    let acro = doc.get_dictionary(cat.get(b"AcroForm").unwrap().as_reference().unwrap()).unwrap();
    let need = acro.get(b"NeedAppearances").and_then(|o| o.as_bool()).unwrap_or(false);
    let text = all_stream_text(&out);
    assert!(
        need || text.contains("NEWVALUE"),
        "AP còn giá trị CŨ và NeedAppearances không bật → giá trị mới không hiển thị (OLD in ap: {})",
        text.contains("OLDVALUE")
    );
}

fn annot_subtypes(path: &Path) -> Vec<String> {
    let doc = Document::load(path).unwrap();
    let mut v = Vec::new();
    for (_, pid) in doc.get_pages() {
        let p = doc.get_dictionary(pid).unwrap();
        let annots = match p.get(b"Annots") {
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
            v.push(String::from_utf8_lossy(d.get(b"Subtype").unwrap().as_name().unwrap()).into_owned());
        }
    }
    v
}

/// "Flatten form" chỉ được làm phẳng FIELD; link / chú thích (highlight, ghi chú) phải còn nguyên.
#[test]
fn flatten_form_keeps_links_and_markup_annotations() {
    let mut fx = fx_new(0);
    let ap = ap_stream(&mut fx.doc, 200, 20, "BT /Helv 10 Tf 2 5 Td (hello) Tj ET");
    let field = fx.doc.add_object(dictionary! {
        "Type" => "Annot", "Subtype" => "Widget", "FT" => "Tx", "T" => Object::string_literal("f1"),
        "V" => Object::string_literal("hello"), "Rect" => rect([100, 100, 300, 120]), "F" => 4,
        "P" => fx.page_id, "AP" => dictionary! { "N" => ap },
    });
    let link = fx.doc.add_object(dictionary! {
        "Type" => "Annot", "Subtype" => "Link", "Rect" => rect([50, 500, 200, 520]),
        "Border" => vec![0.into(), 0.into(), 0.into()],
        "A" => dictionary! { "S" => "URI", "URI" => Object::string_literal("https://example.com/") },
    });
    let hap = ap_stream(&mut fx.doc, 100, 20, "1 1 0 rg 0 0 100 20 re f");
    let hl = fx.doc.add_object(dictionary! {
        "Type" => "Annot", "Subtype" => "Highlight", "Rect" => rect([50, 600, 150, 620]),
        "QuadPoints" => vec![50.into(), 620.into(), 150.into(), 620.into(), 50.into(), 600.into(), 150.into(), 600.into()],
        "C" => vec![1.into(), 1.into(), 0.into()], "F" => 4, "Contents" => Object::string_literal("note"),
        "AP" => dictionary! { "N" => hap },
    });
    let note = fx.doc.add_object(dictionary! {
        "Type" => "Annot", "Subtype" => "Text", "Rect" => rect([20, 700, 40, 720]), "F" => 28,
        "Contents" => Object::string_literal("sticky"), "Name" => "Comment",
    });
    for id in [link, hl, note] {
        fx.annots.push(id.into());
    }
    fx.fields.push(field.into());
    fx.annots.push(field.into());
    let src = tmp("h3_flat_src.pdf");
    fx_save(fx, &src, Dictionary::new());
    let pdf = pdfium();
    let out = tmp("h3_flat_out.pdf");
    ff_engine::flatten_form(&pdf, &src, &out, None).unwrap();
    let subs = annot_subtypes(&out);
    assert!(subs.iter().any(|s| s == "Link"), "Link annotation bị mất sau flatten form: {subs:?}");
    assert!(subs.iter().any(|s| s == "Highlight"), "Highlight bị mất/làm phẳng sau flatten form: {subs:?}");
    assert!(subs.iter().any(|s| s == "Text"), "Sticky note bị mất sau flatten form: {subs:?}");
    assert!(!subs.iter().any(|s| s == "Widget"), "widget phải bị làm phẳng: {subs:?}");
}

/// Cây field có vòng /Kids (file hỏng) không được làm sập tiến trình (stack overflow).
#[test]
fn list_form_fields_survives_kids_cycle() {
    let mut fx = fx_new(0);
    let id = fx.doc.new_object_id();
    fx.doc.objects.insert(id, Object::Dictionary(dictionary! {
        "T" => Object::string_literal("loop"), "FT" => "Tx", "Kids" => vec![id.into()],
    }));
    fx.fields.push(id.into());
    let src = tmp("h3_form_cycle.pdf");
    fx_save(fx, &src, Dictionary::new());
    let r = ff_engine::list_form_fields(&src);
    assert!(r.is_ok());
}

#[test]
fn list_form_fields_survives_parent_cycle() {
    let mut fx = fx_new(0);
    let a = fx.doc.new_object_id();
    let b = fx.doc.new_object_id();
    fx.doc.objects.insert(a, Object::Dictionary(dictionary! {
        "T" => Object::string_literal("a"), "Parent" => b, "Subtype" => "Widget", "Rect" => rect([0, 0, 10, 10]),
    }));
    fx.doc.objects.insert(b, Object::Dictionary(dictionary! { "T" => Object::string_literal("b"), "Parent" => a, "Kids" => vec![a.into()] }));
    fx.fields.push(b.into());
    fx.annots.push(a.into());
    let src = tmp("h3_form_pcycle.pdf");
    fx_save(fx, &src, Dictionary::new());
    let _ = ff_engine::list_form_fields(&src);
    let _ = ff_engine::list_widgets(&src);
}

fn qpdf_check(p: &Path) -> String {
    let q = std::env::var("FOFREEXIT_QPDF_PATH").unwrap_or_else(|_| "qpdf".into());
    let o = std::process::Command::new(q).arg("--check").arg(p).output().unwrap();
    format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr))
}

fn text_field(fx: &mut Fx, name: &str, r: [i64; 4], extra: Dictionary) -> ObjectId {
    let mut d = dictionary! {
        "Type" => "Annot", "Subtype" => "Widget", "FT" => "Tx", "T" => Object::string_literal(name),
        "Rect" => rect(r), "F" => 4, "P" => fx.page_id,
        "MK" => dictionary! { "BC" => vec![0.into(), 0.into(), 0.into()] },
    };
    for (k, v) in extra.iter() {
        d.set(k.clone(), v.clone());
    }
    let id = fx.doc.add_object(d);
    fx.fields.push(id.into());
    fx.annots.push(id.into());
    id
}

/// Điền tiếng Việt (nhiều dòng, DA có màu trước font) rồi flatten: chữ phải còn trong trang.
#[test]
fn vietnamese_fill_then_flatten_keeps_text() {
    let mut fx = fx_new(0);
    text_field(&mut fx, "ten", [100, 700, 400, 720], dictionary! { "DA" => Object::string_literal("0 0 1 rg /Helv 12 Tf") });
    text_field(
        &mut fx,
        "ghichu",
        [100, 500, 400, 650],
        dictionary! { "Ff" => 4096, "DA" => Object::string_literal("/Helv 0 Tf 0 g") },
    );
    text_field(&mut fx, "ma", [100, 400, 300, 420], dictionary! { "Ff" => 1 << 24, "MaxLen" => 6 });
    let src = tmp("h3_vn_src.pdf");
    fx_save(fx, &src, Dictionary::new());
    let filled = tmp("h3_vn_filled.pdf");
    let vals = vec![
        FillValue { name: "ten".into(), value: "Nguyễn Thị Hồng Ánh".into(), values: vec![] },
        FillValue { name: "ghichu".into(), value: "Dòng một\nDòng hai: Việt Nam\r\nDòng ba".into(), values: vec![] },
        FillValue { name: "ma".into(), value: "ABC123XYZ".into(), values: vec![] },
    ];
    let n = ff_engine::formx::fill_form(&src, &vals, &filled).unwrap();
    assert_eq!(n, 3);
    let fields = ff_engine::list_form_fields(&filled).unwrap();
    let get = |n: &str| fields.iter().find(|f| f.name == n).unwrap().value.clone().unwrap_or_default();
    assert_eq!(get("ten"), "Nguyễn Thị Hồng Ánh");
    assert_eq!(get("ghichu"), "Dòng một\nDòng hai: Việt Nam\r\nDòng ba");
    assert_eq!(get("ma"), "ABC123");
    let chk = qpdf_check(&filled);
    assert!(chk.contains("No syntax or stream encoding errors"), "{chk}");

    let pdf = pdfium();
    let flat = tmp("h3_vn_flat.pdf");
    ff_engine::flatten_form(&pdf, &filled, &flat, None).unwrap();
    let t = ff_engine::extract_text(&pdf, &flat, 0, None).unwrap();
    assert!(t.contains("Nguyễn Thị Hồng Ánh"), "mất tên sau flatten: {t:?}");
    assert!(t.contains("Việt Nam"), "mất ghi chú sau flatten: {t:?}");
    assert!(t.contains("A B C 1 2 3") && !t.contains('X'), "{t:?}");
    let chk = qpdf_check(&flat);
    assert!(chk.contains("No syntax or stream encoding errors"), "{chk}");
}

/// DA với cỡ chữ 0 (auto) + giá trị rất dài + giá trị rỗng + ký tự điều khiển / emoji không panic.
#[test]
fn odd_values_do_not_panic() {
    let mut fx = fx_new(0);
    text_field(&mut fx, "a", [100, 700, 400, 720], Dictionary::new());
    text_field(&mut fx, "b", [100, 600, 400, 620], dictionary! { "Ff" => 4096 });
    text_field(&mut fx, "c", [100, 500, 120, 520], dictionary! { "Ff" => 1 << 24, "MaxLen" => 3 });
    let src = tmp("h3_odd_src.pdf");
    fx_save(fx, &src, Dictionary::new());
    let out = tmp("h3_odd_out.pdf");
    let long = "x".repeat(200_000);
    let vals = vec![
        FillValue { name: "a".into(), value: format!("{long}\u{0}\u{7}\u{1F600} 😀 العربية"), values: vec![] },
        FillValue { name: "b".into(), value: format!("{}\n", "dòng dài ".repeat(400)), values: vec![] },
        FillValue { name: "c".into(), value: "\u{1F600}\u{1F600}\u{1F600}\u{1F600}".into(), values: vec![] },
    ];
    let t0 = std::time::Instant::now();
    ff_engine::formx::fill_form(&src, &vals, &out).unwrap();
    eprintln!("fill {:?}", t0.elapsed());
    let pdf = pdfium();
    ff_engine::render::render_page(&pdf, &out, 0, 300, None).unwrap();
    eprintln!("render {:?}", t0.elapsed());
    let chk = qpdf_check(&out);
    assert!(chk.contains("No syntax or stream encoding errors"), "{chk}");
    ff_engine::flatten_form(&pdf, &out, &tmp("h3_odd_flat.pdf"), None).unwrap();
    eprintln!("flatten {:?}", t0.elapsed());
}


fn btn_widget(fx: &mut Fx, r: [i64; 4], on: &str, parent: Option<ObjectId>, name: Option<&str>, ff: i64, as_state: &str) -> ObjectId {
    let on_ap = ap_stream(&mut fx.doc, 20, 20, "0 0 1 rg 2 2 16 16 re f");
    let off_ap = ap_stream(&mut fx.doc, 20, 20, "");
    let mut d = dictionary! {
        "Type" => "Annot", "Subtype" => "Widget", "Rect" => rect(r), "F" => 4, "P" => fx.page_id,
        "AS" => Object::Name(as_state.as_bytes().to_vec()),
        "AP" => dictionary! { "N" => Object::Dictionary({
            let mut n = Dictionary::new(); n.set(on.as_bytes().to_vec(), on_ap); n.set("Off", off_ap); n }) },
    };
    if let Some(p) = parent {
        d.set("Parent", p);
    } else {
        d.set("FT", "Btn");
        d.set("Ff", ff);
    }
    if let Some(n) = name {
        d.set("T", Object::string_literal(n));
    }
    let id = fx.doc.add_object(d);
    fx.annots.push(id.into());
    id
}

#[test]
fn radio_and_checkbox_fill_states() {
    let mut fx = fx_new(0);
    // radio group: parent field + 3 widget kids
    let parent = fx.doc.new_object_id();
    let k1 = btn_widget(&mut fx, [50, 700, 70, 720], "A", Some(parent), None, 0, "Off");
    let k2 = btn_widget(&mut fx, [50, 650, 70, 670], "B", Some(parent), None, 0, "Off");
    let k3 = btn_widget(&mut fx, [50, 600, 70, 620], "C", Some(parent), None, 0, "C");
    fx.doc.objects.insert(parent, Object::Dictionary(dictionary! {
        "FT" => "Btn", "Ff" => (1 << 15) | (1 << 14), "T" => Object::string_literal("grp"),
        "V" => "C", "Kids" => vec![k1.into(), k2.into(), k3.into()],
    }));
    fx.fields.push(parent.into());
    // checkbox with unusual on-state
    let cb = btn_widget(&mut fx, [150, 700, 170, 720], "Ja", None, Some("cb"), 0, "Off");
    fx.fields.push(cb.into());
    let src = tmp("h3_btn_src.pdf");
    fx_save(fx, &src, Dictionary::new());
    let out = tmp("h3_btn_out.pdf");
    let vals = vec![
        ff_engine::FieldValue { name: "grp".into(), value: "B".into() },
        ff_engine::FieldValue { name: "cb".into(), value: "true".into() },
    ];
    let n = ff_engine::fill_form_fields(&src, &vals, &out).unwrap();
    assert_eq!(n, 2);
    let fields = ff_engine::list_form_fields(&out).unwrap();
    let grp = fields.iter().find(|f| f.name == "grp").unwrap();
    assert_eq!(grp.value.as_deref(), Some("B"));
    let cbf = fields.iter().find(|f| f.name == "cb").unwrap();
    assert_eq!(cbf.value.as_deref(), Some("Ja"));
    // AS của từng widget
    let doc = Document::load(&out).unwrap();
    let mut states = vec![];
    for (_, o) in doc.objects.iter() {
        if let Object::Dictionary(d) = o {
            if d.get(b"Subtype").and_then(|o| o.as_name()).ok() == Some(b"Widget") {
                let r = d.get(b"Rect").unwrap().as_array().unwrap();
                let y = r[1].as_i64().unwrap_or(r[1].as_float().unwrap_or(0.0) as i64);
                let x = r[0].as_i64().unwrap_or(r[0].as_float().unwrap_or(0.0) as i64);
                states.push((x, y, String::from_utf8_lossy(d.get(b"AS").unwrap().as_name().unwrap()).into_owned()));
            }
        }
    }
    states.sort();
    assert_eq!(
        states,
        vec![(50, 600, "Off".into()), (50, 650, "B".into()), (50, 700, "Off".into()), (150, 700, "Ja".into())],
        "{states:?}"
    );
    // và bỏ chọn
    let out2 = tmp("h3_btn_out2.pdf");
    ff_engine::fill_form_fields(&out, &[ff_engine::FieldValue { name: "cb".into(), value: "off".into() }], &out2).unwrap();
    let fields = ff_engine::list_form_fields(&out2).unwrap();
    assert_eq!(fields.iter().find(|f| f.name == "cb").unwrap().value.as_deref(), Some("Off"));
    let chk = qpdf_check(&out2);
    assert!(chk.contains("No syntax or stream encoding errors"), "{chk}");
}

/// Widget /MK /R 90 trên trang /Rotate 90: sau khi điền, chữ phải hiện ĐỨNG (ngang) trong ô hiển thị.
#[test]
fn rotated_widget_ap_renders_upright_text() {
    for rotate in [90i64, 180, 270] {
        let mut fx = fx_new(rotate);
        // Ô hiển thị 200x20 ở (100..300, 100..120) tính từ trái-dưới màn hình → quy về user-space.
        let (rx, ry) = match rotate {
            // trang 612x792, hiển thị rộng (90/270) 792 x 612
            90 => ([100, 100, 120, 300], 0),  // u∈[100,120] (display y từ trên), v∈[100,300]
            180 => ([312, 672, 512, 692], 0),
            _ => ([492, 492, 512, 692], 0),
        };
        let _ = ry;
        let ap = ap_stream(&mut fx.doc, 20, 200, "");
        let field = fx.doc.add_object(dictionary! {
            "Type" => "Annot", "Subtype" => "Widget", "FT" => "Tx", "T" => Object::string_literal("f1"),
            "Rect" => rect(rx), "F" => 4, "P" => fx.page_id,
            "MK" => dictionary! { "R" => rotate },
            "DA" => Object::string_literal("/Helv 14 Tf 0 g"),
            "AP" => dictionary! { "N" => ap },
        });
        fx.fields.push(field.into());
        fx.annots.push(field.into());
        let src = tmp("h3_form_rot2_src.pdf");
        fx_save(fx, &src, Dictionary::new());
        let out = tmp("h3_form_rot2_out.pdf");
        ff_engine::formx::fill_form(&src, &[FillValue { name: "f1".into(), value: "NEWVALUE".into(), values: vec![] }], &out).unwrap();
        let pdf = pdfium();
        let img = ff_engine::render::render_page(&pdf, &out, 0, if rotate == 180 { 612 } else { 792 }, None).unwrap().image.to_rgba8();
        let (mut x0, mut y0, mut x1, mut y1, mut n) = (u32::MAX, u32::MAX, 0u32, 0u32, 0);
        for (x, y, p) in img.enumerate_pixels() {
            if p.0[0] < 100 && p.0[1] < 100 && p.0[2] < 100 {
                x0 = x0.min(x);
                y0 = y0.min(y);
                x1 = x1.max(x);
                y1 = y1.max(y);
                n += 1;
            }
        }
        assert!(n > 20, "rotate {rotate}: không thấy chữ nào (n={n})");
        assert!(x1 - x0 > 2 * (y1 - y0), "rotate {rotate}: chữ phải nằm ngang, được bbox {}x{}", x1 - x0, y1 - y0);
    }
}

/// Tạo field mới trên trang /Rotate 90 → widget có /MK /R 90 và chữ điền hiện ngang.
#[test]
fn created_field_on_rotated_page_gets_mk_rotation() {
    let fx = fx_new(90);
    let src = tmp("h3_form_create_rot_src.pdf");
    fx_save(fx, &src, Dictionary::new());
    let out = tmp("h3_form_create_rot_out.pdf");
    let spec = ff_engine::formx::FieldSpec {
        name: "nf".into(),
        rect: [100.0, 100.0, 120.0, 300.0],
        value: "CREATED".into(),
        font_size: 14.0,
        ..Default::default()
    };
    ff_engine::formx::create_fields(&src, &[spec], &out).unwrap();
    let ws = ff_engine::formx::list_widgets(&out).unwrap();
    assert_eq!(ws.len(), 1);
    let doc = Document::load(&out).unwrap();
    let mut found = false;
    for (_, o) in doc.objects.iter() {
        if let Object::Dictionary(d) = o {
            if d.get(b"Subtype").and_then(|o| o.as_name()).ok() == Some(b"Widget") {
                let mk = d.get(b"MK").unwrap().as_dict().unwrap();
                assert_eq!(mk.get(b"R").unwrap().as_i64().unwrap(), 90);
                found = true;
            }
        }
    }
    assert!(found);
    let pdf = pdfium();
    let img = ff_engine::render::render_page(&pdf, &out, 0, 792, None).unwrap().image.to_rgba8();
    let (mut x0, mut y0, mut x1, mut y1, mut n) = (u32::MAX, u32::MAX, 0u32, 0u32, 0);
    for (x, y, p) in img.enumerate_pixels() {
        if p.0[0] < 100 && p.0[1] < 100 && p.0[2] < 100 {
            x0 = x0.min(x); y0 = y0.min(y); x1 = x1.max(x); y1 = y1.max(y); n += 1;
        }
    }
    assert!(n > 20, "không thấy chữ (n={n})");
    // viền đen của ô (200x20) cũng tính: bbox phải rộng hơn cao nhiều
    assert!(x1 - x0 > 5 * (y1 - y0), "bbox {}x{}", x1 - x0, y1 - y0);
}
