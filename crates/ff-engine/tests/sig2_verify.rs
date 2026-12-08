//! Vòng 2 — làm cứng xác thực chữ ký số (verify_signatures).
//!
//! Mỗi test gắn với một lỗ hổng/giả định đã được dò:
//! 1. thời gian ký do NGƯỜI KÝ tự khai (signingTime) không được dùng để khẳng
//!    định chứng chỉ "còn hạn lúc ký"; chỉ dấu thời gian RFC 3161 đã kiểm mới
//!    là nguồn tin cậy;
//! 2. toàn vẹn toán học ≠ danh tính đáng tin (tự ký / gốc lạ không được là
//!    "trusted");
//! 3. ca biên: ByteRange sai, Contents rỗng/khổng lồ/cắt cụt, digest lạ, fuzz.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use cms::cert::CertificateChoices;
use cms::cert::IssuerAndSerialNumber;
use cms::content_info::ContentInfo;
use cms::signed_data::{EncapsulatedContentInfo, SignerIdentifier};
use der::asn1::{ObjectIdentifier, SetOfVec};
use der::{Any, Decode, Encode, Tag};
use ff_engine::*;
use lopdf::{dictionary, Dictionary, Document, Object, Stream};
use rsa::pkcs1v15::SigningKey;
use rsa::pkcs8::EncodePrivateKey;
use rsa::RsaPrivateKey;
use sha2::{Digest, Sha256};
use spki::AlgorithmIdentifierOwned;
use x509_cert::attr::Attribute;
use x509_cert::Certificate;

// ---------------------------------------------------------------- helpers

fn tmp(name: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("ff_sig2_{name}"));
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

/// Khoá RSA dùng chung (sinh khoá 2048 bit ở bản debug khá chậm).
fn key() -> &'static RsaPrivateKey {
    static K: OnceLock<RsaPrivateKey> = OnceLock::new();
    K.get_or_init(|| RsaPrivateKey::new(&mut rsa::rand_core::OsRng, 2048).unwrap())
}

fn key_pem() -> String {
    key().to_pkcs8_pem(rsa::pkcs8::LineEnding::LF).unwrap().to_string()
}

/// Khoá RSA thứ hai (khoá của CA / kẻ tấn công).
fn key2() -> &'static RsaPrivateKey {
    static K: OnceLock<RsaPrivateKey> = OnceLock::new();
    K.get_or_init(|| RsaPrivateKey::new(&mut rsa::rand_core::OsRng, 2048).unwrap())
}

fn rc_key(k: &RsaPrivateKey) -> rcgen::KeyPair {
    let pem = k.to_pkcs8_pem(rsa::pkcs8::LineEnding::LF).unwrap().to_string();
    rcgen::KeyPair::from_pkcs8_pem_and_sign_algo(&pem, &rcgen::PKCS_RSA_SHA256).unwrap()
}

#[derive(Default, Clone, Copy)]
struct CertOpts {
    ca: bool,
    tsa: bool,
}

/// Cert tuỳ ý: khoá `subject_key`; nếu `issuer` = Some((cert, khoá)) thì do CA đó cấp.
fn mk_cert(
    cn: &str,
    nb: (i32, u8, u8),
    na: (i32, u8, u8),
    o: CertOpts,
    subject_key: &RsaPrivateKey,
    issuer: Option<(&rcgen::Certificate, &RsaPrivateKey)>,
) -> rcgen::Certificate {
    use rcgen::{BasicConstraints, CertificateParams, DistinguishedName, DnType, ExtendedKeyUsagePurpose, IsCa};
    let kp = rc_key(subject_key);
    let mut p = CertificateParams::new(Vec::<String>::new()).unwrap();
    let mut dn = DistinguishedName::new();
    dn.push(DnType::CommonName, cn);
    p.distinguished_name = dn;
    p.not_before = rcgen::date_time_ymd(nb.0, nb.1, nb.2);
    p.not_after = rcgen::date_time_ymd(na.0, na.1, na.2);
    if o.ca {
        p.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        p.key_usages = vec![rcgen::KeyUsagePurpose::KeyCertSign];
    }
    if o.tsa {
        p.extended_key_usages = vec![ExtendedKeyUsagePurpose::TimeStamping];
    }
    match issuer {
        None => p.self_signed(&kp).unwrap(),
        Some((ic, ik)) => p.signed_by(&kp, ic, &rc_key(ik)).unwrap(),
    }
}

/// Chứng chỉ tự ký với hiệu lực tuỳ ý. Trả (DER, PEM).
fn make_cert(cn: &str, nb: (i32, u8, u8), na: (i32, u8, u8)) -> (Vec<u8>, String) {
    let c = mk_cert(cn, nb, na, CertOpts::default(), key(), None);
    (c.der().to_vec(), c.pem())
}

/// Ký tệp bằng chứng chỉ `cert_pem` (+ khoá chung) qua đường ký thật của engine.
fn sign_with(cert_pem: &str, input: &Path, out: &Path) {
    // Tên duy nhất theo luồng: các test chạy song song không được dẫm lên nhau.
    let pem = tmp(&format!("id_{:?}.pem", std::thread::current().id()));
    std::fs::write(&pem, format!("{cert_pem}\n{}", key_pem())).unwrap();
    let id = load_identity_file(&pem, None).expect("nạp id");
    sign_pdf_ex(None, input, &id, &SignRequest::default(), out).expect("ký");
}

/// PDF đã ký bằng Digital ID tự ký mới (hiệu lực hôm nay → +5 năm).
fn signed_pdf(tag: &str) -> PathBuf {
    let fx = tmp(&format!("{tag}_base.pdf"));
    let out = tmp(&format!("{tag}_signed.pdf"));
    base_pdf(&fx, "NOIDUNGGOC");
    let (_der, pem) = make_cert("Kiem Toan 2", (2020, 1, 1), (2099, 1, 1));
    sign_with(&pem, &fx, &out);
    out
}

/// (a0, a1, b0, b1) của /ByteRange đầu tiên + khoảng [open, close] của mảng.
fn byte_range(raw: &[u8]) -> ([usize; 4], usize, usize) {
    let pos = raw.windows(10).position(|w| w == b"/ByteRange").unwrap() + 10;
    let open = pos + raw[pos..].iter().position(|&c| c == b'[').unwrap();
    let close = open + raw[open..].iter().position(|&c| c == b']').unwrap();
    let nums: Vec<usize> =
        String::from_utf8_lossy(&raw[open + 1..close]).split_whitespace().map(|t| t.parse().unwrap()).collect();
    ([nums[0], nums[1], nums[2], nums[3]], open, close)
}

/// Ghi lại mảng /ByteRange (giữ nguyên độ dài, đệm dấu cách) — offset không đổi.
fn set_byte_range(raw: &mut [u8], text: &str) {
    let (_, open, close) = byte_range(raw);
    // placeholder gốc rộng 36 ký tự; sau ']' là phần đệm dấu cách
    let mut span = close + 1 - open;
    while span < 36 && raw.get(open + span) == Some(&b' ') {
        span += 1;
    }
    assert!(text.len() <= span, "mảng ByteRange mới dài hơn chỗ cũ");
    let mut b = text.as_bytes().to_vec();
    b.resize(span, b' ');
    raw[open..open + span].copy_from_slice(&b);
}

fn verify(p: &Path) -> Vec<SignatureCheck> {
    verify_signatures(p).expect("verify không được trả Err")
}

// ------------------------------------------------------------ CMS forging

#[derive(Clone, Copy)]
enum Alg {
    Sha1,
    Sha256,
    Sha512,
}

struct Spec {
    chain: Vec<Vec<u8>>,
    alg: Alg,
    /// Khai báo digestAlgorithm khác thực tế (digest lạ).
    declared_oid: Option<ObjectIdentifier>,
    /// None = không có attr signingTime.
    signing_time: Option<u64>,
    /// adbe.pkcs7.sha1: eContent = SHA-1 của byte range.
    econtent_sha1: bool,
    unsigned: Vec<Attribute>,
}

impl Spec {
    fn new(chain: Vec<Vec<u8>>) -> Self {
        Spec { chain, alg: Alg::Sha256, declared_oid: None, signing_time: None, econtent_sha1: false, unsigned: vec![] }
    }
}

fn hash_ranges(alg: Alg, p1: &[u8], p2: &[u8]) -> Vec<u8> {
    fn h<D: Digest>(a: &[u8], b: &[u8]) -> Vec<u8> {
        let mut d = D::new();
        d.update(a);
        d.update(b);
        d.finalize().to_vec()
    }
    match alg {
        Alg::Sha1 => h::<sha1::Sha1>(p1, p2),
        Alg::Sha256 => h::<Sha256>(p1, p2),
        Alg::Sha512 => h::<sha2::Sha512>(p1, p2),
    }
}

fn utc_time_attr(secs: u64) -> Attribute {
    let dt = der::DateTime::from_unix_duration(std::time::Duration::from_secs(secs)).unwrap();
    let t = if dt.year() < 1950 || dt.year() > 2049 {
        der::asn1::GeneralizedTime::from_date_time(dt).to_der().unwrap()
    } else {
        der::asn1::UtcTime::from_date_time(dt).unwrap().to_der().unwrap()
    };
    let mut values = SetOfVec::new();
    values.insert(Any::from_der(&t).unwrap()).unwrap();
    Attribute { oid: const_oid::db::rfc5911::ID_SIGNING_TIME, values }
}

/// rsa 0.9 không gắn OID thuật toán cho SigningKey<Sha1> → tự bọc (sha1WithRSA).
struct Sha1Key(SigningKey<sha1::Sha1>);
impl signature::Keypair for Sha1Key {
    type VerifyingKey = rsa::pkcs1v15::VerifyingKey<sha1::Sha1>;
    fn verifying_key(&self) -> Self::VerifyingKey {
        self.0.verifying_key()
    }
}
impl spki::DynSignatureAlgorithmIdentifier for Sha1Key {
    fn signature_algorithm_identifier(&self) -> spki::Result<AlgorithmIdentifierOwned> {
        Ok(AlgorithmIdentifierOwned {
            oid: ObjectIdentifier::new_unwrap("1.2.840.113549.1.1.5"),
            parameters: Some(Any::null()),
        })
    }
}
impl signature::Signer<rsa::pkcs1v15::Signature> for Sha1Key {
    fn try_sign(&self, msg: &[u8]) -> Result<rsa::pkcs1v15::Signature, signature::Error> {
        self.0.try_sign(msg)
    }
}

fn algid(oid: ObjectIdentifier) -> AlgorithmIdentifierOwned {
    AlgorithmIdentifierOwned { oid, parameters: None }
}

/// Dựng CMS SignedData tuỳ ý. `content` = nội dung đóng gói (eContent) nếu có.
fn build_signed_data(
    spec: &Spec,
    econtent_type: ObjectIdentifier,
    content: Option<&[u8]>,
    external_digest: Option<&[u8]>,
) -> Vec<u8> {
    use cms::builder::{SignedDataBuilder, SignerInfoBuilder};
    let cert = Certificate::from_der(&spec.chain[0]).unwrap();
    let sid = SignerIdentifier::IssuerAndSerialNumber(IssuerAndSerialNumber {
        issuer: cert.tbs_certificate.issuer.clone(),
        serial_number: cert.tbs_certificate.serial_number.clone(),
    });
    let econtent = EncapsulatedContentInfo {
        econtent_type,
        econtent: content.map(|c| Any::new(Tag::OctetString, c.to_vec()).unwrap()),
    };
    let real_oid = match spec.alg {
        Alg::Sha1 => const_oid::db::rfc5912::ID_SHA_1,
        Alg::Sha256 => const_oid::db::rfc5912::ID_SHA_256,
        Alg::Sha512 => const_oid::db::rfc5912::ID_SHA_512,
    };
    let dig_alg = algid(spec.declared_oid.unwrap_or(real_oid));

    macro_rules! go {
        ($D:ty) => {{
            go!($D, SigningKey::<$D>, SigningKey::<$D>::new(key().clone()))
        }};
        ($D:ty, $K:ty, $mk:expr) => {{
            let sk = $mk;
            let mut sib = SignerInfoBuilder::new(&sk, sid.clone(), dig_alg.clone(), &econtent, external_digest).unwrap();
            if let Some(t) = spec.signing_time {
                sib.add_signed_attribute(utc_time_attr(t)).unwrap();
            }
            for u in &spec.unsigned {
                sib.add_unsigned_attribute(u.clone()).unwrap();
            }
            let mut b = SignedDataBuilder::new(&econtent);
            b.add_digest_algorithm(dig_alg.clone()).unwrap();
            for c in &spec.chain {
                b.add_certificate(CertificateChoices::Certificate(Certificate::from_der(c).unwrap())).unwrap();
            }
            let ci: ContentInfo = b
                .add_signer_info::<$K, rsa::pkcs1v15::Signature>(sib)
                .unwrap()
                .build()
                .unwrap();
            ci.to_der().unwrap()
        }};
    }
    match spec.alg {
        Alg::Sha1 => go!(sha1::Sha1, Sha1Key, Sha1Key(SigningKey::<sha1::Sha1>::new(key().clone()))),
        Alg::Sha256 => go!(Sha256),
        Alg::Sha512 => go!(sha2::Sha512),
    }
}

/// Thay CMS trong `Contents` của tệp đã ký bằng CMS tự dựng (cùng ByteRange).
fn forge(signed: &Path, out: &Path, spec: &Spec) {
    let mut raw = std::fs::read(signed).unwrap();
    let ([_, a1, b0, b1], _, _) = byte_range(&raw);
    let digest = hash_ranges(spec.alg, &raw[..a1], &raw[b0..b0 + b1]);
    let cms = if spec.econtent_sha1 {
        let sha1 = hash_ranges(Alg::Sha1, &raw[..a1], &raw[b0..b0 + b1]);
        build_signed_data(spec, const_oid::db::rfc5911::ID_DATA, Some(&sha1), None)
    } else {
        build_signed_data(spec, const_oid::db::rfc5911::ID_DATA, None, Some(&digest))
    };
    let hex: String = cms.iter().map(|b| format!("{b:02x}")).collect();
    assert!(hex.len() <= b0 - a1, "CMS không vừa Contents");
    raw[a1..a1 + hex.len()].copy_from_slice(hex.as_bytes());
    std::fs::write(out, raw).unwrap();
}

fn ymd_secs(y: i64, m: u32, d: u32) -> u64 {
    der::DateTime::new(y as u16, m as u8, d as u8, 12, 0, 0).unwrap().unix_duration().as_secs()
}

// ======================================================================
// Gap 1 — thời gian do người ký tự khai
// ======================================================================

/// Chứng chỉ ĐÃ HẾT HẠN (2000), nhưng signingTime tự khai = 2000-06-01 nằm trong
/// hiệu lực. Không có dấu thời gian → không được báo "còn hạn lúc ký".
#[test]
fn claimed_signing_time_cannot_vouch_for_an_expired_cert() {
    let (der, pem) = make_cert("Het Han", (2000, 1, 1), (2001, 1, 1));
    let signed = tmp("g1_signed.pdf");
    let base = tmp("g1_base.pdf");
    base_pdf(&base, "HOPDONG");
    sign_with(&pem, &base, &signed);
    let forged = tmp("g1_forged.pdf");
    let mut spec = Spec::new(vec![der]);
    spec.signing_time = Some(ymd_secs(2000, 6, 1));
    forge(&signed, &forged, &spec);

    let v = verify(&forged);
    assert_eq!(v.len(), 1);
    let c = &v[0];
    assert!(c.intact(), "toán học vẫn nguyên vẹn: {c:?}");
    assert!(
        !c.cert_valid_at_signing,
        "GIẢ MẠO ĐƯỢC CHẤP NHẬN: signingTime tự khai làm chứng chỉ hết hạn thành 'còn hạn lúc ký': {c:?}"
    );
}

// ======================================================================
// Gap 3 — ca biên ByteRange / Contents
// ======================================================================

/// ByteRange âm / chồng nhau / vượt file: phải được báo là chữ ký HỎNG, không
/// được lặng lẽ biến mất (tài liệu trông như chưa ký) và không được panic.
#[test]
fn bad_byterange_values_are_reported_not_hidden() {
    let signed = signed_pdf("g3br");
    let raw0 = std::fs::read(&signed).unwrap();
    let ([_, a1, b0, b1], _, _) = byte_range(&raw0);
    let len = raw0.len();
    let cases = [
        format!("[0 -1 {b0} {b1}]"),
        format!("[-5 {a1} {b0} {b1}]"),
        format!("[0 {a1} {b0} -9]"),
        format!("[0 {} {b0} {b1}]", b0 + 10), // đoạn 1 chồng lên đoạn 2
        format!("[0 {a1} {b0} {}]", len),     // đoạn 2 vượt hết file
        format!("[0 {a1} {}  {b1}]", len + 7), // đoạn 2 bắt đầu ngoài file
        format!("[0 {a1} {b0}]"),             // thiếu số
        format!("[0 {a1} {b0} {b1} 1 2]"),    // thừa số
        "[9223372036854775808 1 2 3]".to_string(), // tràn i64
    ];
    for (i, text) in cases.iter().enumerate() {
        let mut raw = raw0.clone();
        if text.len() > byte_range(&raw).2 + 1 - byte_range(&raw).1 {
            // chỗ chứa quá hẹp: bỏ phần đệm bằng cách thu hẹp dấu cách
            continue;
        }
        set_byte_range(&mut raw, text);
        let p = tmp(&format!("g3br_{i}.pdf"));
        std::fs::write(&p, &raw).unwrap();
        let r = std::panic::catch_unwind(|| verify_signatures(&p));
        let v = r.unwrap_or_else(|_| panic!("panic với ByteRange {text}")).expect("verify");
        assert_eq!(v.len(), 1, "ByteRange {text}: chữ ký bị ẩn khỏi báo cáo (tài liệu trông như chưa ký): {v:?}");
        assert!(!v[0].intact() && !v[0].is_valid(), "ByteRange {text} vẫn báo nguyên vẹn: {:?}", v[0]);
        assert_eq!(v[0].problem, "byterange_invalid", "ByteRange {text}");
    }
}

/// Byte nối thêm SAU vùng ký (kể cả chỉ một ký tự trắng) phải bị cờ "không phủ
/// toàn bộ" — nhưng phần đã ký vẫn nguyên vẹn.
#[test]
fn any_trailing_byte_after_signed_range_is_flagged() {
    let signed = signed_pdf("g3tail");
    for extra in [&b"\n"[..], b" ", b"%%EOF\n", b"\0", b"JUNKJUNK"] {
        let mut raw = std::fs::read(&signed).unwrap();
        raw.extend_from_slice(extra);
        let p = tmp("g3tail_x.pdf");
        std::fs::write(&p, &raw).unwrap();
        let v = verify(&p);
        assert_eq!(v.len(), 1);
        assert!(v[0].intact(), "{extra:?}: vùng đã ký không đổi: {:?}", v[0]);
        assert!(!v[0].covers_document, "{extra:?}: byte nối thêm không bị cờ");
        assert!(!v[0].is_valid(), "{extra:?}: không được báo hợp lệ hoàn toàn");
    }
}

/// Contents rỗng / không phải hex / cắt cụt / khổng lồ: không panic, không hang,
/// không bao giờ "nguyên vẹn".
#[test]
fn degenerate_contents_never_intact_never_panic() {
    let signed = signed_pdf("g3ct");
    let raw0 = std::fs::read(&signed).unwrap();
    let ([_, a1, b0, _], _, _) = byte_range(&raw0);
    let mut cases: Vec<(&str, Vec<u8>)> = Vec::new();
    // 1) Contents rỗng: hố ByteRange co lại còn 0 byte hex.
    let mut empty = raw0[..a1].to_vec();
    empty.extend_from_slice(&raw0[b0..]);
    cases.push(("rong", empty));
    // 2) Toàn số 0 (ô ký trống).
    let mut zeros = raw0.clone();
    zeros[a1..b0].fill(b'0');
    cases.push(("zeros", zeros));
    // 3) Không phải hex.
    let mut nothex = raw0.clone();
    nothex[a1..a1 + 64].fill(b'Z');
    cases.push(("nothex", nothex));
    // 4) PKCS#7 cắt cụt (giữ 40 byte đầu của DER thật rồi đệm 0).
    let mut trunc = raw0.clone();
    trunc[a1 + 80..b0].fill(b'0');
    cases.push(("trunc", trunc));
    // 5) Độ dài DER khai báo tràn usize (0x88 FF*8).
    let mut ovf = raw0.clone();
    let evil = b"3088ffffffffffffffff";
    ovf[a1..a1 + evil.len()].copy_from_slice(evil);
    cases.push(("ovf", ovf));
    for (name, mut raw) in cases {
        // Giữ ByteRange nhất quán với kích thước hố mới.
        let hole = if name == "rong" { 0 } else { b0 - a1 };
        let b1 = raw.len() - a1 - hole;
        set_byte_range(&mut raw, &format!("[0 {a1} {} {b1}]", a1 + hole));
        let p = tmp(&format!("g3ct_{name}.pdf"));
        std::fs::write(&p, &raw).unwrap();
        let r = std::panic::catch_unwind(|| verify_signatures(&p));
        let v = r.unwrap_or_else(|_| panic!("panic với Contents '{name}'")).expect("verify");
        assert!(v.iter().all(|c| !c.intact()), "Contents '{name}' vẫn báo nguyên vẹn: {v:?}");
    }
}

/// Contents khổng lồ (≈4 MB hex) → không panic, không treo.
#[test]
fn huge_contents_does_not_hang_or_panic() {
    let signed = signed_pdf("g3huge");
    let raw0 = std::fs::read(&signed).unwrap();
    let ([_, a1, b0, _], _, _) = byte_range(&raw0);
    let big = 4 * 1024 * 1024;
    let mut raw = raw0[..a1].to_vec();
    raw.extend(std::iter::repeat(b'0').take(big));
    raw.extend_from_slice(&raw0[b0..]);
    let b1 = raw.len() - a1 - big;
    set_byte_range(&mut raw, &format!("[0 {a1} {} {b1}]", a1 + big));
    let p = tmp("g3huge.pdf");
    std::fs::write(&p, &raw).unwrap();
    let t0 = std::time::Instant::now();
    let r = std::panic::catch_unwind(|| verify_signatures(&p));
    let v = r.expect("panic với Contents khổng lồ").expect("verify");
    assert!(v.iter().all(|c| !c.intact()), "{v:?}");
    assert!(t0.elapsed().as_secs() < 20, "xác thực Contents khổng lồ quá chậm: {:?}", t0.elapsed());
}

/// Digest không hỗ trợ (OID SHA-224 khai trong signerInfo, dữ liệu thực băm
/// SHA-256): trước đây rơi âm thầm về SHA-256 và báo "nguyên vẹn".
#[test]
fn unsupported_digest_algorithm_is_not_silently_accepted() {
    let (der, pem) = make_cert("Digest La", (2020, 1, 1), (2099, 1, 1));
    let base = tmp("g3dg_base.pdf");
    let signed = tmp("g3dg_signed.pdf");
    base_pdf(&base, "X");
    sign_with(&pem, &base, &signed);
    let forged = tmp("g3dg_forged.pdf");
    let mut spec = Spec::new(vec![der]);
    spec.declared_oid = Some(const_oid::db::rfc5912::ID_SHA_224);
    forge(&signed, &forged, &spec);
    let v = std::panic::catch_unwind(|| verify(&forged)).expect("panic với digest lạ");
    assert_eq!(v.len(), 1);
    assert!(!v[0].intact(), "digest không hỗ trợ lại được báo nguyên vẹn: {:?}", v[0]);
}

/// Dò từng byte: đổi 1 byte BẤT KỲ trong vùng ký ⇒ không bao giờ "nguyên vẹn";
/// đổi byte trong Contents ⇒ không panic. (Mutation có hệ thống + ngẫu nhiên
/// bằng LCG cố định để lặp lại được.)
#[test]
fn fuzz_mutations_never_panic_and_never_intact_in_signed_range() {
    let signed = signed_pdf("fz");
    let raw0 = std::fs::read(&signed).unwrap();
    assert!(verify(&signed)[0].is_valid());
    let ([_, a1, b0, b1], _, _) = byte_range(&raw0);
    let p = tmp("fz_x.pdf");
    let check = |raw: &[u8], in_signed: bool, what: &str| {
        std::fs::write(&p, raw).unwrap();
        let r = std::panic::catch_unwind(|| verify_signatures(&p));
        let v = r.unwrap_or_else(|_| panic!("panic: {what}")).unwrap_or_else(|e| panic!("Err {e}: {what}"));
        if in_signed {
            assert!(v.iter().all(|c| !c.intact()), "đổi byte trong vùng ký mà vẫn nguyên vẹn: {what}: {v:?}");
        }
    };
    // 1) mọi byte vùng ký (bước 1 với 1KB đầu, bước 7 phần còn lại), XOR 0x01 và 0x80.
    for i in (0..a1).chain(b0..b0 + b1) {
        if i > 1024 && i % 7 != 0 {
            continue;
        }
        for x in [0x01u8, 0x80] {
            let mut raw = raw0.clone();
            raw[i] ^= x;
            check(&raw, true, &format!("byte {i} ^ {x:#x}"));
        }
    }
    // 2) mutation trong Contents (không bắt buộc có kết luận, chỉ không panic).
    let mut s = 0x9E3779B97F4A7C15u64;
    let mut next = || {
        s = s.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (s >> 33) as usize
    };
    for _ in 0..150 {
        let mut raw = raw0.clone();
        // đổi trong ~2.5KB đầu của Contents (phần CMS thật) để chạm DER
        let i = a1 + next() % 2600;
        raw[i] = b"0123456789abcdefXZ<> \n"[next() % 22];
        check(&raw, false, &format!("contents byte {i}"));
    }
    // 3) cắt cụt tệp ở nhiều điểm.
    for _ in 0..60 {
        let cut = next() % raw0.len();
        check(&raw0[..cut], false, &format!("truncate {cut}"));
    }
}

/// Đối tượng chữ ký tự tham chiếu mình (/Parent, /V về chính nó) + /Prev vòng:
/// không hang, không panic.
#[test]
fn self_referencing_signature_dict_does_not_hang() {
    let signed = signed_pdf("g3self");
    let mut raw = std::fs::read(&signed).unwrap();
    let br = raw.windows(10).position(|w| w == b"/ByteRange").unwrap();
    // object id của dict chứa ByteRange
    let head = &raw[..br];
    let obj_at = head.windows(4).rposition(|w| w == b" obj").unwrap();
    let line_start = head[..obj_at].iter().rposition(|&c| c == b'\n').map(|p| p + 1).unwrap_or(0);
    let id_txt = String::from_utf8_lossy(&head[line_start..obj_at]).to_string();
    let id = id_txt.split_whitespace().next().unwrap().to_string();
    // Nối một revision mới (sau vùng ký) định nghĩa lại chính object đó, tự tham chiếu.
    let prev = {
        let tail = &raw[raw.len() - 64..];
        let s = String::from_utf8_lossy(tail).to_string();
        let k = s.rfind("startxref").unwrap();
        s[k + 9..].split_whitespace().next().unwrap().parse::<usize>().unwrap()
    };
    raw.push(b'\n');
    let off = raw.len();
    raw.extend_from_slice(format!("{id} 0 obj\n<< /Type /Sig /Parent {id} 0 R /V {id} 0 R /Prev {id} 0 R >>\nendobj\n").as_bytes());
    let xr = raw.len();
    raw.extend_from_slice(format!("xref\n{id} 1\n{off:010} 00000 n \ntrailer\n<< /Size 99 /Root 1 0 R /Prev {prev} >>\nstartxref\n{xr}\n%%EOF\n").as_bytes());
    // và một /Prev trỏ vào chính xref mới (vòng)
    let p = tmp("g3self.pdf");
    std::fs::write(&p, &raw).unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    let p2 = p.clone();
    std::thread::spawn(move || {
        let r = std::panic::catch_unwind(|| verify_signatures(&p2));
        let _ = tx.send(r.is_ok());
    });
    let ok = rx.recv_timeout(std::time::Duration::from_secs(30)).expect("verify_signatures bị treo với dict tự tham chiếu");
    assert!(ok, "panic với dict tự tham chiếu");
}

// ======================================================================
// Gap 1 (tiếp) — dấu thời gian RFC 3161 là nguồn thời gian duy nhất đáng tin
// ======================================================================

fn der_tlv(tag: u8, c: &[u8]) -> Vec<u8> {
    let mut v = vec![tag];
    match c.len() {
        n if n < 128 => v.push(n as u8),
        n if n < 256 => v.extend([0x81, n as u8]),
        n => v.extend([0x82, (n >> 8) as u8, n as u8]),
    }
    v.extend_from_slice(c);
    v
}

/// TSTInfo tối giản (RFC 3161) với imprint SHA-256.
fn tstinfo(imprint: &[u8], gen_time: &str) -> Vec<u8> {
    let alg = der_tlv(
        0x30,
        &[der_tlv(0x06, &[0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x01]), der_tlv(0x05, &[])].concat(),
    );
    let mi = der_tlv(0x30, &[alg, der_tlv(0x04, imprint)].concat());
    der_tlv(
        0x30,
        &[der_tlv(0x02, &[1]), der_tlv(0x06, &[0x2A, 0x03, 0x04]), mi, der_tlv(0x02, &[5]), der_tlv(0x18, gen_time.as_bytes())]
            .concat(),
    )
}

fn read_cms(path: &Path) -> ContentInfo {
    let raw = std::fs::read(path).unwrap();
    let ([_, a1, b0, _], _, _) = byte_range(&raw);
    let hex = std::str::from_utf8(&raw[a1..b0]).unwrap();
    let hex = hex.trim_start_matches('<').trim_end_matches('>');
    let bytes: Vec<u8> = (0..hex.len() / 2).map(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).unwrap()).collect();
    let mut r = der::SliceReader::new(&bytes).unwrap();
    <ContentInfo as der::Decode>::decode(&mut r).unwrap()
}

/// Ký giả có kèm dấu thời gian do `tsa_cert` phát hành. `imprint_of` cho phép dùng
/// imprint của chữ ký khác (dấu thời gian "mượn").
fn forge_with_timestamp(
    signed: &Path,
    out: &Path,
    spec: &mut Spec,
    tsa_cert_der: &[u8],
    gen_time: &str,
    wrong_imprint: bool,
) {
    let pass1 = tmp(&format!("ts_pass1_{:?}.pdf", std::thread::current().id()));
    forge(signed, &pass1, spec);
    let ci = read_cms(&pass1);
    let sd = ci.content.decode_as::<cms::signed_data::SignedData>().unwrap();
    let sig = sd.signer_infos.0.iter().next().unwrap().signature.as_bytes().to_vec();
    let imprint = if wrong_imprint { Sha256::digest(b"chu ky khac").to_vec() } else { Sha256::digest(&sig).to_vec() };
    let tst = tstinfo(&imprint, gen_time);
    let tsa_spec = Spec::new(vec![tsa_cert_der.to_vec()]);
    let token = build_signed_data(&tsa_spec, ObjectIdentifier::new_unwrap("1.2.840.113549.1.9.16.1.4"), Some(&tst), None);
    let mut values = SetOfVec::new();
    values.insert(Any::from_der(&token).unwrap()).unwrap();
    spec.unsigned = vec![Attribute { oid: ObjectIdentifier::new_unwrap("1.2.840.113549.1.9.16.2.14"), values }];
    forge(signed, out, spec);
}

fn expired_signed(tag: &str) -> (Vec<u8>, PathBuf) {
    let (der, pem) = make_cert("Het Han", (2000, 1, 1), (2001, 1, 1));
    let base = tmp(&format!("{tag}_base.pdf"));
    let signed = tmp(&format!("{tag}_signed.pdf"));
    base_pdf(&base, "HOPDONG");
    sign_with(&pem, &base, &signed);
    (der, signed)
}

/// Không có dấu thời gian: thời gian ký chỉ là lời khai của người ký và báo cáo
/// phải nói rõ; chứng chỉ đã hết hạn thì cũng phải nói thật là "đã hết hạn".
#[test]
fn report_labels_claimed_time_and_expired_cert_honestly() {
    let (der, signed) = expired_signed("g1b");
    let forged = tmp("g1b_forged.pdf");
    let mut spec = Spec::new(vec![der]);
    spec.signing_time = Some(ymd_secs(2000, 6, 1));
    forge(&signed, &forged, &spec);
    let c = &verify(&forged)[0];
    assert_eq!(c.time_source, "signer-claimed", "{c:?}");
    assert!(!c.time_verified);
    assert_eq!(c.timestamp_status, "none");
    assert!(c.sign_time.starts_with("2000-06-01"), "vẫn hiển thị lời khai: {}", c.sign_time);
    assert!(!c.cert_valid_now, "chứng chỉ hết hạn từ 2001 phải được báo hết hạn: {c:?}");
    assert!(!c.cert_valid_at_signing, "{c:?}");
    assert!(!c.identity_trusted);
}

/// Có dấu thời gian TSA hợp lệ (imprint khớp, chữ ký TSA đúng, EKU timeStamping):
/// đó là thời gian tin cậy → chứng chỉ hết hạn NAY nhưng còn hạn lúc đóng dấu.
#[test]
fn valid_timestamp_is_the_trusted_time_source() {
    let (der, signed) = expired_signed("g1c");
    let tsa = mk_cert("TSA Thu Nghiem", (1999, 1, 1), (2099, 1, 1), CertOpts { tsa: true, ..Default::default() }, key(), None);
    let forged = tmp("g1c_forged.pdf");
    let mut spec = Spec::new(vec![der]);
    spec.signing_time = Some(ymd_secs(2010, 1, 1)); // lời khai SAI (sau hạn) — dấu thời gian mới là sự thật
    forge_with_timestamp(&signed, &forged, &mut spec, tsa.der(), "20000601120000Z", false);
    let c = &verify(&forged)[0];
    assert!(c.intact(), "{c:?}");
    assert_eq!(c.timestamp_status, "valid", "{c:?}");
    assert_eq!(c.time_source, "timestamp");
    assert!(c.time_verified);
    assert_eq!(c.timestamp_tsa, "TSA Thu Nghiem");
    assert!(!c.timestamp_tsa_trusted, "TSA tự ký không có trong danh sách gốc tin cậy");
    assert!(c.sign_time.starts_with("2000-06-01"), "phải hiện giờ của TSA, không phải lời khai: {}", c.sign_time);
    assert!(c.cert_valid_at_signing, "còn hạn lúc đóng dấu: {c:?}");
    assert!(!c.cert_valid_now);
}

/// Dấu thời gian giả: imprint của chữ ký khác / TSA thiếu EKU / rác. Không được
/// được coi là thời gian tin cậy và phải báo "invalid".
#[test]
fn forged_timestamps_are_rejected() {
    let (der, signed) = expired_signed("g1d");
    let good_tsa = mk_cert("TSA", (1999, 1, 1), (2099, 1, 1), CertOpts { tsa: true, ..Default::default() }, key(), None);
    let no_eku = mk_cert("Khong EKU", (1999, 1, 1), (2099, 1, 1), CertOpts::default(), key(), None);
    for (name, tsa, wrong_imprint) in [("imprint", &good_tsa, true), ("eku", &no_eku, false)] {
        let forged = tmp(&format!("g1d_{name}.pdf"));
        let mut spec = Spec::new(vec![der.clone()]);
        spec.signing_time = Some(ymd_secs(2000, 6, 1));
        forge_with_timestamp(&signed, &forged, &mut spec, tsa.der(), "20000601120000Z", wrong_imprint);
        let c = &verify(&forged)[0];
        assert!(c.intact(), "{name}: chữ ký chính vẫn nguyên vẹn: {c:?}");
        assert_eq!(c.timestamp_status, "invalid", "{name}: {c:?}");
        assert_eq!(c.time_source, "signer-claimed", "{name}");
        assert!(!c.time_verified, "{name}");
        assert!(!c.cert_valid_at_signing, "{name}: dấu thời gian giả không được cứu chứng chỉ hết hạn: {c:?}");
    }
    // token là rác
    let forged = tmp("g1d_junk.pdf");
    let mut spec = Spec::new(vec![der]);
    let mut values = SetOfVec::new();
    values.insert(Any::from_der(&der_tlv(0x30, &[0x04, 0x01, 0x00])).unwrap()).unwrap();
    spec.unsigned = vec![Attribute { oid: ObjectIdentifier::new_unwrap("1.2.840.113549.1.9.16.2.14"), values }];
    forge(&signed, &forged, &spec);
    let c = &verify(&forged)[0];
    assert_eq!(c.timestamp_status, "invalid", "{c:?}");
    assert!(!c.time_verified);
}

// ======================================================================
// Gap 2 — toàn vẹn toán học ≠ danh tính đáng tin
// ======================================================================

#[test]
fn self_signed_is_intact_but_never_trusted() {
    let signed = signed_pdf("g2a");
    let c = &verify(&signed)[0];
    assert!(c.is_valid(), "{c:?}");
    assert_eq!(c.chain_status, "self-signed");
    assert!(!c.identity_trusted, "chứng chỉ tự ký không được coi là đáng tin: {c:?}");
    assert_eq!(c.time_source, "signer-claimed");
    assert!(!c.time_verified);
    assert_eq!(c.digest_alg, "SHA-256");
    assert!(c.cert_valid_now && c.cert_valid_at_signing);
}

#[test]
fn pinned_root_makes_identity_trusted_and_other_roots_do_not() {
    let (der, pem) = make_cert("Nguoi Ky", (2020, 1, 1), (2099, 1, 1));
    let base = tmp("g2b_base.pdf");
    let signed = tmp("g2b_signed.pdf");
    base_pdf(&base, "X");
    sign_with(&pem, &base, &signed);
    let t = ff_engine::sign::verify_signatures_with_roots(&signed, &[der.clone()]).unwrap();
    assert!(t[0].identity_trusted && t[0].chain_status == "trusted", "{:?}", t[0]);
    // gốc khác (cùng tên, khác khoá) không được tin
    let other = mk_cert("Nguoi Ky", (2020, 1, 1), (2099, 1, 1), CertOpts::default(), key2(), None);
    let t = ff_engine::sign::verify_signatures_with_roots(&signed, &[other.der().to_vec()]).unwrap();
    assert!(!t[0].identity_trusted && t[0].chain_status == "self-signed", "{:?}", t[0]);
    // tài liệu bị sửa thì dù gốc tin cậy cũng không "trusted"
    let mut raw = std::fs::read(&signed).unwrap();
    raw[20] ^= 1;
    let bad = tmp("g2b_bad.pdf");
    std::fs::write(&bad, raw).unwrap();
    let t = ff_engine::sign::verify_signatures_with_roots(&bad, &[der]).unwrap();
    assert!(!t[0].identity_trusted && !t[0].intact(), "{:?}", t[0]);
}

#[test]
fn certificate_chain_is_really_validated() {
    let ca = mk_cert("Test CA", (2020, 1, 1), (2099, 1, 1), CertOpts { ca: true, ..Default::default() }, key2(), None);
    let leaf = mk_cert("Nguoi Ky CA", (2020, 1, 1), (2099, 1, 1), CertOpts::default(), key(), Some((&ca, key2())));
    // kẻ gian: cùng tên "Test CA" nhưng khoá khác, tự cấp leaf2 "do Test CA cấp"
    let fake_ca = mk_cert("Test CA", (2020, 1, 1), (2099, 1, 1), CertOpts { ca: true, ..Default::default() }, key(), None);
    let leaf2 = mk_cert("Ke Gian", (2020, 1, 1), (2099, 1, 1), CertOpts::default(), key(), Some((&fake_ca, key())));
    let base = tmp("g2c_base.pdf");
    let signed = tmp("g2c_signed.pdf");
    base_pdf(&base, "X");
    sign_with(&leaf.pem(), &base, &signed);

    let mk = |chain: Vec<Vec<u8>>, name: &str| {
        let p = tmp(name);
        forge(&signed, &p, &Spec::new(chain));
        p
    };
    let roots_ca = vec![ca.der().to_vec()];
    // 1) chỉ có leaf, không kèm CA
    let p = mk(vec![leaf.der().to_vec()], "g2c_1.pdf");
    assert_eq!(verify(&p)[0].chain_status, "incomplete");
    // 2) leaf + CA nhưng CA không có trong danh sách gốc
    let p = mk(vec![leaf.der().to_vec(), ca.der().to_vec()], "g2c_2.pdf");
    let c = &verify(&p)[0];
    assert!(c.intact() && c.chain_status == "unknown-root" && !c.identity_trusted, "{c:?}");
    // 3) CA nằm trong danh sách gốc → trusted
    let c = &ff_engine::sign::verify_signatures_with_roots(&p, &roots_ca).unwrap()[0];
    assert!(c.chain_status == "trusted" && c.identity_trusted, "{c:?}");
    // 3b) leaf do CA cấp, CA không kèm trong CMS nhưng có trong danh sách gốc → trusted
    let p1 = mk(vec![leaf.der().to_vec()], "g2c_3b.pdf");
    let c = &ff_engine::sign::verify_signatures_with_roots(&p1, &roots_ca).unwrap()[0];
    assert!(c.chain_status == "trusted" && c.identity_trusted, "{c:?}");
    // 4) leaf2 khai issuer "Test CA" nhưng chữ ký chứng chỉ không khớp khoá CA thật
    let p = mk(vec![leaf2.der().to_vec(), ca.der().to_vec()], "g2c_4.pdf");
    let c = &ff_engine::sign::verify_signatures_with_roots(&p, &roots_ca).unwrap()[0];
    assert!(c.chain_status != "trusted" && !c.identity_trusted, "chuỗi giả được tin: {c:?}");
}

// ======================================================================
// Gap 3 (tiếp) — SubFilter, hố Contents, form/nội dung sau khi ký, DoS
// ======================================================================

fn replace_same_len(raw: &mut [u8], from: &str, to: &str) {
    let pos = raw.windows(from.len()).position(|w| w == from.as_bytes()).expect("không thấy chuỗi");
    assert!(to.len() <= from.len());
    let mut t = to.as_bytes().to_vec();
    t.resize(from.len(), b' ');
    raw[pos..pos + from.len()].copy_from_slice(&t);
}

#[test]
fn subfilter_variants_cades_sha1_and_sha512() {
    let (der, pem) = make_cert("SubFilter", (2020, 1, 1), (2099, 1, 1));
    let base = tmp("g3sf_base.pdf");
    let signed = tmp("g3sf_signed.pdf");
    base_pdf(&base, "SF");
    sign_with(&pem, &base, &signed);

    // ETSI.CAdES.detached (cùng độ dài) — verify phải chạy và ghi nhận SubFilter
    let mut raw = std::fs::read(&signed).unwrap();
    replace_same_len(&mut raw, "adbe.pkcs7.detached", "ETSI.CAdES.detached");
    let cades0 = tmp("g3sf_cades0.pdf");
    std::fs::write(&cades0, &raw).unwrap();
    let cades = tmp("g3sf_cades.pdf");
    forge(&cades0, &cades, &Spec::new(vec![der.clone()]));
    let c = &verify(&cades)[0];
    assert!(c.is_valid() && c.sub_filter == "ETSI.CAdES.detached", "{c:?}");

    // SHA-512 detached
    let p = tmp("g3sf_512.pdf");
    let mut spec = Spec::new(vec![der.clone()]);
    spec.alg = Alg::Sha512;
    forge(&signed, &p, &spec);
    let c = &verify(&p)[0];
    assert!(c.is_valid() && c.digest_alg == "SHA-512", "{c:?}");

    // adbe.pkcs7.sha1: eContent = SHA-1(ByteRange), digest SHA-1
    let mut raw = std::fs::read(&signed).unwrap();
    replace_same_len(&mut raw, "adbe.pkcs7.detached", "adbe.pkcs7.sha1");
    let s1_0 = tmp("g3sf_sha1_0.pdf");
    std::fs::write(&s1_0, &raw).unwrap();
    let s1 = tmp("g3sf_sha1.pdf");
    let mut spec = Spec::new(vec![der.clone()]);
    spec.alg = Alg::Sha1;
    spec.econtent_sha1 = true;
    forge(&s1_0, &s1, &spec);
    let c = &verify(&s1)[0];
    assert!(c.is_valid() && c.digest_alg == "SHA-1" && c.sub_filter == "adbe.pkcs7.sha1", "{c:?}");
    // cùng CMS đóng gói nhưng SubFilter nói "detached" → eContent chen vào là sai
    let mut raw = std::fs::read(&s1).unwrap();
    // đổi SubFilter lại sẽ làm lệch digest; chỉ cần chứng minh: sha1 + sửa 1 byte → hỏng
    raw[30] ^= 1;
    let bad = tmp("g3sf_sha1_bad.pdf");
    std::fs::write(&bad, raw).unwrap();
    assert!(!verify(&bad)[0].intact());
}

/// Hố ByteRange không khớp đúng giá trị /Contents (kể cả khi CMS ký đúng trên
/// vùng đã khai) bị coi là hỏng — chống "signature wrapping".
#[test]
fn byterange_hole_must_match_contents_exactly() {
    let (der, pem) = make_cert("Hole", (2020, 1, 1), (2099, 1, 1));
    let base = tmp("g3h_base.pdf");
    let signed = tmp("g3h_signed.pdf");
    base_pdf(&base, "H");
    sign_with(&pem, &base, &signed);
    let raw0 = std::fs::read(&signed).unwrap();
    let ([_, a1, b0, b1], _, _) = byte_range(&raw0);
    // control: forge trên ByteRange nguyên bản → hợp lệ
    let ok = tmp("g3h_ok.pdf");
    forge(&signed, &ok, &Spec::new(vec![der.clone()]));
    assert!(verify(&ok)[0].is_valid());
    for (name, br) in [
        ("lui1", format!("[0 {} {b0} {}]", a1 - 1, b1)),          // hố bắt đầu từ '<' trở ra
        ("rong", format!("[0 {a1} {} {}]", b0 + 3, b1 - 3)),      // hố che thêm byte sau '>'
        ("som", format!("[0 {} {b0} {}]", a1 + 40, b1)),         // vùng 1 ngắn, hố nuốt 40 ký tự hex đầu
    ] {
        let mut raw = raw0.clone();
        set_byte_range(&mut raw, &br);
        let p0 = tmp(&format!("g3h_{name}_0.pdf"));
        std::fs::write(&p0, &raw).unwrap();
        let p = tmp(&format!("g3h_{name}.pdf"));
        // CMS ký ĐÚNG trên vùng đã khai (kẻ gian có khoá) — chỉ có hố là sai.
        // forge() đọc ByteRange từ tệp nên chữ ký khớp vùng khai báo; nếu hex bị
        // nuốt thì không còn vừa → bỏ qua phần ghi (kiểm tra qua verify).
        let r = std::panic::catch_unwind(|| {
            let mut raw = std::fs::read(&p0).unwrap();
            let ([_, na1, nb0, nb1], _, _) = byte_range(&raw);
            let digest = hash_ranges(Alg::Sha256, &raw[..na1], &raw[nb0..nb0 + nb1]);
            let cms = build_signed_data(&Spec::new(vec![der.clone()]), const_oid::db::rfc5911::ID_DATA, None, Some(&digest));
            let hex: String = cms.iter().map(|b| format!("{b:02x}")).collect();
            // đặt hex vào đầu Contents thật (a1..) bất kể hố khai báo
            raw[a1..a1 + hex.len()].copy_from_slice(hex.as_bytes());
            std::fs::write(&p, raw).unwrap();
        });
        assert!(r.is_ok(), "{name}: dựng tệp");
        let v = verify(&p);
        assert_eq!(v.len(), 1, "{name}: {v:?}");
        assert!(!v[0].intact(), "{name}: hố ByteRange lệch mà vẫn nguyên vẹn: {:?}", v[0]);
        assert_eq!(v[0].problem, "contents_hole_mismatch", "{name}: phải bị chặn đúng ở bước kiểm hố, không phải do trùng hợp lệch digest");
    }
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

/// Nối bản cập nhật tăng dần định nghĩa lại object `id` bằng `body`.
fn append_object(signed: &Path, out: &Path, id: u32, body: &str, root: u32, size: u32) {
    let mut raw = std::fs::read(signed).unwrap();
    let prev = startxref_of(&raw);
    raw.push(b'\n');
    let off = raw.len();
    raw.extend_from_slice(format!("{id} 0 obj\n{body}\nendobj\n").as_bytes());
    let xr = raw.len();
    raw.extend_from_slice(
        format!("xref\n{id} 1\n{off:010} 00000 n \ntrailer\n<< /Size {size} /Root {root} 0 R /Prev {prev} >>\nstartxref\n{xr}\n%%EOF\n")
            .as_bytes(),
    );
    std::fs::write(out, raw).unwrap();
}

/// Form có trường văn bản; ký; rồi (a) đổi giá trị trường, (b) đổi nội dung trang
/// trong một revision sau: cả hai phải bị đánh dấu "sửa sau khi ký" (không coi là
/// "chỉ thêm chữ ký"); phần đã ký vẫn nguyên vẹn. (DocMDP P=2 cho phép điền form
/// nhưng ta không dám suy ra điều đó → báo thận trọng.)
#[test]
fn later_revision_changing_form_field_or_page_content_is_flagged() {
    let base = tmp("g3f_base.pdf");
    {
        let mut doc = Document::with_version("1.5");
        let pages_id = doc.new_object_id();
        let c = doc.add_object(Stream::new(Dictionary::new(), b"BT 0 0 Td ET".to_vec()));
        let page = doc.new_object_id();
        let field = doc.add_object(dictionary! {
            "Type" => "Annot", "Subtype" => "Widget", "FT" => "Tx", "T" => Object::string_literal("ten"),
            "V" => Object::string_literal("Alice"), "Rect" => vec![10.into(), 10.into(), 100.into(), 30.into()], "P" => page,
        });
        doc.objects.insert(page, Object::Dictionary(dictionary! {
            "Type" => "Page", "Parent" => pages_id, "Contents" => c, "Annots" => vec![Object::Reference(field)],
            "MediaBox" => vec![0.into(), 0.into(), 300.into(), 200.into()],
        }));
        doc.objects.insert(pages_id, Object::Dictionary(dictionary! {
            "Type" => "Pages", "Kids" => vec![Object::Reference(page)], "Count" => 1,
        }));
        let cat = doc.add_object(dictionary! {
            "Type" => "Catalog", "Pages" => pages_id,
            "AcroForm" => dictionary! { "Fields" => vec![Object::Reference(field)] },
        });
        doc.trailer.set("Root", cat);
        doc.max_id = doc.objects.keys().map(|(i, _)| *i).max().unwrap();
        doc.save(&base).unwrap();
    }
    let (_der, pem) = make_cert("Form", (2020, 1, 1), (2099, 1, 1));
    let signed = tmp("g3f_signed.pdf");
    sign_with(&pem, &base, &signed);
    assert!(verify(&signed)[0].is_valid());

    let doc = Document::load(&signed).unwrap();
    let field_id = doc.objects.iter().find(|(_, o)| o.as_dict().map(|d| d.get(b"FT").is_ok()).unwrap_or(false) && o.as_dict().unwrap().get(b"Subtype").and_then(|s| s.as_name()).ok() == Some(b"Widget") && o.as_dict().unwrap().get(b"FT").and_then(|s| s.as_name()).ok() == Some(b"Tx")).map(|(i, _)| *i).unwrap();
    let page_id = *doc.get_pages().values().next().unwrap();
    let root = doc.trailer.get(b"Root").unwrap().as_reference().unwrap().0;
    let size = doc.max_id + 5;

    let p = tmp("g3f_field.pdf");
    append_object(
        &signed,
        &p,
        field_id.0,
        &format!("<< /Type /Annot /Subtype /Widget /FT /Tx /T (ten) /V (Mallory) /Rect [10 10 100 30] /P {} 0 R >>", page_id.0),
        root,
        size,
    );
    let c = &verify(&p)[0];
    assert!(c.intact(), "{c:?}");
    assert!(!c.covers_document && !c.later_changes_are_signatures && !c.is_valid(), "sửa trường form sau khi ký không bị đánh dấu: {c:?}");

    let cid = doc.get_dictionary(page_id).unwrap().get(b"Contents").unwrap().as_reference().unwrap();
    let p = tmp("g3f_page.pdf");
    let body = "<< /Length 21 >>\nstream\nBT 5 5 Td (GIA) Tj ET\nendstream";
    append_object(&signed, &p, cid.0, body, root, size);
    let c = &verify(&p)[0];
    assert!(c.intact() && !c.later_changes_are_signatures && !c.is_valid(), "{c:?}");
}

/// Hàng chục nghìn chuỗi "/ByteRange" mồi không được làm xác thực chạy O(n²).
#[test]
fn many_byterange_decoys_do_not_blow_up() {
    let signed = signed_pdf("g3dos");
    let mut raw = std::fs::read(&signed).unwrap();
    for _ in 0..20000 {
        raw.extend_from_slice(b"% /ByteRange [0 1 2 3]\n");
    }
    let p = tmp("g3dos.pdf");
    std::fs::write(&p, &raw).unwrap();
    let t0 = std::time::Instant::now();
    let v = verify(&p);
    assert!(t0.elapsed().as_secs() < 15, "quá chậm: {:?}", t0.elapsed());
    assert!(v.iter().all(|c| !c.is_valid()), "tệp bị rải mồi không được báo hợp lệ hoàn toàn");
}
