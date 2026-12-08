//! Fix 5b — liên kết: (1) `dest_top` không bị mất trên trang đích /Rotate 90/270
//! (vừa ghi vừa đọc lại), (2) URI không ASCII được percent-encode khi ghi (chuỗi
//! /URI của PDF phải là ASCII 7-bit).

use std::path::{Path, PathBuf};

use ff_engine::links::{edit_links, list_links, NewLink};
use ff_engine::text::Rect;
use lopdf::{dictionary, Document, Object, Stream};

fn tmp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join("ff_fix5b_links");
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join(name);
    let _ = std::fs::remove_file(&p);
    p
}

/// 2 trang: trang 0 thường; trang 1 có /Rotate và CropBox lệch gốc.
fn two_pages(path: &Path, rot: i64) {
    let mut doc = Document::with_version("1.5");
    let pages_id = doc.new_object_id();
    let c = doc.add_object(Stream::new(dictionary! {}, b"q Q".to_vec()));
    let p0 = doc.add_object(dictionary! {
        "Type" => "Page", "Parent" => pages_id, "MediaBox" => vec![0.into(), 0.into(), 400.into(), 300.into()], "Contents" => c,
    });
    let mut p1d = dictionary! {
        "Type" => "Page", "Parent" => pages_id, "MediaBox" => vec![0.into(), 0.into(), 400.into(), 300.into()],
        "CropBox" => vec![50.into(), 40.into(), 350.into(), 260.into()], "Contents" => c,
    };
    if rot != 0 {
        p1d.set("Rotate", rot);
    }
    let p1 = doc.add_object(p1d);
    doc.objects.insert(pages_id, Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => vec![p0.into(), p1.into()], "Count" => 2 }));
    let cat = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", cat);
    doc.save(path).expect("lưu fixture");
}

fn new_link(dest_top: Option<f32>, uri: Option<&str>) -> NewLink {
    NewLink {
        page_index: 0,
        rect: Rect { left: 20.0, bottom: 20.0, right: 120.0, top: 50.0 },
        dest_page: if uri.is_some() { None } else { Some(1) },
        dest_top,
        uri: uri.map(|s| s.to_string()),
        border: None,
    }
}

/// /Dest (mảng) hoặc /A của link đầu tiên ở trang 0 trong file đã ghi.
fn raw_link(out: &Path) -> lopdf::Dictionary {
    let doc = Document::load(out).unwrap();
    let pid = *doc.get_pages().get(&1).unwrap();
    let page = doc.get_dictionary(pid).unwrap();
    let annots = page.get(b"Annots").unwrap().as_array().unwrap().clone();
    let a = annots.iter().find_map(|o| {
        let r = o.as_reference().ok()?;
        let d = doc.get_dictionary(r).ok()?;
        (d.get(b"Subtype").ok()?.as_name().ok()? == b"Link").then(|| d.clone())
    });
    a.expect("không có link")
}

fn xyz(d: &lopdf::Dictionary) -> (Option<f32>, Option<f32>) {
    let arr = d.get(b"Dest").unwrap().as_array().unwrap();
    let f = |o: &Object| o.as_float().ok();
    (f(&arr[2]), f(&arr[3]))
}

#[test]
fn dest_top_survives_rotated_target_pages() {
    for rot in [0_i64, 90, 180, 270] {
        let input = tmp(&format!("in{rot}.pdf"));
        let out = tmp(&format!("out{rot}.pdf"));
        two_pages(&input, rot);
        edit_links(&input, &out, &[], &[new_link(Some(100.0), None)]).unwrap();
        let links = list_links(&out).unwrap();
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].dest_page, Some(1), "rot {rot}");
        let t = links[0].dest_top.unwrap_or_else(|| panic!("rot {rot}: dest_top bị mất: {:?}", links[0]));
        assert!((t - 100.0).abs() < 0.01, "rot {rot}: dest_top {t} ≠ 100");
    }
}

#[test]
fn dest_top_is_written_as_the_display_top_left_point_on_rotated_pages() {
    // CropBox (50,40)-(350,260); đích hiển thị cao 100 từ đáy.
    // rot 90: điểm user = (x1 - top, y0) = (250, 40); rot 270: (x0 + top, y1) = (150, 260).
    let cases = [(90_i64, (250.0_f32, 40.0_f32)), (270, (150.0, 260.0))];
    for (rot, (ex_left, ex_top)) in cases {
        let input = tmp(&format!("w_in{rot}.pdf"));
        let out = tmp(&format!("w_out{rot}.pdf"));
        two_pages(&input, rot);
        edit_links(&input, &out, &[], &[new_link(Some(100.0), None)]).unwrap();
        let (l, t) = xyz(&raw_link(&out));
        assert!((l.unwrap() - ex_left).abs() < 0.01 && (t.unwrap() - ex_top).abs() < 0.01, "rot {rot}: XYZ ({l:?},{t:?})");
    }
}

#[test]
fn uri_non_ascii_is_percent_encoded_and_existing_escapes_kept() {
    let input = tmp("uri_in.pdf");
    let out = tmp("uri_out.pdf");
    two_pages(&input, 0);
    edit_links(&input, &out, &[], &[new_link(None, Some("https://example.com/đường/Việt%20Nam?q=ệ&r=a b&p=100%"))]).unwrap();
    let d = raw_link(&out);
    let a = d.get(b"A").unwrap().as_dict().unwrap();
    let uri = a.get(b"URI").unwrap().as_str().unwrap();
    assert!(uri.is_ascii(), "URI phải 7-bit ASCII: {:?}", String::from_utf8_lossy(uri));
    assert_eq!(
        std::str::from_utf8(uri).unwrap(),
        "https://example.com/%C4%91%C6%B0%E1%BB%9Dng/Vi%E1%BB%87t%20Nam?q=%E1%BB%87&r=a%20b&p=100%25"
    );
    // URI thuần ASCII không bị đụng tới.
    let out2 = tmp("uri_out2.pdf");
    edit_links(&input, &out2, &[], &[new_link(None, Some("https://a.com/x?y=1&z=%7E#f"))]).unwrap();
    let d2 = raw_link(&out2);
    let u2 = d2.get(b"A").unwrap().as_dict().unwrap().get(b"URI").unwrap().as_str().unwrap().to_vec();
    assert_eq!(u2, b"https://a.com/x?y=1&z=%7E#f");
}
