//! Tốc độ nạp PDF nhiều object của lopdf.
//!
//! lopdf 0.36 cắt `take_from(offset)` trên toàn tệp cho từng object và nom_locate bản gốc đếm
//! số dòng trong phần bị cắt mỗi lần => nạp tốn O(số object x kích thước tệp). Repo dùng bản
//! nom_locate đã vá (vendor/nom_locate/FOFREEXIT.md); test này giữ cho bản vá không bị gỡ nhầm.

use lopdf::{dictionary, Document, Object, Stream};
use std::time::Instant;

/// PDF 1 trang + `n` object từ điển nhỏ nằm rải rác (tệp cỡ vài MB khi n lớn).
fn build(n: usize, path: &std::path::Path) {
    let mut doc = Document::with_version("1.5");
    let pages_id = doc.new_object_id();
    let content = doc.add_object(Stream::new(dictionary! {}, b"BT ET".to_vec()));
    let page = doc.add_object(dictionary! {
        "Type" => "Page", "Parent" => pages_id, "Contents" => content,
        "MediaBox" => vec![0.into(), 0.into(), 200.into(), 200.into()],
    });
    doc.objects.insert(pages_id, Object::Dictionary(dictionary! {
        "Type" => "Pages", "Kids" => vec![page.into()], "Count" => 1,
    }));
    let mut extra = Vec::new();
    for i in 0..n {
        // Mỗi object kèm một đoạn chữ đủ dài để tệp phình ra (~100 byte/object).
        let id = doc.add_object(dictionary! {
            "Note" => Object::string_literal(format!("object so {i} - FoFreeXit doan van de lam tep to ra mot chut cho do thoi gian nap")),
            "N" => i as i64,
        });
        extra.push(Object::Reference(id));
    }
    let root = doc.add_object(dictionary! {
        "Type" => "Catalog", "Pages" => pages_id, "FFExtra" => extra,
    });
    doc.trailer.set("Root", root);
    doc.save(path).expect("ghi PDF thử");
}

fn load_ms(n: usize) -> (u128, u64) {
    let p = std::env::temp_dir().join(format!("ff_fix6_load_{}_{n}.pdf", std::process::id()));
    build(n, &p);
    let size = std::fs::metadata(&p).unwrap().len();
    let t = Instant::now();
    let d = Document::load(&p).expect("nạp lại");
    let ms = t.elapsed().as_millis();
    assert_eq!(d.get_pages().len(), 1);
    let _ = std::fs::remove_file(&p);
    (ms, size)
}

#[test]
fn loading_many_objects_is_not_quadratic() {
    let (a, sa) = load_ms(5_000);
    let (b, sb) = load_ms(40_000);
    eprintln!("5k object: {a} ms ({sa} B); 40k object: {b} ms ({sb} B)");
    // Nạp 8 lần nhiều object hơn: tuyến tính ~8x; bậc hai ~64x. Ngưỡng 24x + sàn 300 ms cho
    // nhiễu đo; bản gốc chưa vá vượt xa mức này.
    assert!(b <= a.max(300) * 24, "nạp 40k object mất {b} ms so với {a} ms cho 5k object — nghi bậc hai (bản vá nom_locate bị gỡ?)");
    assert!(b < 20_000, "nạp 40k object mất {b} ms");
}
