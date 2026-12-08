//! Hồi quy cho các lỗi phát hiện khi kiểm thử bản portable:
//! 1. corpus/*.pdf có xref hỏng → lopdf (bảng Bookmark) không đọc được.
//! 2. Ghi chú (/Contents) của Highlight/Underline/Strikeout/Square bị mất khi lưu.
//! 3. Xoá metadata / Làm sạch tài liệu: trailer /Size ≠ số object thật + 1
//!    (`qpdf --check` cảnh báo) vì lopdf không hạ `max_id` sau khi xoá object.

use std::path::{Path, PathBuf};

use ff_engine::{AnnotKind, AnnotSpec, Rect, SanitizeOptions};

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .canonicalize()
        .expect("workspace root")
}

fn corpus(name: &str) -> PathBuf {
    workspace_root().join("corpus").join(name)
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

/// Trailer /Size phải bằng số hiệu object lớn nhất + 1 (đúng như qpdf kiểm).
fn assert_trailer_size_consistent(path: &Path) {
    let doc = lopdf::Document::load(path).expect("lopdf đọc file đầu ra");
    let size = doc.trailer.get(b"Size").and_then(|o| o.as_i64()).expect("trailer /Size");
    let max = doc.objects.keys().map(|(id, _)| *id).max().unwrap_or(0) as i64;
    assert_eq!(size, max + 1, "{}: /Size {size} ≠ object lớn nhất {max} + 1", path.display());
}

#[test]
fn corpus_files_have_valid_xref_for_lopdf() {
    for name in ["hello.pdf", "sample-multipage.pdf", "big-1000.pdf"] {
        let raw = std::fs::read(corpus(name)).unwrap();
        assert!(!raw.contains(&b'\r'), "{name}: có CR — git autocrlf đã đổi xuống dòng (xem .gitattributes)");
        lopdf::Document::load(corpus(name)).unwrap_or_else(|e| panic!("{name}: lopdf không đọc được: {e}"));
    }
    // Bảng Bookmark đọc đủ outline của file mẫu.
    let tree = ff_engine::get_outline(&corpus("sample-multipage.pdf")).expect("get_outline");
    let titles: Vec<&str> = tree.iter().map(|b| b.title.as_str()).collect();
    assert_eq!(titles, ["Chapter 1", "Chapter 2", "Chapter 3"]);
    assert_eq!(tree.iter().map(|b| b.page_index).collect::<Vec<_>>(), [Some(0), Some(1), Some(2)]);
}

#[test]
fn markup_contents_survive_save() {
    let pdf = pdfium();
    let input = corpus("sample-multipage.pdf");
    let output = tmp("ff_regress_markup_contents.pdf");

    let mut hl = AnnotSpec::markup(
        AnnotKind::Highlight,
        0,
        Rect { left: 155.0, bottom: 690.0, right: 213.0, top: 706.0 },
        [255, 255, 0, 255],
    );
    hl.contents = Some("Test highlight".into());
    let plain = AnnotSpec::markup(
        AnnotKind::Underline,
        0,
        Rect { left: 72.0, bottom: 660.0, right: 200.0, top: 676.0 },
        [0, 0, 255, 255],
    );
    let mut so = AnnotSpec::markup(
        AnnotKind::Strikeout,
        1,
        Rect { left: 72.0, bottom: 715.0, right: 250.0, top: 735.0 },
        [255, 0, 0, 255],
    );
    so.contents = Some("Ghi chú tiếng Việt".into());
    let mut note = AnnotSpec::markup(
        AnnotKind::Note,
        0,
        Rect { left: 400.0, bottom: 600.0, right: 420.0, top: 620.0 },
        [255, 200, 0, 255],
    );
    note.contents = Some("Sticky".into());

    ff_engine::apply_annotations(&pdf, &input, &output, &[hl, plain, so, note]).expect("apply_annotations");
    let list = ff_engine::list_annotations(&pdf, &output).expect("list_annotations");
    let find = |page: u16, kind: &str| {
        list.iter()
            .find(|a| a.page_index == page && a.kind.contains(kind))
            .unwrap_or_else(|| panic!("thiếu {kind} trang {page}: {list:?}"))
    };
    assert_eq!(find(0, "Highlight").contents.as_deref(), Some("Test highlight"));
    assert_eq!(find(1, "Strikeout").contents.as_deref(), Some("Ghi chú tiếng Việt"));
    assert!(find(0, "Underline").contents.as_deref().unwrap_or("").is_empty());
    assert_eq!(list.iter().filter(|a| a.contents.as_deref() == Some("Sticky")).count(), 1);
    assert_trailer_size_consistent(&output);
}

/// File có /Info là object số LỚN NHẤT — trường hợp làm lệch /Size khi xoá.
fn fixture_with_info(out: &Path) {
    let mut doc = lopdf::Document::load(corpus("sample-multipage.pdf")).unwrap();
    let mut info = lopdf::Dictionary::new();
    info.set("Author", lopdf::Object::string_literal("SECRETAUTHOR"));
    info.set("Producer", lopdf::Object::string_literal("FixtureMaker"));
    let id = doc.add_object(lopdf::Object::Dictionary(info));
    doc.trailer.set("Info", lopdf::Object::Reference(id));
    doc.save(out).unwrap();
}

#[test]
fn strip_metadata_keeps_trailer_size_consistent() {
    let fx = tmp("ff_regress_info.pdf");
    fixture_with_info(&fx);
    let out = tmp("ff_regress_info_stripped.pdf");
    ff_engine::strip_metadata(&fx, &out).expect("strip_metadata");
    assert_trailer_size_consistent(&out);
    let raw = std::fs::read(&out).unwrap();
    assert!(!raw.windows(12).any(|w| w == b"SECRETAUTHOR"), "metadata vẫn còn");

    // File nguồn có xref hỏng cũng xử lý được (chuẩn hoá qua QPDF nếu cần).
    let out2 = tmp("ff_regress_hello_stripped.pdf");
    ff_engine::strip_metadata(&corpus("hello.pdf"), &out2).expect("strip_metadata hello");
    assert_trailer_size_consistent(&out2);
}

#[test]
fn sanitize_keeps_trailer_size_consistent() {
    let fx = tmp("ff_regress_info_sanitize.pdf");
    fixture_with_info(&fx);
    let out = tmp("ff_regress_info_sanitized.pdf");
    ff_engine::sanitize_document(&fx, &out, &SanitizeOptions::all()).expect("sanitize");
    assert_trailer_size_consistent(&out);
}

// ---------------------------------------------------------------------------
// Đợt 2 (kiểm thử E2E trên app thật).
// ---------------------------------------------------------------------------

fn form_fixture(out: &Path) {
    use ff_engine::{FieldKind, FieldSpec};
    let spec = |name: &str, kind: FieldKind, rect: [f32; 4]| FieldSpec {
        name: name.into(),
        kind,
        page_index: 0,
        rect,
        ..Default::default()
    };
    let mut specs = vec![spec("hoTen", FieldKind::Text, [50.0, 600.0, 300.0, 622.0])];
    for (i, ev) in ["Nam", "Nữ"].iter().enumerate() {
        let x = 50.0 + i as f32 * 60.0;
        let mut r = spec("gioiTinh", FieldKind::Radio, [x, 560.0, x + 14.0, 574.0]);
        r.export_value = ev.to_string();
        specs.push(r);
    }
    ff_engine::create_fields(&corpus("sample-multipage.pdf"), &specs, out).expect("create_fields");
}

#[test]
fn organize_keeps_bookmarks_forms_and_remaps_pages() {
    let pdf = pdfium();
    // Xoay 1 trang: bookmark còn đủ, đúng trang.
    let rot = tmp("ff_regress_org_rot.pdf");
    ff_engine::rotate_pages(&pdf, &corpus("sample-multipage.pdf"), &[0], 90, &rot, None).expect("rotate");
    let t = ff_engine::get_outline(&rot).unwrap();
    assert_eq!(t.iter().map(|b| (b.title.as_str(), b.page_index)).collect::<Vec<_>>(),
        [("Chapter 1", Some(0)), ("Chapter 2", Some(1)), ("Chapter 3", Some(2))]);
    assert_trailer_size_consistent(&rot);

    // Xoá trang 2: bookmark trỏ trang đó (không con) bị bỏ, trang sau dồn lên.
    let del = tmp("ff_regress_org_del.pdf");
    ff_engine::delete_pages(&pdf, &corpus("sample-multipage.pdf"), &[1], &del, None).expect("delete");
    let t = ff_engine::get_outline(&del).unwrap();
    assert_eq!(t.iter().map(|b| (b.title.as_str(), b.page_index)).collect::<Vec<_>>(),
        [("Chapter 1", Some(0)), ("Chapter 3", Some(1))]);

    // Form: ô form còn nguyên sau khi xoay (trước đây form_list 23 → 0).
    let form = tmp("ff_regress_org_form.pdf");
    form_fixture(&form);
    let before = ff_engine::list_form_fields(&form).unwrap().len();
    let form_rot = tmp("ff_regress_org_form_rot.pdf");
    ff_engine::rotate_pages(&pdf, &form, &[0], 90, &form_rot, None).expect("rotate form");
    assert_eq!(ff_engine::list_form_fields(&form_rot).unwrap().len(), before);
    assert_eq!(ff_engine::list_widgets(&form_rot).unwrap().len(), 3);
}

#[test]
fn widgets_found_when_annots_is_indirect() {
    let form = tmp("ff_regress_annots_ind_src.pdf");
    form_fixture(&form);
    // /Annots thành tham chiếu gián tiếp (như mẫu IRS W-9: /Annots 1060 0 R).
    let mut doc = lopdf::Document::load(&form).unwrap();
    let page = *doc.get_pages().get(&1).unwrap();
    let arr = doc.get_dictionary(page).unwrap().get(b"Annots").unwrap().clone();
    let arr_id = doc.add_object(arr);
    doc.get_object_mut(page).unwrap().as_dict_mut().unwrap().set("Annots", lopdf::Object::Reference(arr_id));
    let ind = tmp("ff_regress_annots_ind.pdf");
    doc.save(&ind).unwrap();
    let ws = ff_engine::list_widgets(&ind).unwrap();
    assert_eq!(ws.len(), 3, "{ws:?}");
    assert!(ws.iter().all(|w| w.page_index == 0));
}

#[test]
fn radio_export_values_keep_vietnamese() {
    let form = tmp("ff_regress_radio_vi.pdf");
    form_fixture(&form);
    let ws = ff_engine::list_widgets(&form).unwrap();
    let ev: Vec<&str> = ws.iter().filter(|w| w.name == "gioiTinh").map(|w| w.export_value.as_str()).collect();
    assert_eq!(ev, ["Nam", "Nữ"]);
}

#[test]
fn redaction_does_not_erase_neighbouring_lines() {
    let pdf = pdfium();
    let txt = tmp("ff_regress_redact.txt");
    std::fs::write(&txt, "Contact: john.doe@example.com\nID: ABC-1234-XYZ\nXin chao the gioi\n").unwrap();
    let src = tmp("ff_regress_redact_src.pdf");
    ff_engine::text_to_pdf(&txt, &ff_engine::TextPdfOptions::default(), &src).expect("text_to_pdf");
    let spec = ff_engine::RedactSearchSpec { terms: vec!["ABC-1234-XYZ".into()], ..Default::default() };
    let hits = ff_engine::search_redact(&pdf, &src, &spec, None).unwrap();
    assert_eq!(hits.len(), 1);
    let out = tmp("ff_regress_redact_out.pdf");
    ff_engine::redact_areas(&pdf, &src, hits[0].page_index, &hits[0].rects, &out, None).expect("redact");
    let text = ff_engine::extract_text(&pdf, &out, 0, None).unwrap();
    assert!(!text.contains("ABC-1234-XYZ"), "{text}");
    assert!(text.contains("john.doe@example.com"), "dòng trên bị xoá oan: {text}");
    assert!(text.contains("Xin chao the gioi"), "dòng dưới bị xoá oan: {text}");
    let top = text.find("Contact:").expect("dòng trên");
    let middle = text.find("ID:").expect("phần còn lại của dòng giữa");
    let bottom = text.find("Xin chao the gioi").expect("dòng dưới");
    assert!(top < middle && middle < bottom, "redaction đổi thứ tự lớp chữ: {text:?}");
}

#[test]
fn freetext_and_export_text_are_extractable() {
    let pdf = pdfium();
    // DOCX không được chứa ký tự cấm trong XML (PDFium trả \x02 cho gạch nối mềm).
    let docx = tmp("ff_regress_export.docx");
    ff_engine::export_docx(&pdf, &corpus("sample-multipage.pdf"), &docx, None).expect("docx");
    // Zip kiểu STORE → document.xml nằm nguyên văn giữa các header zip (header
    // zip có byte 0x02 hợp lệ, nên chỉ xét phần XML).
    let raw = std::fs::read(&docx).unwrap();
    let start = raw.windows(11).position(|w| w == b"<w:document").expect("document.xml");
    let end = raw.windows(13).position(|w| w == b"</w:document>").expect("hết document.xml");
    let xml = &raw[start..end];
    assert!(
        !xml.iter().any(|&b| b < 0x20 && b != b'\t' && b != b'\n' && b != b'\r'),
        "ký tự cấm XML trong document.xml"
    );

    // Font Type0 nhúng (FreeText) có /ToUnicode → chữ copy/tìm được.
    let out = tmp("ff_regress_freetext.pdf");
    let mut ft = AnnotSpec::markup(AnnotKind::FreeText, 0, Rect { left: 72.0, bottom: 400.0, right: 400.0, top: 440.0 }, [0, 0, 0, 255]);
    ft.contents = Some("Xin chào thế giới".into());
    ff_engine::apply_annotations(&pdf, &corpus("sample-multipage.pdf"), &out, &[ft]).unwrap();
    let doc = lopdf::Document::load(&out).unwrap();
    let type0_with_tu = doc.objects.values().filter(|o| {
        o.as_dict().map(|d| d.get(b"Subtype").and_then(|s| s.as_name()).map(|n| n == b"Type0").unwrap_or(false) && d.has(b"ToUnicode")).unwrap_or(false)
    }).count();
    assert!(type0_with_tu >= 1, "font Type0 thiếu /ToUnicode");
}

#[test]
fn signature_checks_detect_rewrite_and_skip_usage_rights() {
    let id = tmp("ff_regress_sig_id.pem");
    ff_engine::generate_self_signed_id("Kiem Thu", &id).unwrap();
    let signed = tmp("ff_regress_signed.pdf");
    ff_engine::sign_pdf(&corpus("sample-multipage.pdf"), &id, "ok", "Kiem Thu", &signed).unwrap();
    assert_eq!(ff_engine::verify_signatures(&signed).unwrap().len(), 1);

    // Ghi lại toàn bộ tệp (như công cụ không lưu tăng dần) → chữ ký HỎNG, phải
    // vẫn được liệt kê (không hợp lệ) chứ không phải "không có chữ ký".
    let mut doc = lopdf::Document::load(&signed).unwrap();
    let rewritten = tmp("ff_regress_signed_rewritten.pdf");
    doc.save(&rewritten).unwrap();
    let checks = ff_engine::verify_signatures(&rewritten).unwrap();
    assert_eq!(checks.len(), 1, "chữ ký hỏng bị bỏ qua");
    assert!(!checks[0].is_valid());

    // Chữ ký quyền sử dụng /UR3 (Adobe Reader extensions) không phải chữ ký tài liệu.
    let mut raw = std::fs::read(&signed).unwrap();
    let pos = raw.windows(10).position(|w| w == b"/ByteRange").unwrap();
    // Như mẫu IRS W-9: /Reference ở đầu dict, cách /ByteRange cả khối hex
    // /Contents dài → đệm thêm >4 KB để chắc chắn vùng dò lùi đủ xa.
    let obj = raw[..pos].windows(3).rposition(|w| w == b"obj").unwrap() + 3;
    let mut ins = b"\n<</Type/SigRef/TransformMethod/UR3>>\n".to_vec();
    ins.extend(std::iter::repeat(b' ').take(8192));
    raw.splice(obj..obj, ins);
    let ur = tmp("ff_regress_ur3.pdf");
    std::fs::write(&ur, &raw).unwrap();
    assert!(ff_engine::verify_signatures(&ur).unwrap().is_empty());
}

// ---------------------------------------------------------------------------
// Đợt 3.
// ---------------------------------------------------------------------------

/// Mọi widget trên các trang đều đi tới được từ /AcroForm /Fields (qpdf --check
/// báo "widget annotation is not reachable from /AcroForm" nếu không).
fn all_widgets_reachable(path: &Path) -> (usize, usize) {
    use lopdf::Object;
    let doc = lopdf::Document::load(path).unwrap();
    let mut widgets = std::collections::HashSet::new();
    for (_, pid) in doc.get_pages() {
        let page = doc.get_dictionary(pid).unwrap();
        let arr = match page.get(b"Annots") {
            Ok(Object::Reference(r)) => doc.get_object(*r).unwrap().as_array().unwrap().clone(),
            Ok(Object::Array(a)) => a.clone(),
            _ => vec![],
        };
        for a in arr {
            let id = a.as_reference().unwrap();
            let d = doc.get_dictionary(id).unwrap();
            if d.get(b"Subtype").and_then(|o| o.as_name()).map(|n| n == b"Widget").unwrap_or(false) {
                widgets.insert(id);
            }
        }
    }
    let root = doc.trailer.get(b"Root").unwrap().as_reference().unwrap();
    let acro = doc.get_dictionary(root).unwrap().get(b"AcroForm").unwrap().as_reference().unwrap();
    let mut stack: Vec<lopdf::ObjectId> = doc
        .get_dictionary(acro)
        .unwrap()
        .get(b"Fields")
        .unwrap()
        .as_array()
        .unwrap()
        .iter()
        .map(|o| o.as_reference().unwrap())
        .collect();
    let mut reached = std::collections::HashSet::new();
    while let Some(id) = stack.pop() {
        if !reached.insert(id) {
            continue;
        }
        if let Ok(Object::Array(kids)) = doc.get_dictionary(id).unwrap().get(b"Kids") {
            stack.extend(kids.iter().map(|k| k.as_reference().unwrap()));
        }
    }
    (widgets.len(), widgets.iter().filter(|w| reached.contains(w)).count())
}

#[test]
fn organize_save_over_open_file_keeps_bookmarks() {
    let pdf = pdfium();
    let f = tmp("ff_regress_overwrite.pdf");
    std::fs::copy(corpus("sample-multipage.pdf"), &f).unwrap();
    ff_engine::rotate_pages(&pdf, &f, &[0], 90, &f, None).expect("rotate in place");
    let t = ff_engine::get_outline(&f).unwrap();
    assert_eq!(t.len(), 3, "lưu đè làm mất bookmark: {t:?}");
    assert_eq!(ff_engine::page_dims(&pdf, &f, None).unwrap()[0].rotation, 90);
}

#[test]
fn merge_same_file_twice_keeps_every_copy() {
    let pdf = pdfium();
    // Bookmark: mỗi bản sao giữ cây của nó (3 + 3), trang đích đúng.
    let m = tmp("ff_regress_merge_aa.pdf");
    let s = corpus("sample-multipage.pdf");
    ff_engine::merge_files(&pdf, &[s.clone(), s.clone()], &m).unwrap();
    let t = ff_engine::get_outline(&m).unwrap();
    assert_eq!(t.iter().map(|b| b.page_index).collect::<Vec<_>>(), [Some(0), Some(1), Some(2), Some(3), Some(4), Some(5)]);

    // Form: widget của bản sao vẫn thuộc /AcroForm (không mồ côi).
    let form = tmp("ff_regress_merge_form_src.pdf");
    form_fixture(&form);
    let mf = tmp("ff_regress_merge_form.pdf");
    ff_engine::merge_files(&pdf, &[form.clone(), form.clone()], &mf).unwrap();
    let (n, reached) = all_widgets_reachable(&mf);
    assert_eq!(n, 6);
    assert_eq!(reached, 6, "widget mồ côi sau khi trộn cùng tệp 2 lần");

    // Nhân bản 1 trang có form: không nhân đôi bookmark, widget bản sao vẫn thuộc form.
    use ff_engine::PagePlanEntry;
    let dup = tmp("ff_regress_dup_page.pdf");
    let plan = vec![PagePlanEntry::existing(0), PagePlanEntry::existing(0), PagePlanEntry::existing(1)];
    ff_engine::build_document(&pdf, &form, &plan, &dup, None).unwrap();
    let (n, reached) = all_widgets_reachable(&dup);
    assert_eq!((n, reached), (6, 6));
    assert_eq!(ff_engine::get_outline(&dup).unwrap().len(), 2, "Chapter 1 (trang 0) + Chapter 2 (trang 2)");
}

#[test]
fn split_by_page_count_keeps_bookmarks() {
    let pdf = pdfium();
    let dir = std::env::temp_dir().join("ff_regress_split_count");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let parts = ff_engine::split_by_page_count(&pdf, &corpus("sample-multipage.pdf"), 2, &dir, "p", None).unwrap();
    assert_eq!(parts.len(), 2);
    let t1 = ff_engine::get_outline(&parts[0]).unwrap();
    let t2 = ff_engine::get_outline(&parts[1]).unwrap();
    assert_eq!(t1.iter().map(|b| b.title.as_str()).collect::<Vec<_>>(), ["Chapter 1", "Chapter 2"]);
    assert_eq!(t2.iter().map(|b| (b.title.as_str(), b.page_index)).collect::<Vec<_>>(), [("Chapter 3", Some(0))]);
}

#[test]
fn out_of_range_page_has_clear_error() {
    let pdf = pdfium();
    let out = tmp("ff_regress_oob.pdf");
    let plan = vec![ff_engine::PagePlanEntry::existing(7)];
    let e = ff_engine::build_document(&pdf, &corpus("sample-multipage.pdf"), &plan, &out, None).unwrap_err();
    assert!(e.to_string().contains("trang 8 không tồn tại"), "{e}");
}

#[test]
fn repaired_truncated_file_is_readable_by_lopdf() {
    let out = tmp("ff_regress_repaired.pdf");
    ff_engine::repair(&corpus("corrupt-truncated.pdf"), &out).expect("repair");
    lopdf::Document::load(&out).expect("lopdf đọc được bản sửa (trailer có /Size)");
    assert_eq!(ff_engine::get_outline(&out).unwrap().len(), 3);
}
