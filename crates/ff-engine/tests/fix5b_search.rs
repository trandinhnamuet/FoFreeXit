//! Fix 5b — `text::search`: cụm vắt qua dòng, chuẩn hoá NFC/NFD, ligature, ký tự
//! ngoài BMP (cặp surrogate). Ràng buộc then chốt: `SearchHit.char_start/char_len`
//! là chỉ số trong danh sách ký tự THÔ của PDFium (= `page_char_boxes`), nên mọi
//! chuẩn hoá phải ánh xạ ngược về chỉ số thô — test kiểm bằng hộp ký tự thật.

use std::path::{Path, PathBuf};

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
    let dir = std::env::temp_dir().join("ff_fix5b_search");
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join(name);
    let _ = std::fs::remove_file(&p);
    p
}

const TOUNI: &str = "/CIDInit /ProcSet findresource begin 12 dict begin begincmap\n\
/CMapName /Adobe-Identity-UCS def /CMapType 2 def\n\
1 begincodespacerange <00> <FF> endcodespacerange\n\
7 beginbfchar\n\
<80> <FB01>\n<81> <1EC7>\n<82> <0065>\n<83> <0323>\n<84> <0302>\n<85> <D835DC58>\n<86> <D83DDE00>\n\
endbfchar\nendcmap CMapName currentdict /CMap defineresource pop end end";

/// PDF 1 trang; font Helvetica có ToUnicode riêng cho mã 0x80..0x86:
/// 80=ﬁ(U+FB01) 81=ệ(U+1EC7) 82=e 83=U+0323 84=U+0302 85=𝑘(astral) 86=😀(astral).
fn uni_pdf(path: &Path, content: &[u8]) {
    let mut doc = Document::with_version("1.5");
    let pages_id = doc.new_object_id();
    let tu = doc.add_object(Stream::new(dictionary! {}, TOUNI.as_bytes().to_vec()));
    let widths: Vec<Object> = (32..=255).map(|_| Object::Integer(500)).collect();
    let font = doc.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica",
        "FirstChar" => 32, "LastChar" => 255, "Widths" => widths, "ToUnicode" => tu,
    });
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

/// Một dòng chữ: `BT /F1 20 Tf 20 <y> Td (<bytes>) Tj ET`; byte >= 0x80 và `\`/`(`/`)`
/// được thoát bát phân.
fn line(y: i32, bytes: &[u8]) -> Vec<u8> {
    let mut s = format!("BT /F1 20 Tf 20 {y} Td (").into_bytes();
    for &b in bytes {
        if b >= 0x80 || b == b'\\' || b == b'(' || b == b')' {
            s.extend_from_slice(format!("\\{:03o}", b).as_bytes());
        } else {
            s.push(b);
        }
    }
    s.extend_from_slice(b") Tj ET\n");
    s
}

/// Nội dung các ký tự thô trong `[start, start+len)` bỏ CR/LF/khoảng trắng.
fn raw_text(boxes: &[ff_engine::text::CharBox], h: &ff_engine::text::SearchHit) -> String {
    boxes[h.char_start..h.char_start + h.char_len]
        .iter()
        .map(|b| b.ch.as_str())
        .filter(|s| !s.trim().is_empty())
        .collect()
}

/// Hit phải rơi ĐÚNG chữ: khung hit khớp hợp các hộp ký tự thật (không phải CR/LF).
fn assert_rect_on_chars(boxes: &[ff_engine::text::CharBox], h: &ff_engine::text::SearchHit) {
    let sub: Vec<_> = boxes[h.char_start..h.char_start + h.char_len]
        .iter()
        .filter(|b| !b.ch.trim().is_empty() && b.right > b.left && b.top > b.bottom)
        .collect();
    assert!(!sub.is_empty(), "hit không có ký tự thật: {h:?}");
    let r = h.rect.expect("hit phải có rect");
    let left = sub.iter().map(|b| b.left).fold(f32::MAX, f32::min);
    let right = sub.iter().map(|b| b.right).fold(f32::MIN, f32::max);
    // tight_bounds hẹp hơn loose_bounds một chút → dung sai vài điểm.
    assert!(r.left >= left - 1.0 && r.left <= left + 6.0, "mép trái hit {r:?} lệch hộp ký tự ({left})");
    assert!(r.right <= right + 1.0 && r.right >= right - 6.0, "mép phải hit {r:?} lệch hộp ký tự ({right})");
}

fn search(q: &str, content: &[u8], name: &str, cs: bool) -> (Vec<ff_engine::text::SearchHit>, Vec<ff_engine::text::CharBox>) {
    let pdf = pdfium();
    let input = tmp(name);
    uni_pdf(&input, content);
    let hits = ff_engine::text::search(&pdf, &input, q, cs, None).unwrap();
    let boxes = ff_engine::text::page_char_boxes(&pdf, &input, 0, None).unwrap();
    (hits, boxes)
}

#[test]
fn phrase_spanning_line_break_matches() {
    let mut c = line(300, b"say foo");
    c.extend(line(270, b"bar baz"));
    let (hits, boxes) = search("foo bar", &c, "lb.pdf", false);
    assert_eq!(hits.len(), 1, "cụm vắt dòng phải khớp: {hits:?}");
    assert_eq!(raw_text(&boxes, &hits[0]), "foobar");
    assert_rect_on_chars(&boxes, &hits[0]);
    // Nhiều khoảng trắng/ngắt dòng trong truy vấn vẫn khớp.
    let (h2, _) = search("foo   bar", &c, "lb2.pdf", false);
    assert_eq!(h2.len(), 1);
    // Không có dấu cách trong truy vấn thì không khớp qua dòng ("foobar" ≠ "foo bar").
    let (h3, _) = search("foobar", &c, "lb3.pdf", false);
    assert!(h3.is_empty(), "{h3:?}");
}

#[test]
fn nfc_query_matches_nfd_text_and_vice_versa() {
    // Văn bản phân rã: "Vi" + e + U+0323 + U+0302 + "t " + "word".
    let nfd = line(300, &[b"Vi".as_slice(), &[0x82, 0x83, 0x84], b"t word"].concat());
    let (hits, boxes) = search("Việt", &nfd, "nfd1.pdf", false);
    assert_eq!(hits.len(), 1, "truy vấn dựng sẵn phải khớp text phân rã: {hits:?}");
    assert_eq!(hits[0].char_start, 0);
    assert_eq!(hits[0].char_len, 6, "V i e ◌̣ ◌̂ t = 6 ký tự thô");
    assert_rect_on_chars(&boxes, &hits[0]);
    // Thứ tự dấu khác chuẩn (U+0302 trước U+0323) vẫn khớp.
    let swapped = line(300, &[b"Vi".as_slice(), &[0x82, 0x84, 0x83], b"t"].concat());
    assert_eq!(search("Việt", &swapped, "nfd2.pdf", false).0.len(), 1);
    // Truy vấn phân rã khớp text dựng sẵn (ệ = 0x81).
    let nfc = line(300, &[b"Vi".as_slice(), &[0x81], b"t word"].concat());
    let (h2, b2) = search("Vie\u{323}\u{302}t", &nfc, "nfc1.pdf", false);
    assert_eq!(h2.len(), 1, "truy vấn phân rã phải khớp text dựng sẵn: {h2:?}");
    assert_eq!((h2[0].char_start, h2[0].char_len), (0, 4));
    assert_rect_on_chars(&b2, &h2[0]);
    // Không khớp giữa chừng một cụm dấu: "Vie" KHÔNG phải một phần của "Việt".
    assert!(search("Vie", &nfd, "nfd3.pdf", false).0.is_empty());
    assert!(search("Vie", &nfc, "nfc2.pdf", false).0.is_empty());
    // Không phân biệt hoa thường qua chuẩn hoá: "VIỆT" ↔ "việt".
    assert_eq!(search("VIỆT", &nfd, "nfd4.pdf", false).0.len(), 1);
    assert!(search("VIỆT", &nfd, "nfd5.pdf", true).0.is_empty());
}

#[test]
fn ligature_is_findable_and_hits_stay_on_the_right_word() {
    // "of" + ﬁ(0x80) + "ce target": ligature và chuỗi phân rã đứng TRƯỚC từ cần tìm.
    let c = line(300, &[b"of".as_slice(), &[0x80], b"ce ", &[0x82, 0x83, 0x84], b" target"].concat());
    let (hits, boxes) = search("office", &c, "lig1.pdf", false);
    assert_eq!(hits.len(), 1, "{hits:?}");
    // PDFium tách ﬁ thành 2 ký tự thô "f","i" (bản cũ hơn giữ U+FB01): chấp nhận cả hai.
    assert_eq!(hits[0].char_start, 0);
    assert!(hits[0].char_len == 5 || hits[0].char_len == 6, "o f ﬁ c e: {:?}", hits[0]);
    assert_rect_on_chars(&boxes, &hits[0]);
    let (fi, _) = search("fi", &c, "lig2.pdf", false);
    assert_eq!(fi.len(), 1, "'fi' phải tìm thấy ligature U+FB01");
    assert_eq!(fi[0].char_start, 2);
    assert!(fi[0].char_len >= 1 && fi[0].char_len <= 2, "{:?}", fi[0]);
    // Từ đứng sau ligature + NFD: chỉ số thô phải đúng (không lệch do chuẩn hoá nở/co).
    let (t, tb) = search("target", &c, "lig3.pdf", false);
    assert_eq!(t.len(), 1);
    assert_eq!(boxes.len(), tb.len());
    assert_eq!(tb[t[0].char_start].ch, "t");
    assert_eq!(raw_text(&tb, &t[0]), "target");
    assert_rect_on_chars(&tb, &t[0]);
    // Truy vấn chứa chính ligature.
    assert_eq!(search("\u{FB01}ce", &c, "lig4.pdf", false).0.len(), 1);
}

#[test]
fn astral_chars_are_matchable() {
    let c = line(300, &[b"a".as_slice(), &[0x85], b"b ", &[0x86], b" end"].concat());
    let (hits, boxes) = search("\u{1D458}", &c, "ast1.pdf", false);
    assert_eq!(hits.len(), 1, "ký tự ngoài BMP phải tìm được: {hits:?}");
    let h = &hits[0];
    assert!(h.char_start >= 1 && h.char_len >= 1);
    assert_rect_on_chars(&boxes, h);
    let (h2, _) = search("a\u{1D458}b", &c, "ast2.pdf", false);
    assert_eq!(h2.len(), 1);
    assert_eq!(h2[0].char_start, 0);
    let (h3, b3) = search("\u{1F600}", &c, "ast3.pdf", false);
    assert_eq!(h3.len(), 1);
    assert_rect_on_chars(&b3, &h3[0]);
    // Từ sau ký tự astral vẫn đúng chỉ số thô.
    let (e, eb) = search("end", &c, "ast4.pdf", false);
    assert_eq!(e.len(), 1);
    assert_eq!(raw_text(&eb, &e[0]), "end");
}

#[test]
fn overlapping_matches_are_not_reported_twice() {
    // Quyết định: kết quả KHÔNG chồng lấn ("aa" trong "aaa" = 1), giống trình xem
    // thông dụng; chồng lấn sẽ vẽ highlight đè nhau và đếm "3 kết quả" cho 1 chuỗi.
    let (hits, _) = search("aa", &line(300, b"aaa"), "ov.pdf", false);
    assert_eq!(hits.len(), 1, "{hits:?}");
    assert_eq!((hits[0].char_start, hits[0].char_len), (0, 2));
}

#[test]
fn empty_and_plain_queries_unchanged() {
    let c = line(300, b"Hello World hello");
    assert!(search("", &c, "pl0.pdf", false).0.is_empty());
    assert_eq!(search("hello", &c, "pl1.pdf", false).0.len(), 2);
    assert_eq!(search("hello", &c, "pl2.pdf", true).0.len(), 1);
    let (h, b) = search("World", &c, "pl3.pdf", true);
    assert_eq!((h[0].char_start, h[0].char_len), (6, 5));
    assert_rect_on_chars(&b, &h[0]);
}
