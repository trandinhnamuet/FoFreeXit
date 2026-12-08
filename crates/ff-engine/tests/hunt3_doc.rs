//! Hunt3: bookmarks / docprops / optimize / create_from_text trên PDF dựng tay.

use std::path::{Path, PathBuf};

use ff_engine::{Bookmark, DocPropsUpdate};
use lopdf::{dictionary, Document, Object, ObjectId, Stream, StringFormat};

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
fn qpdf_check(p: &Path) -> String {
    let q = std::env::var("FOFREEXIT_QPDF_PATH").unwrap_or_else(|_| "qpdf".into());
    let o = std::process::Command::new(q).arg("--check").arg(p).output().unwrap();
    format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr))
}
fn rect(r: [i64; 4]) -> Object {
    Object::Array(r.iter().map(|x| Object::Integer(*x)).collect())
}

/// PDF n trang, có /Names /Dests, /OCProperties, /PageLabels, /Metadata XMP và /Info.
fn make_pdf(path: &Path, n: usize, xmp: Option<&str>) -> Vec<ObjectId> {
    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let font = doc.add_object(dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica" });
    let mut kids = vec![];
    let mut ids = vec![];
    for i in 0..n {
        let c = doc.add_object(Stream::new(dictionary! {}, format!("BT /F1 18 Tf 72 700 Td (Page number {}) Tj ET", i + 1).into_bytes()));
        let p = doc.add_object(dictionary! {
            "Type" => "Page", "Parent" => pages_id, "MediaBox" => rect([0, 0, 612, 792]), "Contents" => c,
            "Resources" => dictionary! { "Font" => dictionary! { "F1" => font } },
        });
        kids.push(Object::Reference(p));
        ids.push(p);
    }
    doc.objects.insert(pages_id, Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => kids, "Count" => n as i64 }));
    let ocg = doc.add_object(dictionary! { "Type" => "OCG", "Name" => Object::string_literal("Layer1") });
    let mut cat = dictionary! {
        "Type" => "Catalog", "Pages" => pages_id,
        "Names" => dictionary! { "Dests" => dictionary! { "Names" => vec![
            Object::string_literal("chap2"), Object::Array(vec![ids[n - 1].into(), Object::Name(b"Fit".to_vec())]) ] } },
        "OCProperties" => dictionary! { "OCGs" => vec![ocg.into()], "D" => dictionary! { "ON" => vec![ocg.into()] } },
        "PageLabels" => dictionary! { "Nums" => vec![0.into(), dictionary! { "S" => "r" }.into()] },
    };
    if let Some(x) = xmp {
        let m = doc.add_object(Stream::new(dictionary! { "Type" => "Metadata", "Subtype" => "XML" }, x.as_bytes().to_vec()).with_compression(false));
        cat.set("Metadata", m);
    }
    let cat = doc.add_object(cat);
    doc.trailer.set("Root", cat);
    let info = doc.add_object(dictionary! { "Title" => Object::string_literal("Old"), "Author" => Object::string_literal("Someone") });
    doc.trailer.set("Info", info);
    doc.save(path).unwrap();
    ids
}

fn find_bm<'a>(v: &'a [Bookmark], title: &str) -> Option<&'a Bookmark> {
    for b in v {
        if b.title == title {
            return Some(b);
        }
        if let Some(x) = find_bm(&b.children, title) {
            return Some(x);
        }
    }
    None
}

#[test]
fn bookmarks_roundtrip_preserves_catalog_features() {
    let src = tmp("h3_bm_src.pdf");
    make_pdf(&src, 3, None);
    let mut a = Bookmark::to_page("Chương 1: Tổng quan — Việt Nam 😀", 0);
    a.open = true;
    a.bold = true;
    a.color = Some([200, 10, 10]);
    let mut a1 = Bookmark::to_page("1.1 \"Quoted\" (paren) \\ back", 1);
    a1.fit = true;
    a1.children = vec![Bookmark::to_page("1.1.1 sâu", 2)];
    a.children = vec![a1, Bookmark { title: "web".into(), uri: Some("https://example.com/a?b=c&d=é".into()), ..Default::default() }];
    let mut b = Bookmark::to_page("Closed", 2);
    b.top = Some(500.0);
    b.left = Some(12.0);
    b.zoom = Some(1.5);
    b.children = vec![Bookmark::to_page("hidden child", 0)];
    let tree = vec![a, b];
    let out = tmp("h3_bm_out.pdf");
    ff_engine::set_outline(&src, &out, &tree).unwrap();
    let chk = qpdf_check(&out);
    assert!(chk.contains("No syntax or stream encoding errors"), "{chk}");
    let back = ff_engine::get_outline(&out).unwrap();
    assert_eq!(back.len(), 2);
    assert_eq!(back[0].title, tree[0].title);
    assert!(back[0].open && back[0].bold);
    assert_eq!(back[0].color, Some([200, 10, 10]));
    assert_eq!(back[0].children[0].title, "1.1 \"Quoted\" (paren) \\ back");
    assert!(back[0].children[0].fit);
    assert_eq!(back[0].children[0].children[0].page_index, Some(2));
    assert_eq!(back[0].children[1].uri.as_deref(), Some("https://example.com/a?b=c&d=é"));
    assert!(!back[1].open);
    assert_eq!(back[1].top, Some(500.0));
    assert_eq!(back[1].zoom, Some(1.5));
    assert_eq!(find_bm(&back, "hidden child").unwrap().page_index, Some(0));
    // catalog features retained
    let doc = Document::load(&out).unwrap();
    let cat = doc.catalog().unwrap();
    for k in ["Names", "OCProperties", "PageLabels"] {
        assert!(cat.has(k.as_bytes()), "mất /{k} sau set_outline");
    }
    // pdfium opens + sees the bookmarks
    let pdf = pdfium();
    let d = pdf.load_pdf_from_file(&out, None).unwrap();
    assert_eq!(d.pages().len(), 3);
    // replace then clear
    let out2 = tmp("h3_bm_out2.pdf");
    ff_engine::set_outline(&out, &out2, &[]).unwrap();
    assert!(ff_engine::get_outline(&out2).unwrap().is_empty());
    let doc = Document::load(&out2).unwrap();
    assert!(!doc.catalog().unwrap().has(b"Outlines"));
    let chk = qpdf_check(&out2);
    assert!(chk.contains("No syntax or stream encoding errors"), "{chk}");
}

#[test]
fn bookmarks_survive_page_reorder_helpers_and_named_dest() {
    // Bookmark ban đầu dùng named destination → get_outline phải ra đúng trang.
    let src = tmp("h3_bm_named_src.pdf");
    let ids = make_pdf(&src, 3, None);
    let mut doc = Document::load(&src).unwrap();
    let root = doc.trailer.get(b"Root").unwrap().as_reference().unwrap();
    let o1 = doc.add_object(dictionary! { "Title" => Object::string_literal("Named"), "Dest" => Object::string_literal("chap2") });
    let o2 = doc.add_object(dictionary! { "Title" => Object::String(vec![0xFE, 0xFF, 0x00, 0x56, 0x1E, 0xB9], StringFormat::Hexadecimal), "Dest" => vec![ids[1].into(), Object::Name(b"FitH".to_vec()), 400.into()] });
    let ol = doc.new_object_id();
    doc.get_object_mut(o1).unwrap().as_dict_mut().unwrap().set("Parent", ol);
    doc.get_object_mut(o1).unwrap().as_dict_mut().unwrap().set("Next", o2);
    doc.get_object_mut(o2).unwrap().as_dict_mut().unwrap().set("Parent", ol);
    doc.objects.insert(ol, Object::Dictionary(dictionary! { "Type" => "Outlines", "First" => o1, "Last" => o2, "Count" => 2 }));
    doc.get_object_mut(root).unwrap().as_dict_mut().unwrap().set("Outlines", ol);
    doc.save(&src).unwrap();
    let t = ff_engine::get_outline(&src).unwrap();
    assert_eq!(t[0].page_index, Some(2), "named dest phải giải ra trang 3: {t:?}");
    assert!(t[0].fit);
    assert_eq!(t[1].title, "Vẹ".replace("ẹ", "\u{1EB9}"));
    assert_eq!(t[1].page_index, Some(1));
    assert_eq!(t[1].top, Some(400.0));
    let out = tmp("h3_bm_named_out.pdf");
    ff_engine::set_outline(&src, &out, &t).unwrap();
    let t2 = ff_engine::get_outline(&out).unwrap();
    assert_eq!(t2.len(), 2);
    assert_eq!(t2[0].page_index, Some(2));
}

const XMP: &str = r#"<?xpacket begin="" id="W5M0MpCehiHzreSzNTczkc9d"?><x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description rdf:about="" xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:pdfaid="http://www.aiim.org/pdfa/ns/id/"><dc:title><rdf:Alt><rdf:li xml:lang="fr">Titre</rdf:li><rdf:li xml:lang="x-default">Old</rdf:li></rdf:Alt></dc:title><dc:creator><rdf:Seq><rdf:li>Someone</rdf:li></rdf:Seq></dc:creator><pdfaid:part>1</pdfaid:part><pdfaid:conformance>B</pdfaid:conformance></rdf:Description></rdf:RDF></x:xmpmeta><?xpacket end="w"?>"#;

#[test]
fn docprops_title_special_chars_info_and_xmp_agree() {
    let src = tmp("h3_dp_src.pdf");
    make_pdf(&src, 1, Some(XMP));
    let title = "A & B <c> \"d\" 'e' Việt Nam — 😀";
    let out = tmp("h3_dp_out.pdf");
    ff_engine::write_properties(
        &src,
        &out,
        &DocPropsUpdate { title: Some(title.into()), author: Some("Nguyễn Văn A; Trần B".into()), keywords: Some("k1, k2 & k3".into()), ..Default::default() },
    )
    .unwrap();
    let props = ff_engine::read_properties(None, &out, None).unwrap();
    assert_eq!(props.title, title);
    assert_eq!(props.author, "Nguyễn Văn A; Trần B");
    assert_eq!(props.keywords, "k1, k2 & k3");
    let (xt, xa, _, xk) = ff_engine::docprops::read_xmp_fields(&out).unwrap().unwrap();
    assert_eq!(xt, title, "XMP title lệch Info");
    assert_eq!(xa, "Nguyễn Văn A; Trần B");
    assert_eq!(xk, "k1, k2 & k3");
    // pdfaid giữ nguyên
    let doc = Document::load(&out).unwrap();
    let cat = doc.catalog().unwrap();
    let m = doc.get_object(cat.get(b"Metadata").unwrap().as_reference().unwrap()).unwrap();
    let xml = String::from_utf8_lossy(&m.as_stream().unwrap().content).into_owned();
    assert!(xml.contains("pdfaid:part"), "mất pdfaid: {xml}");
    assert!(!xml.contains("Titre"), "title tiếng Pháp cũ còn sót thành bản dịch của tiêu đề cũ: {xml}");
    let chk = qpdf_check(&out);
    assert!(chk.contains("No syntax or stream encoding errors"), "{chk}");
    // Rất dài
    let long = "ß".repeat(60_000);
    let out2 = tmp("h3_dp_out2.pdf");
    ff_engine::write_properties(&out, &out2, &DocPropsUpdate { subject: Some(long.clone()), ..Default::default() }).unwrap();
    let p2 = ff_engine::read_properties(None, &out2, None).unwrap();
    assert_eq!(p2.subject, long);
    let pdf = pdfium();
    assert_eq!(pdf.load_pdf_from_file(&out2, None).unwrap().pages().len(), 1);
}

fn make_text_page(path: &Path, rotate: i64, crop: Option<[i64; 4]>) {
    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let font = doc.add_object(dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica" });
    let content = "BT /F1 14 Tf 72 700 Td (Hello wide world first line) Tj ET\nBT /F1 14 Tf 72 660 Td (Second line of text here) Tj ET\n";
    let c = doc.add_object(Stream::new(dictionary! {}, content.as_bytes().to_vec()));
    let mut page = dictionary! {
        "Type" => "Page", "Parent" => pages_id, "MediaBox" => rect([0, 0, 612, 792]), "Contents" => c,
        "Resources" => dictionary! { "Font" => dictionary! { "F1" => font } },
    };
    if rotate != 0 {
        page.set("Rotate", rotate);
    }
    if let Some(cb) = crop {
        page.set("CropBox", rect(cb));
    }
    let p = doc.add_object(page);
    doc.objects.insert(pages_id, Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => vec![p.into()], "Count" => 1 }));
    let cat = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", cat);
    doc.save(path).unwrap();
}

/// Xuất RTF/HTML phải giữ nguyên câu liền mạch trên trang xoay 90/270 (chữ chạy dọc trong user-space).
#[test]
fn export_rtf_html_keep_lines_on_rotated_pages() {
    let pdf = pdfium();
    let mut bad = vec![];
    for (rot, crop) in [(0, None), (90, None), (270, None), (180, None), (90, Some([50, 100, 560, 740])), (0, Some([50, 100, 560, 740]))] {
        let src = tmp("h3_exp_src.pdf");
        make_text_page(&src, rot, crop);
        let rtf = tmp("h3_exp.rtf");
        ff_engine::export_rtf(&pdf, &src, &rtf, &[], None).unwrap();
        let s = std::fs::read_to_string(&rtf).unwrap();
        // gỡ điều khiển RTF thô
        let plain: String = s.replace("\\par", "\n").chars().filter(|c| !matches!(c, '{' | '}')).collect();
        for want in ["Hello wide world first line", "Second line of text here"] {
            if !plain.contains(want) {
                bad.push(format!("rtf rot {rot} crop {crop:?}: mất dòng {want:?}: {plain:?}"));
            }
        }
        let html = tmp("h3_exp.html");
        ff_engine::export_html(&pdf, &src, &html, &[], ff_engine::HtmlMode::Flowing, 100.0, None).unwrap();
        let h = std::fs::read_to_string(&html).unwrap();
        if !h.contains("Hello wide world first line") {
            bad.push(format!("html flowing rot {rot} crop {crop:?}: mất dòng"));
        }
        let txt = tmp("h3_exp.txt");
        ff_engine::export_text_range(&pdf, &src, &txt, &[], None).unwrap();
        let t = std::fs::read_to_string(&txt).unwrap();
        if !t.contains("Hello wide world first line") {
            bad.push(format!("txt rot {rot} crop {crop:?}: {t:?}"));
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// Trang quét ngang: nội dung vẽ xoay `rot`° ngược chiều kim đồng hồ + /Rotate `rot` → chữ hiện ĐỨNG
/// ở hiển thị (72, 92) và (72, 132) tính từ trên-trái của vùng nhìn thấy.
fn make_upright_display_page(path: &Path, rot: i64, crop: Option<[i64; 4]>) {
    let (cl, cb, w, h) = match crop {
        Some(c) => (c[0] as f32, c[1] as f32, (c[2] - c[0]) as f32, (c[3] - c[1]) as f32),
        None => (0.0, 0.0, 612.0, 792.0),
    };
    let (dw, dh) = if rot % 180 == 0 { (w, h) } else { (h, w) };
    let inv = |x: f32, y_top: f32| -> (f32, f32) {
        let y = dh - y_top;
        let (u, v) = match rot { 0 => (x, y), 90 => (w - y, x), 180 => (w - x, h - y), _ => (y, h - x) };
        (cl + u, cb + v)
    };
    let (a, b, c, d) = match rot { 0 => (1, 0, 0, 1), 90 => (0, 1, -1, 0), 180 => (-1, 0, 0, -1), _ => (0, -1, 1, 0) };
    let mut content = String::new();
    for (txt, y) in [("Hello wide world first line", 92.0), ("Second line of text here", 132.0)] {
        let (x, yy) = inv(72.0, y);
        content.push_str(&format!("BT /F1 14 Tf {a} {b} {c} {d} {x} {yy} Tm ({txt}) Tj ET\n"));
    }
    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let font = doc.add_object(dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica" });
    let cid = doc.add_object(Stream::new(dictionary! {}, content.into_bytes()));
    let mut page = dictionary! {
        "Type" => "Page", "Parent" => pages_id, "MediaBox" => rect([0, 0, 612, 792]), "Contents" => cid,
        "Resources" => dictionary! { "Font" => dictionary! { "F1" => font } },
    };
    if rot != 0 {
        page.set("Rotate", rot);
    }
    if let Some(cb) = crop {
        page.set("CropBox", rect(cb));
    }
    let p = doc.add_object(page);
    doc.objects.insert(pages_id, Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => vec![p.into()], "Count" => 1 }));
    let cat = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", cat);
    doc.save(path).unwrap();
}

/// HTML định vị / RTF / XLSX trên trang đã xoay + CropBox lệch gốc, chữ hiển thị đứng.
#[test]
fn export_positioned_html_and_rtf_on_rotated_cropped_pages_with_upright_display_text() {
    let pdf = pdfium();
    let mut bad = vec![];
    for (rot, crop) in [
        (0, None),
        (90, None),
        (180, None),
        (270, None),
        (0, Some([50, 100, 560, 740])),
        (90, Some([50, 100, 560, 740])),
        (270, Some([50, 100, 560, 740])),
    ] {
        let src = tmp("h3_exp_src2.pdf");
        make_upright_display_page(&src, rot, crop);
        let html = tmp("h3_exp_pos2.html");
        ff_engine::export_html(&pdf, &src, &html, &[], ff_engine::HtmlMode::Positioned, 100.0, None).unwrap();
        let h = std::fs::read_to_string(&html).unwrap();
        let re = regex::Regex::new(r#"class="t" style="left:(-?[\d.]+)pt;top:(-?[\d.]+)pt"#).unwrap();
        let divs: Vec<(f32, f32)> = re.captures_iter(&h).map(|m| (m[1].parse().unwrap(), m[2].parse().unwrap())).collect();
        if divs.len() != 2 {
            bad.push(format!("html rot {rot} crop {crop:?}: {} div chữ (mong đợi 2): {divs:?}", divs.len()));
        } else {
            for (k, (l, t)) in divs.iter().enumerate() {
                let want_top = 92.0 + 40.0 * k as f32 - 12.6;
                if (l - 72.0).abs() > 20.0 || (t - want_top).abs() > 20.0 {
                    bad.push(format!("html rot {rot} crop {crop:?}: div {k} ở ({l},{t}), mong đợi ~(72,{want_top})"));
                }
            }
        }
        let rtf = tmp("h3_exp2.rtf");
        ff_engine::export_rtf(&pdf, &src, &rtf, &[], None).unwrap();
        let s = std::fs::read_to_string(&rtf).unwrap();
        if !s.contains("Hello wide world first line") || !s.contains("Second line of text here") {
            bad.push(format!("rtf rot {rot} crop {crop:?}: mất câu: {s:?}"));
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

