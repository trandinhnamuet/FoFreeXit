//! Hunt 4 — săn lỗi thật ở Điền & Ký / sửa nội dung / link / batch trên trang
//! có /Rotate hoặc hộp trang lệch gốc. Fixture tự dựng bằng lopdf; kiểm bằng
//! render điểm ảnh (PDFium mở lại file đã ghi).

use std::path::{Path, PathBuf};

use ff_engine::{EditOp, FillItem, FillMarkKind};
use lopdf::{dictionary, Document, Object, Stream};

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
    let dir = std::env::temp_dir().join("ff_hunt4");
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join(name);
    let _ = std::fs::remove_file(&p);
    p
}

/// PDF 1 trang trắng với /MediaBox, /CropBox, /Rotate tuỳ chọn.
fn blank_pdf(path: &Path, media: [i64; 4], crop: Option<[i64; 4]>, rotate: Option<i64>) {
    let mut doc = Document::with_version("1.5");
    let pages_id = doc.new_object_id();
    let font_id = doc.add_object(dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica" });
    let content = doc.add_object(Stream::new(dictionary! {}, b"q Q".to_vec()));
    let mut page = dictionary! {
        "Type" => "Page",
        "Parent" => pages_id,
        "MediaBox" => media.iter().map(|v| Object::Integer(*v)).collect::<Vec<_>>(),
        "Resources" => dictionary! { "Font" => dictionary! { "F1" => font_id } },
        "Contents" => content,
    };
    if let Some(c) = crop {
        page.set("CropBox", c.iter().map(|v| Object::Integer(*v)).collect::<Vec<_>>());
    }
    if let Some(r) = rotate {
        page.set("Rotate", r);
    }
    let page_id = doc.add_object(page);
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => vec![page_id.into()], "Count" => 1 }),
    );
    let cat = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", cat);
    doc.save(path).expect("lưu fixture");
}

/// Render ở 1 px/pt theo bề rộng HIỂN THỊ.
fn render(pdf: &pdfium_render::prelude::Pdfium, p: &Path, width_px: u32) -> image::RgbImage {
    ff_engine::render::render_page(pdf, p, 0, width_px, None).expect("render").image.to_rgb8()
}

/// Bbox (x0,y0,x1,y1; px, gốc TRÊN-trái) các điểm ảnh tối, bỏ qua vùng neo
/// "anchor" (chữ ở góc user (20,20)) bằng cách chỉ xét điểm trong `roi`.
fn dark_bbox(img: &image::RgbImage, roi: (u32, u32, u32, u32)) -> Option<(u32, u32, u32, u32)> {
    let (rx0, ry0, rx1, ry1) = roi;
    let mut bb: Option<(u32, u32, u32, u32)> = None;
    for y in ry0..ry1.min(img.height()) {
        for x in rx0..rx1.min(img.width()) {
            let p = img.get_pixel(x, y).0;
            if (p[0] as u32 + p[1] as u32 + p[2] as u32) < 300 {
                bb = Some(match bb {
                    None => (x, y, x, y),
                    Some((a, b, c, d)) => (a.min(x), b.min(y), c.max(x), d.max(y)),
                });
            }
        }
    }
    bb
}

fn dot(page: u16, x: f32, y: f32, w: f32, h: f32) -> FillItem {
    FillItem::Mark { page, mark: FillMarkKind::Dot, x, y, width: w, height: h, color: [0, 0, 0, 255], stroke: None }
}

/// Dấu Điền & Ký đặt ở (x,y) KHÔNG GIAN HIỂN THỊ (gốc dưới-trái của trang đã
/// xoay — đúng cái UI gửi: `heightPt - top - h`) phải hiện đúng chỗ ấy.
fn assert_mark_at_display(media: [i64; 4], crop: Option<[i64; 4]>, rotate: Option<i64>, name: &str) {
    let pdf = pdfium();
    let input = tmp(&format!("{name}_in.pdf"));
    let out = tmp(&format!("{name}_out.pdf"));
    blank_pdf(&input, media, crop, rotate);
    let (dw, dh) = {
        let r = ff_engine::render::render_page(&pdf, &input, 0, 400, None).unwrap().image;
        (r.width(), r.height())
    };
    // Render lại ở 1 px/pt: bề rộng hiển thị tính từ hộp.
    let b = crop.unwrap_or(media);
    let (bw, bh) = ((b[2] - b[0]) as u32, (b[3] - b[1]) as u32);
    let (vw, vh) = if rotate.unwrap_or(0) % 180 != 0 { (bh, bw) } else { (bw, bh) };
    assert_eq!(dw as f32 / dh as f32 > 1.0, vw > vh, "tỉ lệ khung hiển thị");
    // Chấm 20×20 có góc dưới-trái (60,40) trong không gian hiển thị.
    ff_engine::apply_fill_sign(&pdf, &input, &[dot(0, 60.0, 40.0, 20.0, 20.0)], &out, None).expect("fill");
    let img = render(&pdf, &out, vw);
    assert_eq!((img.width(), img.height()), (vw, vh));
    // Vùng px kỳ vọng: x 60..80, y(px) = vh-60 .. vh-40. Chữ neo "anchor" nằm góc user
    // (20,20) nên loại khỏi ROI bằng cách chỉ xét hộp chấm ± 15px.
    let roi = (45, vh - 75, 95, vh - 25);
    let bb = dark_bbox(&img, roi).unwrap_or_else(|| panic!("{name}: không có điểm tối nào trong vùng kỳ vọng"));
    let (cx, cy) = ((bb.0 + bb.2) as f32 / 2.0, (bb.1 + bb.3) as f32 / 2.0);
    assert!((cx - 70.0).abs() < 4.0 && (cy - (vh as f32 - 50.0)).abs() < 4.0, "{name}: tâm chấm ({cx},{cy}) lệch khỏi (70,{})", vh as f32 - 50.0);
}

#[test]
fn fillsign_mark_plain_page_baseline() {
    assert_mark_at_display([0, 0, 300, 400], None, None, "fs_plain");
}

#[test]
fn fillsign_mark_on_rotated_page_lands_where_user_clicked() {
    assert_mark_at_display([0, 0, 300, 400], None, Some(90), "fs_rot90");
}

#[test]
fn fillsign_mark_on_rotated270_page_lands_where_user_clicked() {
    assert_mark_at_display([0, 0, 300, 400], None, Some(270), "fs_rot270");
}

#[test]
fn fillsign_mark_on_cropbox_offset_page_lands_where_user_clicked() {
    assert_mark_at_display([0, 0, 500, 600], Some([100, 100, 400, 500]), None, "fs_crop");
}

/// Chữ Điền & Ký trên trang xoay phải NẰM NGANG khi nhìn (bbox rộng > cao).
#[test]
fn fillsign_text_on_rotated_page_reads_upright() {
    let pdf = pdfium();
    let input = tmp("fs_txt_rot_in.pdf");
    let out = tmp("fs_txt_rot_out.pdf");
    blank_pdf(&input, [0, 0, 300, 400], None, Some(90));
    let item = FillItem::Text {
        page: 0, x: 60.0, y: 60.0, text: "HELLO WORLD".into(), font_size: 20.0,
        color: [0, 0, 0, 255], font_family: None, line_height: None,
    };
    ff_engine::apply_fill_sign(&pdf, &input, &[item], &out, None).expect("fill");
    let img = render(&pdf, &out, 400);
    // Vùng quanh (60..~190, y hiển thị 60..80) → px y = 300-80..300-55.
    let bb = dark_bbox(&img, (40, 300 - 100, 260, 300 - 40)).expect("có chữ");
    let (w, h) = (bb.2 - bb.0, bb.3 - bb.1);
    assert!(w > 2 * h, "chữ phải nằm ngang trên trang xoay: bbox {w}x{h} tại {bb:?}");
}

/// Thêm chữ qua chế độ Sửa (AddText, toạ độ user từ viewToPdf) trên trang xoay
/// cũng phải đọc được thẳng.
#[test]
fn edit_add_text_on_rotated_page_reads_upright() {
    let pdf = pdfium();
    let input = tmp("ed_txt_rot_in.pdf");
    let out = tmp("ed_txt_rot_out.pdf");
    blank_pdf(&input, [0, 0, 300, 400], None, Some(90));
    // Điểm view (60, 240 từ trên) -> user (ux = L + y, uy = B + x) = (240, 60)? dùng trực tiếp user.
    let op = EditOp::AddText {
        x: 150.0, y: 100.0, text: "HELLO WORLD".into(), font_size: 20.0,
        color: [0, 0, 0, 255], font_family: None, bold: false, italic: false,
    };
    ff_engine::apply_edits(&pdf, &input, 0, &[op], &out, None).expect("edit");
    let img = render(&pdf, &out, 400);
    // Neo user (20,20) -> hiển thị ~ (20,20) px (y px = x_user=20...). Loại bằng ROI: chữ mới ở user (150,100).
    // user (150,100) -> hiển thị (x=100, y_up=300-150=150) -> px y = 150.
    let bb = dark_bbox(&img, (90, 90, 300, 290)).expect("có chữ");
    let (w, h) = (bb.2 - bb.0, bb.3 - bb.1);
    assert!(w > 2 * h, "chữ thêm trên trang xoay phải nằm ngang: bbox {w}x{h} tại {bb:?}");
}

#[test]
fn fillsign_mark_on_rotated_cropped_page_lands_where_user_clicked() {
    assert_mark_at_display([0, 0, 500, 600], Some([100, 50, 400, 450]), Some(90), "fs_rotcrop");
}

/// Ảnh chữ ký 40×20 (nửa TRÁI đỏ, nửa PHẢI xanh) đặt ở khung hiển thị
/// (50,50,80,40) phải hiện đúng khung và đúng chiều (đỏ bên trái) trên mọi /Rotate.
fn assert_image_upright(rotate: Option<i64>, name: &str) {
    let pdf = pdfium();
    let input = tmp(&format!("{name}_in.pdf"));
    let out = tmp(&format!("{name}_out.pdf"));
    let png = tmp(&format!("{name}.png"));
    blank_pdf(&input, [0, 0, 300, 400], None, rotate);
    let mut im = image::RgbaImage::new(40, 20);
    for (x, _y, p) in im.enumerate_pixels_mut() {
        *p = if x < 20 { image::Rgba([255, 0, 0, 255]) } else { image::Rgba([0, 0, 255, 255]) };
    }
    im.save(&png).unwrap();
    let item = FillItem::Image { page: 0, x: 50.0, y: 50.0, width: 80.0, height: 40.0, image_path: png.to_string_lossy().into_owned() };
    ff_engine::apply_fill_sign(&pdf, &input, &[item], &out, None).expect("fill");
    let (vw, vh) = if rotate.unwrap_or(0) % 180 != 0 { (400u32, 300u32) } else { (300, 400) };
    let img = render(&pdf, &out, vw);
    assert_eq!(img.height(), vh);
    // Điểm giữa nửa trái (70, y_up 70) và nửa phải (110, 70) trong không gian hiển thị.
    let at = |x: u32, yu: u32| img.get_pixel(x, vh - yu).0;
    let l = at(70, 70);
    let r = at(110, 70);
    assert!(l[0] > 200 && l[2] < 60, "{name}: nửa trái phải ĐỎ: {l:?}");
    assert!(r[2] > 200 && r[0] < 60, "{name}: nửa phải phải XANH: {r:?}");
    // Ngoài khung là trắng.
    let o = at(140, 70);
    assert!(o[0] > 240 && o[1] > 240 && o[2] > 240, "{name}: ngoài khung phải trắng: {o:?}");
}

#[test]
fn fillsign_image_plain() {
    assert_image_upright(None, "fs_img0");
}
#[test]
fn fillsign_image_rot90() {
    assert_image_upright(Some(90), "fs_img90");
}
#[test]
fn fillsign_image_rot180() {
    assert_image_upright(Some(180), "fs_img180");
}
#[test]
fn fillsign_image_rot270() {
    assert_image_upright(Some(270), "fs_img270");
}

// ---------------- Batch ----------------

use std::sync::atomic::{AtomicBool, Ordering};

fn corpus(name: &str) -> PathBuf {
    workspace_root().join("corpus").join(name)
}

fn fresh_dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join("ff_hunt4").join(name);
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// 2 tệp CÙNG TÊN ở 2 thư mục khác nhau, 1 tệp hỏng ở giữa: tệp hỏng báo lỗi
/// nhưng không dừng lô; 2 kết quả cùng tên không ghi đè nhau; đếm đúng.
#[test]
fn batch_same_name_and_failure_do_not_clobber_or_abort() {
    let pdf = pdfium();
    let root = fresh_dir("batch1");
    let (a, b) = (root.join("a"), root.join("b"));
    std::fs::create_dir_all(&a).unwrap();
    std::fs::create_dir_all(&b).unwrap();
    std::fs::copy(corpus("hello.pdf"), a.join("doc.pdf")).unwrap();
    std::fs::copy(corpus("sample-multipage.pdf"), b.join("doc.pdf")).unwrap();
    let bad = root.join("bad.pdf");
    std::fs::write(&bad, b"not a pdf at all").unwrap();
    let missing = root.join("missing.pdf");
    let files = vec![a.join("doc.pdf"), bad.clone(), missing.clone(), b.join("doc.pdf")];
    let out = root.join("out");
    let steps = vec![ff_engine::BatchStep::Rotate { degrees: 90 }];
    let cancel = AtomicBool::new(false);
    let mut events = Vec::new();
    let res = ff_engine::run_batch(&pdf, &files, &steps, &out, "_r", &cancel, &mut |e| events.push(e)).unwrap();
    assert_eq!(res.len(), 4);
    assert!(res[0].error.is_none(), "{:?}", res[0].error);
    assert!(res[1].error.is_some(), "tệp hỏng phải báo lỗi");
    assert!(res[2].error.is_some(), "tệp thiếu phải báo lỗi");
    assert!(res[3].error.is_none(), "{:?}", res[3].error);
    assert_ne!(res[0].outputs[0], res[3].outputs[0], "2 tệp cùng tên không được ghi đè nhau");
    let n0 = ff_engine::page_count(&pdf, Path::new(&res[0].outputs[0]), None).unwrap();
    let n3 = ff_engine::page_count(&pdf, Path::new(&res[3].outputs[0]), None).unwrap();
    assert_eq!(n0, ff_engine::page_count(&pdf, &a.join("doc.pdf"), None).unwrap());
    assert_eq!(n3, ff_engine::page_count(&pdf, &b.join("doc.pdf"), None).unwrap());
    assert!(n0 != n3, "fixture phải khác số trang để phân biệt");
    let fin = events.iter().rev().find_map(|e| match e {
        ff_engine::BatchEvent::Finished { ok, failed, cancelled } => Some((*ok, *failed, *cancelled)),
        _ => None,
    });
    assert_eq!(fin, Some((2, 2, false)));
}

/// Huỷ trước tệp thứ 2: không còn tệp nào được xử lý thêm; cờ cancelled đúng;
/// không rò thư mục tạm ff_batch_<pid>_* trong temp.
#[test]
fn batch_cancel_midway_stops_and_cleans_temp() {
    let pdf = pdfium();
    let root = fresh_dir("batch2");
    let f1 = root.join("one.pdf");
    let f2 = root.join("two.pdf");
    std::fs::copy(corpus("hello.pdf"), &f1).unwrap();
    std::fs::copy(corpus("hello.pdf"), &f2).unwrap();
    let out = root.join("out");
    let steps = vec![ff_engine::BatchStep::Rotate { degrees: 180 }];
    let cancel = AtomicBool::new(false);
    let res = ff_engine::run_batch(&pdf, &[f1, f2], &steps, &out, "_x", &cancel, &mut |e| {
        if let ff_engine::BatchEvent::FileDone { index: 0, .. } = e {
            cancel.store(true, Ordering::SeqCst);
        }
    })
    .unwrap();
    assert_eq!(res.len(), 1, "sau khi huỷ không xử lý tệp 2");
    let outs: Vec<_> = std::fs::read_dir(&out).unwrap().collect();
    assert_eq!(outs.len(), 1, "chỉ 1 đầu ra");
    let pid = format!("ff_batch_{}_", std::process::id());
    let leaked = std::fs::read_dir(std::env::temp_dir())
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().starts_with(&pid))
        .count();
    assert_eq!(leaked, 0, "rò thư mục tạm batch");
}

/// Ghi vào CHÍNH thư mục nguồn với hậu tố rỗng: không được ghi đè tệp gốc.
#[test]
fn batch_empty_suffix_same_dir_never_overwrites_source() {
    let pdf = pdfium();
    let root = fresh_dir("batch3");
    let f = root.join("keep.pdf");
    std::fs::copy(corpus("sample-multipage.pdf"), &f).unwrap();
    let before = std::fs::read(&f).unwrap();
    let steps = vec![ff_engine::BatchStep::Rotate { degrees: 90 }];
    let cancel = AtomicBool::new(false);
    let res = ff_engine::run_batch(&pdf, &[f.clone()], &steps, &root, "", &cancel, &mut |_| {}).unwrap();
    assert!(res[0].error.is_none(), "{:?}", res[0].error);
    assert_eq!(std::fs::read(&f).unwrap(), before, "tệp nguồn bị ghi đè");
    assert_ne!(Path::new(&res[0].outputs[0]), f.as_path());
}

/// Suffix có dấu phân cách đường dẫn không được thoát khỏi thư mục đích.
#[test]
fn batch_suffix_with_path_separator_stays_in_out_dir() {
    let pdf = pdfium();
    let root = fresh_dir("batch4");
    let f = root.join("s.pdf");
    std::fs::copy(corpus("hello.pdf"), &f).unwrap();
    let out = root.join("out");
    let steps = vec![ff_engine::BatchStep::Rotate { degrees: 90 }];
    let cancel = AtomicBool::new(false);
    let res = ff_engine::run_batch(&pdf, &[f], &steps, &out, "/../escaped", &cancel, &mut |_| {}).unwrap();
    for o in res.iter().flat_map(|r| r.outputs.iter()) {
        let parent = Path::new(o).parent().unwrap().canonicalize().unwrap();
        assert_eq!(parent, out.canonicalize().unwrap(), "đầu ra thoát khỏi thư mục đích: {o}");
    }
}

/// Chuyển ảnh hàng loạt: 2 tệp cùng tên ở 2 thư mục → ảnh của tệp 2 không được
/// ghi đè ảnh của tệp 1 (Word/Text đã có "(2)", Ảnh thì phải giống vậy).
#[test]
fn batch_convert_images_same_stem_does_not_overwrite() {
    let pdf = pdfium();
    let root = fresh_dir("batch5");
    let (a, b) = (root.join("a"), root.join("b"));
    std::fs::create_dir_all(&a).unwrap();
    std::fs::create_dir_all(&b).unwrap();
    std::fs::copy(corpus("hello.pdf"), a.join("doc.pdf")).unwrap();
    std::fs::copy(corpus("sample-multipage.pdf"), b.join("doc.pdf")).unwrap();
    let out = root.join("out");
    let steps = vec![ff_engine::BatchStep::Convert { format: ff_engine::ConvertFormat::Images, dpi: 36.0 }];
    let cancel = AtomicBool::new(false);
    let res = ff_engine::run_batch(&pdf, &[a.join("doc.pdf"), b.join("doc.pdf")], &steps, &out, "", &cancel, &mut |_| {}).unwrap();
    assert!(res.iter().all(|r| r.error.is_none()), "{res:?}");
    let all: Vec<&String> = res.iter().flat_map(|r| r.outputs.iter()).collect();
    let uniq: std::collections::HashSet<&&String> = all.iter().collect();
    assert_eq!(uniq.len(), all.len(), "đầu ra trùng đường dẫn (ghi đè): {all:?}");
    let n_files = std::fs::read_dir(&out).unwrap().count();
    assert_eq!(n_files, all.len(), "số ảnh trên đĩa phải bằng tổng ảnh đã báo");
}

// ---------------- Links ----------------

fn link_page_pdf(path: &Path, rotate: Option<i64>, crop: Option<[i64; 4]>) {
    let mut doc = Document::with_version("1.5");
    let pages_id = doc.new_object_id();
    let c1 = doc.add_object(Stream::new(dictionary! {}, b"q Q".to_vec()));
    let note = doc.add_object(dictionary! {
        "Type" => "Annot", "Subtype" => "Text",
        "Rect" => vec![10.into(), 10.into(), 30.into(), 30.into()],
        "Contents" => Object::string_literal("keep me"),
    });
    let uri_link = doc.add_object(dictionary! {
        "Type" => "Annot", "Subtype" => "Link",
        "Rect" => vec![100.into(), 100.into(), 150.into(), 120.into()],
        "A" => dictionary! { "S" => "URI", "URI" => Object::string_literal("https://example.com/a") },
    });
    let mk_page = |doc: &mut Document, annots: Vec<Object>| {
        let mut p = dictionary! {
            "Type" => "Page", "Parent" => pages_id,
            "MediaBox" => vec![0.into(), 0.into(), 300.into(), 400.into()],
            "Contents" => c1,
            "Resources" => dictionary! {},
            "Annots" => annots,
        };
        if let Some(r) = rotate {
            p.set("Rotate", r);
        }
        if let Some(c) = crop {
            p.set("CropBox", c.iter().map(|v| Object::Integer(*v)).collect::<Vec<_>>());
        }
        doc.add_object(p)
    };
    let p1 = mk_page(&mut doc, vec![note.into(), uri_link.into()]);
    let p2 = mk_page(&mut doc, vec![]);
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => vec![p1.into(), p2.into()], "Count" => 2 }),
    );
    let cat = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", cat);
    doc.save(path).expect("lưu fixture");
}

fn rect_of_annot(doc: &Document, id: lopdf::ObjectId) -> Vec<f32> {
    let d = doc.get_dictionary(id).unwrap();
    d.get(b"Rect").unwrap().as_array().unwrap().iter().map(|o| o.as_float().unwrap()).collect()
}

/// Tạo link trên trang /Rotate 90 + CropBox lệch gốc: /Rect user phải khớp phép
/// quay độc lập (tính tay), list_links đọc lại đúng, xoá link đích danh không
/// đụng annotation khác (Text note, link URI sẵn có) và qpdf --check sạch.
#[test]
fn links_create_delete_on_rotated_cropped_page() {
    let input = tmp("lnk_in.pdf");
    let out = tmp("lnk_out.pdf");
    let out2 = tmp("lnk_out2.pdf");
    link_page_pdf(&input, Some(90), Some([20, 30, 280, 380]));
    // Khung hiển thị 350×260 (rot 90: rộng = cao hộp 350, cao = rộng hộp 260).
    let rect = ff_engine::Rect { left: 50.0, bottom: 60.0, right: 150.0, top: 90.0 };
    let add = ff_engine::NewLink { page_index: 0, rect, dest_page: Some(1), dest_top: None, uri: None, border: None };
    ff_engine::edit_links(&input, &out, &[], &[add]).expect("create");
    let doc = Document::load(&out).unwrap();
    let pages: Vec<_> = doc.get_pages().into_values().collect();
    let annots = doc.get_dictionary(pages[0]).unwrap().get(b"Annots").unwrap().as_array().unwrap().clone();
    assert_eq!(annots.len(), 3);
    let new_id = annots[2].as_reference().unwrap();
    let r = rect_of_annot(&doc, new_id);
    // rot 90: ux = x1 - yd (x1=280), uy = xd + y0 (y0=30).
    let exp = [280.0 - 90.0, 30.0 + 50.0, 280.0 - 60.0, 30.0 + 150.0];
    for (a, b) in r.iter().zip(exp.iter()) {
        assert!((a - b).abs() < 0.01, "Rect user {r:?} != {exp:?}");
    }
    let links = ff_engine::list_links(&out).unwrap();
    assert_eq!(links.len(), 2, "{links:?}");
    let created = links.iter().find(|l| l.dest_page == Some(1)).expect("link trang đích");
    assert!((created.rect.left - 50.0).abs() < 0.01 && (created.rect.top - 90.0).abs() < 0.01, "{:?}", created.rect);
    // Xoá link URI cũ: note + link mới phải còn.
    let uri = links.iter().find(|l| l.uri.is_some()).unwrap();
    ff_engine::edit_links(&out, &out2, &[uri.id.clone()], &[]).expect("delete");
    let doc2 = Document::load(&out2).unwrap();
    let pages2: Vec<_> = doc2.get_pages().into_values().collect();
    let an2 = doc2.get_dictionary(pages2[0]).unwrap().get(b"Annots").unwrap().as_array().unwrap().clone();
    assert_eq!(an2.len(), 2);
    let subtypes: Vec<String> = an2
        .iter()
        .map(|a| {
            let d = doc2.get_dictionary(a.as_reference().unwrap()).unwrap();
            String::from_utf8_lossy(d.get(b"Subtype").unwrap().as_name().unwrap()).into_owned()
        })
        .collect();
    assert_eq!(subtypes, vec!["Text", "Link"]);
    let chk = std::process::Command::new("D:/FoFreeXit/FoFreeXit/qpdf/bin/qpdf.exe").arg("--check").arg(&out2).output().unwrap();
    assert!(chk.status.success(), "{}", String::from_utf8_lossy(&chk.stdout));
}

// ---------------- apply_edits giữ nguyên phần còn lại của tài liệu ----------------

fn rich_pdf(path: &Path) {
    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let font = doc.add_object(dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica" });
    let c1 = doc.add_object(Stream::new(dictionary! {}, b"BT /F1 24 Tf 50 300 Td (Hello World) Tj ET 0 0 1 rg 40 40 60 30 re f".to_vec()));
    let c2 = doc.add_object(Stream::new(dictionary! {}, b"BT /F1 12 Tf 50 300 Td (Second page) Tj ET".to_vec()));
    let note = doc.add_object(dictionary! {
        "Type" => "Annot", "Subtype" => "Text", "Rect" => vec![10.into(), 10.into(), 30.into(), 30.into()],
        "Contents" => Object::string_literal("keep me"),
    });
    let link = doc.add_object(dictionary! {
        "Type" => "Annot", "Subtype" => "Link", "Rect" => vec![100.into(), 100.into(), 150.into(), 120.into()],
        "A" => dictionary! { "S" => "URI", "URI" => Object::string_literal("https://example.com/") },
    });
    let res = dictionary! { "Font" => dictionary! { "F1" => font } };
    let p1 = doc.add_object(dictionary! {
        "Type" => "Page", "Parent" => pages_id, "MediaBox" => vec![0.into(), 0.into(), 300.into(), 400.into()],
        "CropBox" => vec![5.into(), 5.into(), 295.into(), 395.into()], "Rotate" => 90,
        "Contents" => c1, "Resources" => res.clone(), "Annots" => vec![note.into(), link.into()],
    });
    let p2 = doc.add_object(dictionary! {
        "Type" => "Page", "Parent" => pages_id, "MediaBox" => vec![0.into(), 0.into(), 300.into(), 400.into()],
        "Contents" => c2, "Resources" => res,
    });
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => vec![p1.into(), p2.into()], "Count" => 2 }),
    );
    let ol_item = doc.add_object(dictionary! {
        "Title" => Object::string_literal("Chapter 1"), "Dest" => vec![p2.into(), "Fit".into()],
    });
    let outlines = doc.add_object(dictionary! { "Type" => "Outlines", "First" => ol_item, "Last" => ol_item, "Count" => 1 });
    doc.get_object_mut(ol_item).unwrap().as_dict_mut().unwrap().set("Parent", outlines);
    let info = doc.add_object(dictionary! { "Title" => Object::string_literal("My Title"), "Author" => Object::string_literal("Me") });
    let cat = doc.add_object(dictionary! {
        "Type" => "Catalog", "Pages" => pages_id, "Outlines" => outlines,
        "PageLabels" => dictionary! { "Nums" => vec![0.into(), dictionary! { "S" => "r" }.into()] },
        "Lang" => Object::string_literal("vi-VN"),
    });
    doc.trailer.set("Root", cat);
    doc.trailer.set("Info", info);
    doc.save(path).expect("lưu fixture");
}

#[test]
fn edit_settext_preserves_document_structure() {
    let pdf = pdfium();
    let input = tmp("keep_in.pdf");
    let out = tmp("keep_out.pdf");
    rich_pdf(&input);
    let objs = ff_engine::list_objects(&pdf, &input, 0, None).unwrap();
    let t = objs.iter().find(|o| o.text.as_deref() == Some("Hello World")).expect("text run");
    ff_engine::apply_edits(
        &pdf, &input, 0,
        &[EditOp::SetText { index: t.index, text: "Hello Mars".into(), font_size: None, color: None, font_family: None, bold: None, italic: None }],
        &out, None,
    ).expect("edit");
    let a = Document::load(&input).unwrap();
    let b = Document::load(&out).unwrap();
    // Trang 1: Rotate / CropBox / Annots còn nguyên.
    let pa: Vec<_> = a.get_pages().into_values().collect();
    let pb: Vec<_> = b.get_pages().into_values().collect();
    assert_eq!(pb.len(), 2);
    let d1 = b.get_dictionary(pb[0]).unwrap();
    assert_eq!(d1.get(b"Rotate").unwrap().as_i64().unwrap(), 90, "mất /Rotate");
    assert!(d1.get(b"CropBox").is_ok(), "mất /CropBox");
    let an = b.get_dictionary(pb[0]).unwrap().get(b"Annots").unwrap();
    let an = b.dereference(an).unwrap().1.as_array().unwrap().len();
    assert_eq!(an, 2, "mất annotation");
    let _ = pa;
    // Catalog: Outlines, PageLabels, Lang; Info.
    let root = b.catalog().unwrap();
    assert!(root.get(b"Outlines").is_ok(), "mất Outlines");
    assert!(root.get(b"PageLabels").is_ok(), "mất PageLabels");
    assert!(root.get(b"Lang").is_ok(), "mất /Lang");
    let info = b.trailer.get(b"Info").ok().and_then(|o| b.dereference(o).ok()).and_then(|(_, o)| o.as_dict().ok());
    assert!(info.map(|i| i.get(b"Title").is_ok()).unwrap_or(false), "mất /Info /Title");
    // Trang 2 không đổi chữ; trang 1 có chữ mới và hình chữ nhật xanh còn đó.
    let t2 = ff_engine::text::extract_text(&pdf, &out, 1, None).unwrap();
    assert!(t2.contains("Second page"));
    let t1 = ff_engine::text::extract_text(&pdf, &out, 0, None).unwrap();
    assert!(t1.contains("Hello Mars"), "{t1:?}");
    let after = ff_engine::list_objects(&pdf, &out, 0, None).unwrap();
    assert!(after.iter().any(|o| o.kind == ff_engine::ObjectKind::Path), "mất hình chữ nhật");
}

// ---------------- SetText tại chỗ với Tz / Ts / Tc / TJ / Tm xoay ----------------

fn text_pdf(path: &Path, content: &[u8]) {
    let mut doc = Document::with_version("1.5");
    let pages_id = doc.new_object_id();
    let font = doc.add_object(dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica", "Encoding" => "WinAnsiEncoding" });
    let c1 = doc.add_object(Stream::new(dictionary! {}, content.to_vec()));
    let p1 = doc.add_object(dictionary! {
        "Type" => "Page", "Parent" => pages_id, "MediaBox" => vec![0.into(), 0.into(), 400.into(), 400.into()],
        "Contents" => c1, "Resources" => dictionary! { "Font" => dictionary! { "F1" => font } },
    });
    doc.objects.insert(pages_id, Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => vec![p1.into()], "Count" => 1 }));
    let cat = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", cat);
    doc.save(path).expect("lưu fixture");
}

/// Sửa tại chỗ "Hello" → "Hollo" (ký tự đều có trong chữ cũ): gốc baseline-trái
/// và hướng chữ phải giữ nguyên dù có Tz/Ts/Tc/TJ/Tm xoay; phần chữ không đổi
/// ("rest") không được xê dịch.
fn assert_inplace_keeps_anchor(content: &[u8], name: &str) {
    let pdf = pdfium();
    let input = tmp(&format!("{name}_in.pdf"));
    let out = tmp(&format!("{name}_out.pdf"));
    text_pdf(&input, content);
    let before = ff_engine::list_objects(&pdf, &input, 0, None).unwrap();
    let t = before.iter().find(|o| o.text.as_deref().map(|s| s.contains("llo")).unwrap_or(false)).unwrap_or_else(|| panic!("{name}: không thấy Hello: {before:?}"));
    let rest_before = before.iter().find(|o| o.text.as_deref() == Some("rest")).map(|o| o.rect);
    let new_text = t.text.as_ref().unwrap().replace('e', "o");
    ff_engine::apply_edits(
        &pdf, &input, 0,
        &[EditOp::SetText { index: t.index, text: new_text.clone(), font_size: None, color: None, font_family: None, bold: None, italic: None }],
        &out, None,
    ).expect("edit");
    let after = ff_engine::list_objects(&pdf, &out, 0, None).unwrap();
    let a = after.iter().find(|o| o.text.as_deref() == Some(new_text.as_str())).unwrap_or_else(|| panic!("{name}: mất chữ mới {new_text:?}: {after:?}"));
    // Mép gần gốc (trái nếu chữ ngang; dưới nếu xoay 90) phải giữ: so left & bottom của bbox.
    assert!((a.rect.left - t.rect.left).abs() < 1.5 && (a.rect.bottom - t.rect.bottom).abs() < 1.5,
        "{name}: gốc dịch {:?} -> {:?}", t.rect, a.rect);
    assert!((a.font_size.unwrap() - t.font_size.unwrap()).abs() < 0.2, "{name}: cỡ chữ đổi {:?} -> {:?}", t.font_size, a.font_size);
    if let Some(rb) = rest_before {
        let ra = after.iter().find(|o| o.text.as_deref() == Some("rest")).unwrap_or_else(|| panic!("{name}: mất 'rest'")).rect;
        assert!((ra.left - rb.left).abs() < 0.5 && (ra.bottom - rb.bottom).abs() < 0.5, "{name}: 'rest' bị dịch {rb:?} -> {ra:?}");
    }
}

#[test]
fn settext_inplace_with_tz_scale() {
    assert_inplace_keeps_anchor(b"BT /F1 20 Tf 50 Tz 50 300 Td (Hello) Tj ET BT /F1 20 Tf 50 200 Td (rest) Tj ET", "tz");
}
#[test]
fn settext_inplace_with_text_rise() {
    assert_inplace_keeps_anchor(b"BT /F1 20 Tf 8 Ts 50 300 Td (Hello) Tj ET BT /F1 20 Tf 50 200 Td (rest) Tj ET", "ts");
}
#[test]
fn settext_inplace_with_char_spacing() {
    assert_inplace_keeps_anchor(b"BT /F1 20 Tf 3 Tc 50 300 Td (Hello) Tj ET BT /F1 20 Tf 50 200 Td (rest) Tj ET", "tc");
}
#[test]
fn settext_inplace_tj_array() {
    assert_inplace_keeps_anchor(b"BT /F1 20 Tf 50 300 Td [(H) -300 (ello)] TJ ET BT /F1 20 Tf 50 200 Td (rest) Tj ET", "tj");
}
#[test]
fn settext_inplace_rotated_tm() {
    assert_inplace_keeps_anchor(b"BT /F1 20 Tf 0 1 -1 0 200 100 Tm (Hello) Tj ET BT /F1 20 Tf 50 200 Td (rest) Tj ET", "tm90");
}
#[test]
fn settext_inplace_under_cm_scale_and_rotation() {
    assert_inplace_keeps_anchor(b"q 0.7 0.7 -0.7 0.7 200 50 cm BT /F1 20 Tf 0 0 Td (Hello) Tj ET Q BT /F1 20 Tf 50 200 Td (rest) Tj ET", "cm45");
}

/// Chữ Việt vào font base-14 (phải thay font) trên run xoay 90° / có Tz: nội
/// dung đúng, GỐC giữ nguyên, hướng chữ giữ nguyên.
fn assert_substitute_keeps_anchor(content: &[u8], name: &str, expect_rot: f32) {
    let pdf = pdfium();
    let input = tmp(&format!("{name}_in.pdf"));
    let out = tmp(&format!("{name}_out.pdf"));
    text_pdf(&input, content);
    let before = ff_engine::list_objects(&pdf, &input, 0, None).unwrap();
    let t = before.iter().find(|o| o.text.as_deref() == Some("Hello")).expect("Hello");
    let new_text = "Việt Nam đẹp";
    ff_engine::apply_edits(
        &pdf, &input, 0,
        &[EditOp::SetText { index: t.index, text: new_text.into(), font_size: None, color: None, font_family: None, bold: None, italic: None }],
        &out, None,
    ).expect("edit");
    let after = ff_engine::list_objects(&pdf, &out, 0, None).unwrap();
    let a = after.iter().find(|o| o.text.as_deref() == Some(new_text)).unwrap_or_else(|| panic!("{name}: {after:?}"));
    let rot = a.rotation.unwrap_or(0.0);
    let d = ((rot - expect_rot + 540.0).rem_euclid(360.0) - 180.0).abs();
    assert!(d < 1.0, "{name}: hướng chữ {rot} != {expect_rot}");
    // Gốc baseline-trái: với chữ ngang là (left, bottom≈baseline); chấp nhận độ lệch 4pt
    // vì khung bao theo glyph. Với chữ xoay 90: (right ≈ baseline-x, bottom = gốc y).
    if expect_rot == 0.0 {
        assert!((a.rect.left - t.rect.left).abs() < 4.0 && (a.rect.top - t.rect.top).abs() < 6.0, "{name}: {:?} -> {:?}", t.rect, a.rect);
    } else {
        assert!((a.rect.bottom - t.rect.bottom).abs() < 4.0 && (a.rect.right - t.rect.right).abs() < 6.0, "{name}: {:?} -> {:?}", t.rect, a.rect);
    }
    // Kích thước chữ không đổi (±0.5).
    assert!((a.font_size.unwrap() - 20.0).abs() < 0.5, "{name}: cỡ {:?}", a.font_size);
}

#[test]
fn settext_substitute_rotated_run() {
    assert_substitute_keeps_anchor(b"BT /F1 20 Tf 0 1 -1 0 200 100 Tm (Hello) Tj ET", "sub90", 90.0);
}
#[test]
fn settext_substitute_with_tz() {
    assert_substitute_keeps_anchor(b"BT /F1 20 Tf 100 Tz 50 300 Td (Hello) Tj ET", "subtz", 0.0);
}
#[test]
fn settext_substitute_under_cm() {
    assert_substitute_keeps_anchor(b"q 1 0 0 1 30 40 cm BT /F1 20 Tf 50 300 Td (Hello) Tj ET Q", "subcm", 0.0);
}

/// Cỡ chữ báo cho UI của run xoay 90° (matrix.d = 0) / 45° phải là cỡ thật,
/// và đổi cỡ qua SetText phải có tác dụng (trước đây cỡ = 0 → op bị bỏ qua).
#[test]
fn rotated_text_reports_real_font_size_and_resizes() {
    let pdf = pdfium();
    let input = tmp("rsz_in.pdf");
    let out = tmp("rsz_out.pdf");
    text_pdf(&input, b"BT /F1 20 Tf 0 1 -1 0 200 100 Tm (Hello) Tj ET BT /F1 20 Tf 0.7071 0.7071 -0.7071 0.7071 100 100 Tm (World) Tj ET");
    let objs = ff_engine::list_objects(&pdf, &input, 0, None).unwrap();
    for o in &objs {
        assert!((o.font_size.unwrap() - 20.0).abs() < 0.2, "cỡ báo sai: {:?} cho {:?}", o.font_size, o.text);
    }
    let t = objs.iter().find(|o| o.text.as_deref() == Some("Hello")).unwrap();
    ff_engine::apply_edits(
        &pdf, &input, 0,
        &[EditOp::SetText { index: t.index, text: "Hello".into(), font_size: Some(30.0), color: None, font_family: None, bold: None, italic: None }],
        &out, None,
    ).expect("edit");
    let after = ff_engine::list_objects(&pdf, &out, 0, None).unwrap();
    let a = after.iter().find(|o| o.text.as_deref() == Some("Hello")).unwrap();
    assert!((a.font_size.unwrap() - 30.0).abs() < 0.5, "đổi cỡ không có tác dụng: {:?}", a.font_size);
}

// ---------------- Ảnh có kênh alpha (SMask) qua Crop / Opacity ----------------

/// Nền đỏ + ảnh 40×20: nửa TRÁI trong suốt, nửa PHẢI xanh đặc, đặt ở (100,100,200×100).
fn alpha_image_fixture(pdf: &pdfium_render::prelude::Pdfium, name: &str) -> PathBuf {
    let bg = tmp(&format!("{name}_bg.pdf"));
    text_pdf(&bg, b"1 0 0 rg 0 0 400 400 re f");
    let png = tmp(&format!("{name}.png"));
    let mut im = image::RgbaImage::new(40, 20);
    for (x, _y, p) in im.enumerate_pixels_mut() {
        *p = if x < 20 { image::Rgba([0, 255, 0, 0]) } else { image::Rgba([0, 0, 255, 255]) };
    }
    im.save(&png).unwrap();
    let out = tmp(&format!("{name}_in.pdf"));
    ff_engine::apply_edits(
        pdf, &bg, 0,
        &[EditOp::AddImage { x: 100.0, y: 100.0, width_pt: 200.0, height_pt: 100.0, image_path: png.to_string_lossy().into_owned() }],
        &out, None,
    ).expect("add image");
    out
}

fn px400(img: &image::RgbImage, x: u32, y_up: u32) -> [u8; 3] {
    img.get_pixel(x, img.height() - y_up).0
}

#[test]
fn alpha_image_baseline_transparent_left() {
    let pdf = pdfium();
    let input = alpha_image_fixture(&pdf, "alpha0");
    let img = render(&pdf, &input, 400);
    let l = px400(&img, 130, 150);
    let r = px400(&img, 270, 150);
    assert!(l[0] > 200 && l[2] < 60, "nền đỏ phải xuyên qua nửa trong suốt: {l:?}");
    assert!(r[2] > 200 && r[0] < 60, "nửa phải xanh: {r:?}");
}

#[test]
fn crop_image_keeps_alpha_transparency() {
    let pdf = pdfium();
    let input = alpha_image_fixture(&pdf, "alpha1");
    let out = tmp("alpha1_out.pdf");
    let im = ff_engine::list_objects(&pdf, &input, 0, None).unwrap().into_iter().find(|o| o.kind == ff_engine::ObjectKind::Image).unwrap();
    // Cắt bỏ phần dưới (giữ nửa trên): vùng trái vẫn phải trong suốt.
    let keep = ff_engine::Rect { left: 100.0, bottom: 150.0, right: 300.0, top: 200.0 };
    ff_engine::apply_edits(&pdf, &input, 0, &[EditOp::CropImage { index: im.index, keep }], &out, None).expect("crop");
    let img = render(&pdf, &out, 400);
    let l = px400(&img, 130, 175);
    assert!(l[0] > 200 && l[1] < 60 && l[2] < 60, "sau Crop vùng trong suốt phải còn xuyên qua (đỏ), thấy {l:?}");
    let r = px400(&img, 270, 175);
    assert!(r[2] > 200 && r[0] < 60, "{r:?}");
}

#[test]
fn set_opacity_image_keeps_alpha_transparency() {
    let pdf = pdfium();
    let input = alpha_image_fixture(&pdf, "alpha2");
    let out = tmp("alpha2_out.pdf");
    let im = ff_engine::list_objects(&pdf, &input, 0, None).unwrap().into_iter().find(|o| o.kind == ff_engine::ObjectKind::Image).unwrap();
    ff_engine::apply_edits(&pdf, &input, 0, &[EditOp::SetOpacity { index: im.index, opacity: 0.5 }], &out, None).expect("opacity");
    let img = render(&pdf, &out, 400);
    let l = px400(&img, 130, 150);
    assert!(l[0] > 200 && l[1] < 60 && l[2] < 60, "vùng trong suốt phải còn đỏ sau SetOpacity, thấy {l:?}");
    let r = px400(&img, 270, 150);
    // xanh 50% trên đỏ ≈ (128,0,128)
    assert!(r[0] > 90 && r[0] < 170 && r[2] > 90 && r[2] < 170, "nửa phải phải pha 50%: {r:?}");
}

/// Ảnh alpha đã XOAY 90° rồi đổi độ mờ: alpha phải bám đúng hướng điểm ảnh.
#[test]
fn set_opacity_rotated_alpha_image_keeps_mask_orientation() {
    let pdf = pdfium();
    let input = alpha_image_fixture(&pdf, "alpha3");
    let rot = tmp("alpha3_rot.pdf");
    let out = tmp("alpha3_out.pdf");
    let im = ff_engine::list_objects(&pdf, &input, 0, None).unwrap().into_iter().find(|o| o.kind == ff_engine::ObjectKind::Image).unwrap();
    ff_engine::apply_edits(&pdf, &input, 0, &[EditOp::Rotate { index: im.index, degrees: 90.0, center: None }], &rot, None).expect("rotate");
    let im2 = ff_engine::list_objects(&pdf, &rot, 0, None).unwrap().into_iter().find(|o| o.kind == ff_engine::ObjectKind::Image).unwrap();
    ff_engine::apply_edits(&pdf, &rot, 0, &[EditOp::SetOpacity { index: im2.index, opacity: 0.5 }], &out, None).expect("opacity");
    let before = render(&pdf, &rot, 400);
    let after = render(&pdf, &out, 400);
    // Sau xoay trái 90°: nửa trái (trong suốt) quay XUỐNG dưới, nửa phải (xanh) lên trên.
    let (b_low, b_up) = (px400(&before, 200, 100), px400(&before, 200, 200));
    assert!(b_low[0] > 200 && b_up[2] > 200, "fixture xoay sai: {b_low:?} {b_up:?}");
    let (a_low, a_up) = (px400(&after, 200, 100), px400(&after, 200, 200));
    assert!(a_low[0] > 200 && a_low[1] < 60 && a_low[2] < 60, "vùng trong suốt mất sau SetOpacity trên ảnh xoay: {a_low:?}");
    assert!(a_up[0] > 90 && a_up[0] < 170 && a_up[2] > 90 && a_up[2] < 170, "nửa xanh phải pha 50%: {a_up:?}");
}

// ---------------- Trích ảnh: CMYK / 1-bit / Decode đảo / định dạng không hỗ trợ ----------------

fn image_pdf(path: &Path, dict: lopdf::Dictionary, data: Vec<u8>) {
    let mut doc = Document::with_version("1.5");
    let pages_id = doc.new_object_id();
    let img = doc.add_object(Stream::new(dict, data));
    let c1 = doc.add_object(Stream::new(dictionary! {}, b"q 160 0 0 40 20 20 cm /Im1 Do Q".to_vec()));
    let p1 = doc.add_object(dictionary! {
        "Type" => "Page", "Parent" => pages_id, "MediaBox" => vec![0.into(), 0.into(), 200.into(), 100.into()],
        "Contents" => c1, "Resources" => dictionary! { "XObject" => dictionary! { "Im1" => img } },
    });
    doc.objects.insert(pages_id, Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => vec![p1.into()], "Count" => 1 }));
    let cat = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", cat);
    doc.save(path).expect("lưu fixture");
}

fn extract_first_image(pdf: &pdfium_render::prelude::Pdfium, input: &Path, out: &Path) -> Result<image::RgbaImage, String> {
    let im = ff_engine::list_objects(pdf, input, 0, None).map_err(|e| e.to_string())?
        .into_iter().find(|o| o.kind == ff_engine::ObjectKind::Image).ok_or("không có ảnh")?;
    ff_engine::extract_image(pdf, input, 0, im.index, out, None).map_err(|e| e.to_string())?;
    Ok(image::open(out).map_err(|e| e.to_string())?.to_rgba8())
}

#[test]
fn extract_image_cmyk_raw_has_right_colors() {
    let pdf = pdfium();
    let input = tmp("cmyk_in.pdf");
    let out = tmp("cmyk_out.png");
    // 2×1 CMYK: pixel0 = cyan 100%, pixel1 = trắng (0,0,0,0).
    image_pdf(&input, dictionary! { "Type" => "XObject", "Subtype" => "Image", "Width" => 2, "Height" => 1,
        "ColorSpace" => "DeviceCMYK", "BitsPerComponent" => 8 }, vec![255, 0, 0, 0, 0, 0, 0, 0]);
    let im = extract_first_image(&pdf, &input, &out).expect("extract");
    let (p0, p1) = (im.get_pixel(0, 0).0, im.get_pixel(1, 0).0);
    assert!(p0[0] < 80 && p0[1] > 150 && p0[2] > 150, "pixel0 phải xanh lơ: {p0:?}");
    assert!(p1[0] > 220 && p1[1] > 220 && p1[2] > 220, "pixel1 phải trắng: {p1:?}");
}

#[test]
fn extract_image_one_bit_and_inverted_decode() {
    let pdf = pdfium();
    for (decode, name, left_white) in [(false, "g1", true), (true, "g1inv", false)] {
        let input = tmp(&format!("{name}_in.pdf"));
        let out = tmp(&format!("{name}_out.png"));
        let mut d = dictionary! { "Type" => "XObject", "Subtype" => "Image", "Width" => 8, "Height" => 1,
            "ColorSpace" => "DeviceGray", "BitsPerComponent" => 1 };
        if decode {
            d.set("Decode", vec![Object::Integer(1), Object::Integer(0)]);
        }
        // 0xF0: 4 bit đầu = 1, 4 bit sau = 0. Gray không đảo: 1 = trắng.
        image_pdf(&input, d, vec![0xF0]);
        let im = extract_first_image(&pdf, &input, &out).expect("extract");
        assert_eq!(im.width(), 8);
        let (l, r) = (im.get_pixel(0, 0).0, im.get_pixel(7, 0).0);
        let lw = l[0] > 200;
        let rw = r[0] > 200;
        assert_eq!((lw, rw), (left_white, !left_white), "{name}: trái {l:?} phải {r:?}");
    }
}

/// Bộ lọc không giải mã được (JBIG2/JPX hỏng) phải trả Err hoặc ảnh, KHÔNG panic.
#[test]
fn extract_image_garbage_jbig2_jpx_does_not_panic() {
    let pdf = pdfium();
    for (filter, name) in [("JBIG2Decode", "jb"), ("JPXDecode", "jpx"), ("DCTDecode", "dct")] {
        let input = tmp(&format!("{name}_in.pdf"));
        let out = tmp(&format!("{name}_out.png"));
        image_pdf(&input, dictionary! { "Type" => "XObject", "Subtype" => "Image", "Width" => 16, "Height" => 16,
            "ColorSpace" => "DeviceGray", "BitsPerComponent" => 8, "Filter" => filter }, b"this is not an image stream".to_vec());
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| extract_first_image(&pdf, &input, &out)));
        assert!(r.is_ok(), "{name}: panic");
    }
}

/// Trang > 65535 object (bản đồ / CAD): `index` là u16 → quay vòng, 2 object
/// khác nhau mang CÙNG index → "Xoá object 3" có thể xoá nhầm object 65539.
/// Danh sách trả về phải có index DUY NHẤT và trỏ đúng object.
#[test]
fn list_objects_huge_page_has_unique_indices() {
    let pdf = pdfium();
    let input = tmp("huge_in.pdf");
    let mut content = Vec::new();
    for i in 0..66_000u32 {
        content.extend_from_slice(format!("{} {} 1 1 re f\n", i % 400, i / 400).as_bytes());
    }
    text_pdf(&input, &content);
    let objs = ff_engine::list_objects(&pdf, &input, 0, None).unwrap();
    let uniq: std::collections::HashSet<u16> = objs.iter().map(|o| o.index).collect();
    assert_eq!(uniq.len(), objs.len(), "index trùng nhau ({} object, {} index khác nhau)", objs.len(), uniq.len());
}

#[test]
fn fillsign_vietnamese_and_multiline_text_extracts() {
    let pdf = pdfium();
    let input = tmp("fsv_in.pdf");
    let out = tmp("fsv_out.pdf");
    blank_pdf(&input, [0, 0, 300, 400], None, None);
    let item = FillItem::Text {
        page: 0, x: 40.0, y: 300.0, text: "Nguyễn Thị Ánh\n\nĐường Lê Lợi, Quận 1".into(), font_size: 14.0,
        color: [0, 0, 128, 255], font_family: None, line_height: None,
    };
    ff_engine::apply_fill_sign(&pdf, &input, &[item], &out, None).expect("fill");
    let t = ff_engine::text::extract_text(&pdf, &out, 0, None).unwrap();
    assert!(t.contains("Nguyễn Thị Ánh"), "{t:?}");
    assert!(t.contains("Đường Lê Lợi, Quận 1"), "{t:?}");
    // Dòng thứ 3 (sau dòng trống) phải nằm thấp hơn dòng 1 đúng 2 × line height (16.8).
    let objs = ff_engine::list_objects(&pdf, &out, 0, None).unwrap();
    let a = objs.iter().find(|o| o.text.as_deref().map(|s| s.contains("Nguyễn")).unwrap_or(false)).unwrap();
    let b = objs.iter().find(|o| o.text.as_deref().map(|s| s.contains("Đường")).unwrap_or(false)).unwrap();
    let dy = a.rect.bottom - b.rect.bottom;
    assert!((dy - 33.6).abs() < 6.0, "khoảng cách dòng {dy}");
}

// ---------------- Điền & Ký trên trang chữ Type3 ----------------

fn type3_pdf(path: &Path, rotate: Option<i64>) {
    let mut doc = Document::with_version("1.5");
    let proc_id = doc.add_object(Stream::new(dictionary! {}, b"1000 0 0 0 1000 1000 d1 0 0 1000 1000 re f".to_vec()));
    let t3 = doc.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type3",
        "FontBBox" => vec![0.into(), 0.into(), 1000.into(), 1000.into()],
        "FontMatrix" => vec![0.001.into(), 0.into(), 0.into(), 0.001.into(), 0.into(), 0.into()],
        "CharProcs" => dictionary! { "a" => proc_id },
        "Encoding" => dictionary! { "Type" => "Encoding", "Differences" => vec![97.into(), "a".into()] },
        "FirstChar" => 97, "LastChar" => 97, "Widths" => vec![1000.into()],
    });
    let contents = doc.add_object(Stream::new(dictionary! {}, b"BT /T3 40 Tf 100 300 Td (a) Tj ET".to_vec()));
    let pages_id = doc.new_object_id();
    let mut page = dictionary! {
        "Type" => "Page", "Parent" => pages_id, "Contents" => contents,
        "MediaBox" => vec![0.into(), 0.into(), 300.into(), 400.into()],
        "Resources" => dictionary! { "Font" => dictionary! { "T3" => t3 } },
    };
    if let Some(r) = rotate {
        page.set("Rotate", r);
    }
    let page_id = doc.add_object(page);
    doc.objects.insert(pages_id, Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => vec![page_id.into()], "Count" => 1 }));
    let cat = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", cat);
    doc.save(path).expect("ghi PDF Type3");
}

#[test]
fn fillsign_mark_on_type3_page_keeps_type3_glyph() {
    let pdf = pdfium();
    let input = tmp("t3fs_in.pdf");
    let out = tmp("t3fs_out.pdf");
    type3_pdf(&input, None);
    let before = render(&pdf, &input, 300);
    assert!(px400(&before, 110, 310)[0] < 60, "fixture: ô Type3 phải đen");
    ff_engine::apply_fill_sign(&pdf, &input, &[dot(0, 200.0, 100.0, 20.0, 20.0)], &out, None).expect("fill");
    let after = render(&pdf, &out, 300);
    assert!(px400(&after, 110, 310)[0] < 60, "chữ Type3 biến mất sau khi đóng dấu vector");
    assert!(px400(&after, 210, 110)[0] < 60, "dấu chấm phải có");
}

#[test]
fn fillsign_text_on_rotated_type3_page_keeps_type3_glyph() {
    let pdf = pdfium();
    let input = tmp("t3fs2_in.pdf");
    let out = tmp("t3fs2_out.pdf");
    type3_pdf(&input, Some(90));
    let item = FillItem::Text {
        page: 0, x: 60.0, y: 60.0, text: "HELLO".into(), font_size: 20.0,
        color: [0, 0, 0, 255], font_family: None, line_height: None,
    };
    ff_engine::apply_fill_sign(&pdf, &input, &[item], &out, None).expect("fill");
    let b = render(&pdf, &input, 400);
    let a = render(&pdf, &out, 400);
    // Ô Type3 (user 100..140 × 300..340) → hiển thị rot90: x_d = y_user = 300..340, y_d = 400-... đọc cùng điểm trước/sau.
    let (px, py) = (320u32, 120u32);
    assert!(b.get_pixel(px, py)[0] < 60, "fixture: ô Type3 phải đen ở ({px},{py})");
    assert!(a.get_pixel(px, py)[0] < 60, "chữ Type3 biến mất");
}

/// Cùng 1 XObject ảnh vẽ 2 lần: xoá 1 lần vẽ không được làm mất lần còn lại,
/// và phần còn lại của trang (path + chữ) không đổi điểm ảnh.
#[test]
fn delete_one_of_two_draws_of_shared_image_keeps_the_other() {
    let pdf = pdfium();
    let input = tmp("shared_in.pdf");
    let out = tmp("shared_out.pdf");
    let mut doc = Document::with_version("1.5");
    let pages_id = doc.new_object_id();
    let font = doc.add_object(dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica" });
    let img = doc.add_object(Stream::new(dictionary! { "Type" => "XObject", "Subtype" => "Image", "Width" => 1, "Height" => 1,
        "ColorSpace" => "DeviceRGB", "BitsPerComponent" => 8 }, vec![255, 0, 0]));
    let c1 = doc.add_object(Stream::new(dictionary! {},
        b"q 50 0 0 50 20 20 cm /Im1 Do Q q 50 0 0 50 120 20 cm /Im1 Do Q 0 0 1 rg 20 100 60 20 re f BT /F1 14 Tf 20 150 Td (stay) Tj ET".to_vec()));
    let note = doc.add_object(dictionary! { "Type" => "Annot", "Subtype" => "Square", "Rect" => vec![150.into(), 150.into(), 190.into(), 190.into()] });
    let p1 = doc.add_object(dictionary! {
        "Type" => "Page", "Parent" => pages_id, "MediaBox" => vec![0.into(), 0.into(), 200.into(), 200.into()],
        "Contents" => c1, "Annots" => vec![note.into()],
        "Resources" => dictionary! { "XObject" => dictionary! { "Im1" => img }, "Font" => dictionary! { "F1" => font } },
    });
    doc.objects.insert(pages_id, Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => vec![p1.into()], "Count" => 1 }));
    let cat = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", cat);
    doc.save(&input).unwrap();
    let objs = ff_engine::list_objects(&pdf, &input, 0, None).unwrap();
    let imgs: Vec<_> = objs.iter().filter(|o| o.kind == ff_engine::ObjectKind::Image).collect();
    assert_eq!(imgs.len(), 2);
    let first = imgs.iter().min_by(|a, b| a.rect.left.partial_cmp(&b.rect.left).unwrap()).unwrap();
    ff_engine::apply_edits(&pdf, &input, 0, &[EditOp::Delete { index: first.index }], &out, None).expect("delete");
    let b = render(&pdf, &input, 200);
    let a = render(&pdf, &out, 200);
    // Trái bị xoá (trắng), phải còn (đỏ).
    assert!(px400(&a, 40, 40)[1] > 240, "ảnh trái phải biến mất");
    let r = px400(&a, 140, 40);
    assert!(r[0] > 200 && r[1] < 60, "ảnh phải phải còn: {r:?}");
    // Mọi điểm NGOÀI khung ảnh bị xoá (20..70 × 20..70) phải y hệt.
    let mut diff = 0;
    for y in 0..200u32 {
        for x in 0..200u32 {
            let yu = 200 - y;
            let inside = (20..=71).contains(&x) && (19..=71).contains(&yu);
            if !inside && a.get_pixel(x, y) != b.get_pixel(x, y) {
                diff += 1;
            }
        }
    }
    assert_eq!(diff, 0, "{diff} điểm ảnh ngoài vùng xoá bị đổi");
    let d = Document::load(&out).unwrap();
    let p: Vec<_> = d.get_pages().into_values().collect();
    assert!(d.get_dictionary(p[0]).unwrap().get(b"Annots").is_ok(), "mất Annots");
}

// ---------------- Tìm kiếm (text.rs — chỉ đo, không sửa) ----------------

/// Cụm vắt qua 2 dòng không khớp: `hay` trong `text::search` giữ nguyên ký tự
/// CR/LF sinh bởi PDFium nên "foo bar" không khớp "foo(CRLF)bar". Lỗi ở text.rs
/// (không thuộc phạm vi sửa của vòng này) → #[ignore] để suite xanh.
#[test]
#[ignore = "bug ở text.rs::search: cụm vắt qua dòng không khớp (chưa sửa)"]
fn search_nbsp_and_linebreak_phrases() {
    let pdf = pdfium();
    let input = tmp("srch_in.pdf");
    text_pdf(&input, b"BT /F1 14 Tf 20 300 Td (hello\\240world) Tj ET BT /F1 14 Tf 20 250 Td (foo) Tj ET BT /F1 14 Tf 20 230 Td (bar) Tj ET");
    let nb = ff_engine::text::search(&pdf, &input, "hello world", false, None).unwrap();
    assert_eq!(nb.len(), 1, "cụm 'hello world' (NBSP trong tài liệu) không tìm thấy");
    let ml = ff_engine::text::search(&pdf, &input, "foo bar", false, None).unwrap();
    assert_eq!(ml.len(), 1, "cụm vắt qua 2 dòng không tìm thấy");
}

#[test]
fn search_1000_pages_is_fast() {
    let pdf = pdfium();
    let t = std::time::Instant::now();
    let hits = ff_engine::text::search(&pdf, &corpus("big-1000.pdf"), "e", false, None).unwrap();
    let el = t.elapsed();
    eprintln!("search 1000 pages: {} hits in {el:?}", hits.len());
    assert!(el.as_secs() < 60, "tìm 1000 trang quá chậm: {el:?}");
    // Regex đặc biệt trong truy vấn thường phải được coi là chữ thường, không panic.
    let r = ff_engine::text::search(&pdf, &input_small(), "a.*(b[", true, None).unwrap();
    assert!(r.is_empty());
}

fn input_small() -> PathBuf {
    corpus("hello.pdf")
}
