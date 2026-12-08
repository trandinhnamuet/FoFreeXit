//! Kiểm toán bảo mật — Chữ ký số: tài liệu ĐÃ BỊ SỬA không được báo là lành,
//! và chữ ký thật không được "biến mất" khỏi báo cáo.
//!
//! Lỗ hổng từng có:
//! 1. `later_changes_are_signatures` chỉ dò CHUỖI "/ByteRange" trong phần đuôi
//!    → chỉ cần một comment `% /ByteRange` là mọi sửa đổi sau khi ký được báo
//!    là "phần thêm chỉ là chữ ký khác".
//! 2. `is_usage_rights_sig` nhận bất kỳ chuỗi "/UR3" nào trong signature dict
//!    → đặt "/UR3" vào /Reason là chữ ký (dù đã hỏng) biến mất khỏi báo cáo.
//! 3. `verify_signatures` PANIC (slice index) trên tệp có mảng /ByteRange méo.
//! 4. /ByteRange không bắt đầu từ byte 0 (phần đầu file nằm ngoài vùng ký) vẫn
//!    được chấp nhận.

use std::path::{Path, PathBuf};

use ff_engine::*;
use lopdf::{dictionary, Dictionary, Document, Object, Stream};

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..").join("..").canonicalize().expect("workspace root")
}

fn tmp(name: &str) -> PathBuf {
    let p = std::env::temp_dir().join(name);
    let _ = std::fs::remove_file(&p);
    p
}

fn base_pdf(out: &Path, text: &str) {
    let mut doc = Document::with_version("1.5");
    let font = doc.add_object(dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica" });
    let pages_id = doc.new_object_id();
    let c = doc.add_object(Stream::new(
        Dictionary::new(),
        format!("BT /F1 20 Tf 50 100 Td ({text}) Tj ET").into_bytes(),
    ));
    let page = doc.add_object(dictionary! {
        "Type" => "Page", "Parent" => pages_id, "Contents" => c,
        "Resources" => dictionary! { "Font" => dictionary! { "F1" => font } },
        "MediaBox" => vec![0.into(), 0.into(), 300.into(), 200.into()],
    });
    doc.objects.insert(pages_id, Object::Dictionary(dictionary! {
        "Type" => "Pages", "Kids" => vec![Object::Reference(page)], "Count" => 1,
    }));
    let cat = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", cat);
    doc.max_id = doc.objects.keys().map(|(i, _)| *i).max().unwrap_or(0);
    doc.save(out).unwrap();
}

fn identity() -> (PathBuf, Identity) {
    let pem = tmp("ff_sa_sign_id.pem");
    generate_self_signed_id("Kiem Toan", &pem).expect("tạo digital id");
    let id = load_identity_file(&pem, None).expect("nạp id");
    (pem, id)
}

fn startxref_of(raw: &[u8]) -> usize {
    let tail = &raw[raw.len().saturating_sub(2048)..];
    let p = tail.windows(9).rposition(|w| w == b"startxref").expect("startxref");
    let s: String = String::from_utf8_lossy(&tail[p + 9..])
        .chars()
        .filter(|c| c.is_ascii_digit() || c.is_whitespace())
        .collect();
    s.split_whitespace().next().unwrap().parse().unwrap()
}

/// Nối một bản cập nhật tăng dần thay NỘI DUNG TRANG (không ký lại).
fn append_content_tamper(signed: &Path, out: &Path, new_content: &str, extra: &[u8]) {
    let doc = Document::load(signed).unwrap();
    let pid = *doc.get_pages().values().next().unwrap();
    let cid = doc.get_dictionary(pid).unwrap().get(b"Contents").unwrap().as_reference().unwrap();
    let mut raw = std::fs::read(signed).unwrap();
    let prev = startxref_of(&raw);
    raw.push(b'\n');
    let off = raw.len();
    raw.extend_from_slice(format!("{} 0 obj\n<< /Length {} >>\nstream\n", cid.0, new_content.len()).as_bytes());
    raw.extend_from_slice(new_content.as_bytes());
    raw.extend_from_slice(b"\nendstream\nendobj\n");
    let xref_at = raw.len();
    raw.extend_from_slice(format!("xref\n{} 1\n{:010} 00000 n \n", cid.0, off).as_bytes());
    let root = doc.trailer.get(b"Root").unwrap().as_reference().unwrap();
    raw.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root {} 0 R /Prev {} >>\nstartxref\n{}\n%%EOF\n",
            doc.max_id + 2,
            root.0,
            prev,
            xref_at
        )
        .as_bytes(),
    );
    raw.extend_from_slice(extra);
    std::fs::write(out, raw).unwrap();
}

/// Sửa nội dung sau khi ký + rải chuỗi mồi "/ByteRange" → KHÔNG được báo là
/// "phần thêm chỉ gồm chữ ký".
#[test]
fn tampered_increment_is_not_reported_as_signature_only() {
    let fx = tmp("ff_sa_sign_base.pdf");
    let signed = tmp("ff_sa_sign_signed.pdf");
    base_pdf(&fx, "NOIDUNGGOC");
    let (_pem, id) = identity();
    sign_pdf_ex(None, &fx, &id, &SignRequest::default(), &signed).expect("ký");
    let v = verify_signatures(&signed).expect("verify");
    assert_eq!(v.len(), 1);
    assert!(v[0].is_valid(), "chữ ký vừa tạo phải hợp lệ: {:?}", v[0]);

    let tampered = tmp("ff_sa_sign_tampered.pdf");
    append_content_tamper(
        &signed,
        &tampered,
        "BT /F1 20 Tf 50 100 Td (NOIDUNGGIA) Tj ET",
        b"\n% /ByteRange [0 10 20 30] moi nhu\n",
    );
    let v2 = verify_signatures(&tampered).expect("verify");
    assert_eq!(v2.len(), 1, "chuỗi mồi không được tạo thêm chữ ký ma: {v2:?}");
    assert!(v2[0].intact(), "phần đã ký không đổi nên digest vẫn khớp");
    assert!(!v2[0].covers_document, "chữ ký không còn phủ toàn bộ file");
    assert!(
        !v2[0].later_changes_are_signatures,
        "GIẢ MẠO ĐƯỢC CHẤP NHẬN: sửa nội dung sau khi ký bị báo là \"chỉ thêm chữ ký\""
    );
    assert!(!v2[0].is_valid());
}

/// Ký LẦN HAI hợp lệ thì vẫn phải được nhận là "phần thêm chỉ gồm chữ ký"
/// (không được báo động giả).
#[test]
fn second_legitimate_signature_is_recognised() {
    let fx = tmp("ff_sa_sign_base2.pdf");
    let s1 = tmp("ff_sa_sign_s1.pdf");
    let s2 = tmp("ff_sa_sign_s2.pdf");
    base_pdf(&fx, "NOIDUNGGOC");
    let (_pem, id) = identity();
    sign_pdf_ex(None, &fx, &id, &SignRequest::default(), &s1).expect("ký 1");
    sign_pdf_ex(None, &s1, &id, &SignRequest::default(), &s2).expect("ký 2");
    let v = verify_signatures(&s2).expect("verify");
    assert_eq!(v.len(), 2, "phải thấy cả hai chữ ký: {v:?}");
    assert!(v[0].intact() && v[1].is_valid(), "{v:?}");
    assert!(
        v[0].later_changes_are_signatures,
        "chữ ký thứ hai hợp lệ bị báo nhầm là sửa đổi: {:?}",
        v[0]
    );
}

/// "/UR3" trong /Reason không được làm chữ ký biến mất khỏi báo cáo.
#[test]
fn ur3_inside_a_string_does_not_hide_the_signature() {
    let fx = tmp("ff_sa_sign_base3.pdf");
    let out = tmp("ff_sa_sign_ur3.pdf");
    base_pdf(&fx, "NOIDUNGGOC");
    let (_pem, id) = identity();
    let req = SignRequest { reason: "Duyet ho so /UR3".into(), ..Default::default() };
    sign_pdf_ex(None, &fx, &id, &req, &out).expect("ký");
    let v = verify_signatures(&out).expect("verify");
    assert_eq!(v.len(), 1, "chữ ký bị bỏ qua vì chuỗi \"/UR3\" nằm trong /Reason");
    assert!(v[0].is_valid());
}

/// Chữ ký quyền sử dụng thật (/TransformMethod /UR3) vẫn phải bị bỏ qua —
/// mẫu IRS W-9 dùng dạng này.
#[test]
fn real_usage_rights_signature_is_still_skipped() {
    // Chỉ chạy khi có mẫu: đặt FOFREEXIT_TEST_FW9 trỏ tới tệp, hoặc để
    // fw9.pdf trong corpus/.
    let fw9 = std::env::var("FOFREEXIT_TEST_FW9")
        .map(PathBuf::from)
        .unwrap_or_else(|_| workspace_root().join("corpus").join("fw9.pdf"));
    if !fw9.exists() {
        return; // mẫu chỉ có trên máy kiểm toán
    }
    assert!(verify_signatures(&fw9).expect("verify").is_empty(), "chữ ký /UR3 không phải chữ ký tài liệu");
}

/// Mảng /ByteRange méo (hoặc chuỗi "/ByteRange" rải trong nội dung) không được
/// làm `verify_signatures` panic.
#[test]
fn malformed_byterange_does_not_panic() {
    let fx = tmp("ff_sa_sign_bad.pdf");
    base_pdf(&fx, "NOIDUNGGOC");
    for extra in [
        &b"\n% /ByteRange [0 1 2 3]\n"[..],
        &b"\n% /ByteRange [0 0 0 0]\n"[..],
        &b"\n% /ByteRange [-1 -1 -1 -1]\n"[..],
        &b"\n% /ByteRange [999999999 1 2 3] /Contents <00>\n"[..],
        &b"\n% /ByteRange\n"[..],
    ] {
        let p = tmp("ff_sa_sign_bad_x.pdf");
        let mut raw = std::fs::read(&fx).unwrap();
        raw.extend_from_slice(extra);
        std::fs::write(&p, &raw).unwrap();
        let r = std::panic::catch_unwind(|| verify_signatures(&p));
        assert!(r.is_ok(), "verify_signatures panic với {:?}", String::from_utf8_lossy(extra));
    }
}

/// /ByteRange bắt đầu sau byte 0: phần đầu file KHÔNG được ký → phải báo hỏng.
/// (Phòng thủ chiều sâu: trước đây digest băm lại cũng đã lệch nên kết quả vẫn
/// là "không hợp lệ"; nay bị chặn ngay ở bước đọc ByteRange.)
#[test]
fn byterange_not_starting_at_zero_is_invalid() {
    let fx = tmp("ff_sa_sign_base4.pdf");
    let signed = tmp("ff_sa_sign_s4.pdf");
    base_pdf(&fx, "NOIDUNGGOC");
    let (_pem, id) = identity();
    sign_pdf_ex(None, &fx, &id, &SignRequest::default(), &signed).expect("ký");
    let mut raw = std::fs::read(&signed).unwrap();
    let pos = raw.windows(10).position(|w| w == b"/ByteRange").unwrap() + 10;
    let open = pos + raw[pos..].iter().position(|&c| c == b'[').unwrap();
    let close = open + raw[open..].iter().position(|&c| c == b']').unwrap();
    let nums: Vec<usize> = String::from_utf8_lossy(&raw[open + 1..close])
        .split_whitespace()
        .map(|t| t.parse().unwrap())
        .collect();
    // đổi a0 = 0 thành a0 = 1 (giữ nguyên độ dài mảng)
    let new = format!("[1 {} {} {}]", nums[1] - 1, nums[2], nums[3]);
    let span = close + 1 - open;
    assert!(new.len() <= span);
    let mut bytes = new.into_bytes();
    bytes.resize(span, b' ');
    raw[open..close + 1].copy_from_slice(&bytes);
    let out = tmp("ff_sa_sign_a0.pdf");
    std::fs::write(&out, &raw).unwrap();
    let v = verify_signatures(&out).expect("verify");
    assert_eq!(v.len(), 1);
    assert!(!v[0].is_valid(), "ByteRange không bắt đầu từ 0 mà vẫn được coi là hợp lệ: {:?}", v[0]);
}

/// Tài liệu mẫu trong corpus: chữ ký hợp lệ không bị báo nhầm là sai.
#[test]
fn legitimate_signature_on_corpus_sample_stays_valid() {
    let signed = tmp("ff_sa_sign_corpus.pdf");
    let (pem, _id) = identity();
    sign_pdf(&workspace_root().join("corpus").join("sample-multipage.pdf"), &pem, "ok", "Kiem Toan", &signed)
        .expect("ký");
    let v = verify_signatures(&signed).expect("verify");
    assert_eq!(v.len(), 1);
    assert!(v[0].is_valid(), "{:?}", v[0]);
}
