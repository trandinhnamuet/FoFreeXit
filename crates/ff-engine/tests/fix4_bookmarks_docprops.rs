//! Vòng sửa 4: bookmark giữ action lạ (Named/JavaScript/GoToR/Launch) khi UI
//! lưu lại cây; docprops giữ XMP UTF-16 + cỡ trang theo /Rotate.

use std::path::{Path, PathBuf};

use ff_engine::Bookmark;
use lopdf::{dictionary, Dictionary, Document, Object, Stream, StringFormat};

fn tmp_dir(name: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("ff_fix4_{name}"));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).unwrap();
    p
}

/// PDF 2 trang; `extra` cho phép sửa doc trước khi lưu (thêm outline/XMP…);
/// `rotate` = /Rotate của trang 1 (đặt trên /Pages để thử kế thừa nếu `inherit`).
fn build_pdf(path: &Path, extra: impl FnOnce(&mut Document, lopdf::ObjectId, lopdf::ObjectId)) {
    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let mut kids = Vec::new();
    for _ in 0..2 {
        let pid = doc.add_object(dictionary! {
            "Type" => "Page", "Parent" => pages_id,
            "MediaBox" => vec![0.into(), 0.into(), 200.into(), 300.into()],
        });
        kids.push(Object::Reference(pid));
    }
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => kids, "Count" => 2 }),
    );
    let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", catalog);
    extra(&mut doc, catalog, pages_id);
    doc.save(path).unwrap();
}

fn outline_actions(path: &Path) -> Vec<Dictionary> {
    let doc = Document::load(path).unwrap();
    let cat = doc.catalog().unwrap();
    let root = doc.get_dictionary(cat.get(b"Outlines").unwrap().as_reference().unwrap()).unwrap();
    let mut cur = root.get(b"First").ok().and_then(|o| o.as_reference().ok());
    let mut out = Vec::new();
    while let Some(id) = cur {
        let d = doc.get_dictionary(id).unwrap();
        let a = match d.get(b"A") {
            Ok(Object::Reference(r)) => doc.get_dictionary(*r).unwrap().clone(),
            Ok(Object::Dictionary(a)) => a.clone(),
            _ => Dictionary::new(),
        };
        out.push(a);
        cur = d.get(b"Next").ok().and_then(|o| o.as_reference().ok());
    }
    out
}

fn name<'a>(d: &'a Dictionary, k: &[u8]) -> &'a [u8] {
    d.get(k).and_then(|o| o.as_name()).unwrap_or(b"")
}

#[test]
fn outline_keeps_named_js_gotor_launch_actions_on_roundtrip() {
    let dir = tmp_dir("bm_actions");
    let input = dir.join("in.pdf");
    let output = dir.join("out.pdf");
    build_pdf(&input, |doc, cat, _| {
        let js_stream = doc.add_object(Stream::new(dictionary! {}, b"app.alert('stream js');".to_vec()));
        let mk = |title: &str, action: Dictionary| {
            dictionary! { "Title" => Object::string_literal(title), "A" => action }
        };
        let items = vec![
            mk("named", dictionary! { "S" => "Named", "N" => "NextPage" }),
            mk("js", dictionary! { "S" => "JavaScript", "JS" => Object::string_literal("app.alert('hi')") }),
            mk("gotor", dictionary! {
                "S" => "GoToR", "NewWindow" => true,
                "F" => dictionary! { "Type" => "Filespec", "F" => Object::string_literal("other.pdf"),
                                     "UF" => Object::string_literal("other.pdf") },
                "D" => vec![Object::Integer(2), Object::Name(b"Fit".to_vec())],
            }),
            mk("launch", dictionary! { "S" => "Launch", "F" => Object::string_literal("calc.exe") }),
            mk("jsstream", dictionary! { "S" => "JavaScript", "JS" => Object::Reference(js_stream) }),
        ];
        let root_id = doc.new_object_id();
        let ids: Vec<_> = items.iter().map(|_| doc.new_object_id()).collect();
        for (i, mut it) in items.into_iter().enumerate() {
            it.set("Parent", Object::Reference(root_id));
            if i > 0 {
                it.set("Prev", Object::Reference(ids[i - 1]));
            }
            if i + 1 < ids.len() {
                it.set("Next", Object::Reference(ids[i + 1]));
            }
            doc.objects.insert(ids[i], Object::Dictionary(it));
        }
        doc.objects.insert(root_id, Object::Dictionary(dictionary! {
            "Type" => "Outlines", "First" => ids[0], "Last" => *ids.last().unwrap(), "Count" => ids.len() as i64,
        }));
        doc.get_object_mut(cat).unwrap().as_dict_mut().unwrap().set("Outlines", Object::Reference(root_id));
    });

    // UI: đọc cây rồi lưu lại y nguyên.
    let tree = ff_engine::get_outline(&input).unwrap();
    assert_eq!(tree.len(), 5);
    ff_engine::set_outline(&input, &output, &tree).unwrap();

    let acts = outline_actions(&output);
    assert_eq!(acts.len(), 5);
    assert_eq!(name(&acts[0], b"S"), b"Named");
    assert_eq!(name(&acts[0], b"N"), b"NextPage");
    assert_eq!(name(&acts[1], b"S"), b"JavaScript");
    assert_eq!(acts[1].get(b"JS").unwrap().as_str().unwrap(), b"app.alert('hi')");
    assert_eq!(name(&acts[2], b"S"), b"GoToR");
    assert_eq!(acts[2].get(b"NewWindow").unwrap().as_bool().unwrap(), true);
    let f = acts[2].get(b"F").unwrap().as_dict().unwrap();
    assert_eq!(f.get(b"F").unwrap().as_str().unwrap(), b"other.pdf");
    let d = acts[2].get(b"D").unwrap().as_array().unwrap();
    assert_eq!(d[0].as_i64().unwrap(), 2);
    assert_eq!(name(&acts[3], b"S"), b"Launch");
    assert_eq!(acts[3].get(b"F").unwrap().as_str().unwrap(), b"calc.exe");
    assert_eq!(name(&acts[4], b"S"), b"JavaScript");
    assert_eq!(acts[4].get(b"JS").unwrap().as_str().unwrap(), b"app.alert('stream js');");

    // Người dùng đổi đích sang trang → action lạ KHÔNG được ghi đè lên đích mới.
    let mut edited = tree.clone();
    edited[0].page_index = Some(1);
    ff_engine::set_outline(&input, &output, &edited).unwrap();
    let acts = outline_actions(&output);
    assert!(acts[0].is_empty(), "đã đặt trang đích thì bỏ action Named cũ");
    let doc = Document::load(&output).unwrap();
    let cat = doc.catalog().unwrap();
    let root = doc.get_dictionary(cat.get(b"Outlines").unwrap().as_reference().unwrap()).unwrap();
    let first = doc.get_dictionary(root.get(b"First").unwrap().as_reference().unwrap()).unwrap();
    assert!(first.has(b"Dest"));
    let _ = (StringFormat::Literal, Bookmark::default());
}

// ---------------------------------------------------------------- docprops

const XMP_TEMPLATE: &str = "<?xpacket begin=\"\u{feff}\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\n\
<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\
<rdf:Description rdf:about=\"\" xmlns:pdfaid=\"http://www.aiim.org/pdfa/ns/id/\" pdfaid:part=\"1\" pdfaid:conformance=\"B\"/>\
<rdf:Description rdf:about=\"\" xmlns:xmp=\"http://ns.adobe.com/xap/1.0/\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\">\
<xmp:CreatorTool>MyTool</xmp:CreatorTool>\
<dc:title><rdf:Alt><rdf:li xml:lang=\"x-default\">Old</rdf:li></rdf:Alt></dc:title>\
</rdf:Description></rdf:RDF></x:xmpmeta>\n<?xpacket end=\"w\"?>";

fn utf16(s: &str, be: bool) -> Vec<u8> {
    let mut v = if be { vec![0xFE, 0xFF] } else { vec![0xFF, 0xFE] };
    for u in s.encode_utf16() {
        v.extend_from_slice(&if be { u.to_be_bytes() } else { u.to_le_bytes() });
    }
    v
}

fn decode_xmp(bytes: &[u8]) -> (String, &'static str) {
    if bytes.starts_with(&[0xFE, 0xFF]) || bytes.starts_with(&[0xFF, 0xFE]) {
        let be = bytes[0] == 0xFE;
        let u: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|c| if be { u16::from_be_bytes([c[0], c[1]]) } else { u16::from_le_bytes([c[0], c[1]]) })
            .collect();
        (String::from_utf16_lossy(&u), if be { "be" } else { "le" })
    } else {
        (String::from_utf8_lossy(bytes).into_owned(), "utf8")
    }
}

fn xmp_pdf(path: &Path, bytes: Vec<u8>) {
    build_pdf(path, |doc, cat, _| {
        let m = doc.add_object(Stream::new(
            dictionary! { "Type" => "Metadata", "Subtype" => "XML" },
            bytes,
        ).with_compression(false));
        doc.get_object_mut(cat).unwrap().as_dict_mut().unwrap().set("Metadata", Object::Reference(m));
    });
}

fn raw_xmp(path: &Path) -> Vec<u8> {
    let doc = Document::load(path).unwrap();
    let cat = doc.catalog().unwrap();
    let m = cat.get(b"Metadata").unwrap().as_reference().unwrap();
    match doc.get_object(m).unwrap() {
        Object::Stream(s) => s.decompressed_content().unwrap_or_else(|_| s.content.clone()),
        _ => panic!("Metadata không phải stream"),
    }
}

fn xmp_keeps_other_data(name: &str, bytes: Vec<u8>, enc: &str) {
    let dir = tmp_dir(name);
    let input = dir.join("in.pdf");
    let output = dir.join("out.pdf");
    xmp_pdf(&input, bytes);
    // Đọc XMP gốc phải ra "Old" dù mã hoá UTF-16.
    let f = ff_engine::docprops::read_xmp_fields(&input).unwrap().expect("có XMP");
    assert_eq!(f.0, "Old", "đọc title từ XMP {enc}");

    let upd = ff_engine::docprops::DocPropsUpdate { title: Some("Tiêu đề mới".into()), ..Default::default() };
    ff_engine::docprops::write_properties(&input, &output, &upd).unwrap();
    let (xml, got_enc) = decode_xmp(&raw_xmp(&output));
    assert_eq!(got_enc, enc, "giữ nguyên bộ mã hoá XMP");
    assert!(xml.contains("pdfaid:part=\"1\""), "mất pdfaid: {xml}");
    assert!(xml.contains("MyTool"), "mất xmp:CreatorTool: {xml}");
    assert!(xml.contains("Tiêu đề mới"), "thiếu title mới: {xml}");
    assert!(!xml.contains(">Old<"), "title cũ còn: {xml}");
}

#[test]
fn xmp_utf16be_other_properties_survive_title_edit() {
    xmp_keeps_other_data("xmp_be", utf16(XMP_TEMPLATE, true), "be");
}

#[test]
fn xmp_utf16le_other_properties_survive_title_edit() {
    xmp_keeps_other_data("xmp_le", utf16(XMP_TEMPLATE, false), "le");
}

#[test]
fn xmp_utf8_other_properties_survive_title_edit() {
    xmp_keeps_other_data("xmp_u8", XMP_TEMPLATE.as_bytes().to_vec(), "utf8");
}

#[test]
fn page_size_honours_rotate_direct_and_inherited() {
    let dir = tmp_dir("rot");
    // /Rotate 90 trên trang → rộng/cao đảo.
    let p1 = dir.join("r90.pdf");
    build_pdf(&p1, |doc, _, _| {
        let id = doc.get_pages().into_values().next().unwrap();
        doc.get_object_mut(id).unwrap().as_dict_mut().unwrap().set("Rotate", Object::Integer(90));
    });
    let p = ff_engine::docprops::read_properties(None, &p1, None).unwrap();
    assert_eq!((p.page_width, p.page_height), (300.0, 200.0));
    // /Rotate kế thừa từ /Pages, 270 và -90 cũng đảo.
    let p2 = dir.join("inh270.pdf");
    build_pdf(&p2, |doc, _, pages| {
        doc.get_object_mut(pages).unwrap().as_dict_mut().unwrap().set("Rotate", Object::Integer(270));
    });
    let p = ff_engine::docprops::read_properties(None, &p2, None).unwrap();
    assert_eq!((p.page_width, p.page_height), (300.0, 200.0));
    // 180 / 0 giữ nguyên.
    let p3 = dir.join("r180.pdf");
    build_pdf(&p3, |doc, _, pages| {
        doc.get_object_mut(pages).unwrap().as_dict_mut().unwrap().set("Rotate", Object::Integer(180));
    });
    let p = ff_engine::docprops::read_properties(None, &p3, None).unwrap();
    assert_eq!((p.page_width, p.page_height), (200.0, 300.0));
}
