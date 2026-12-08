//! Ký số và tách tệp trên tài liệu mã hoá.
//!
//! * `sign_pdf_ex` nối incremental vào tệp gốc: tài liệu chỉ có mật khẩu chủ bị
//!   lopdf gỡ `/Encrypt` khi nạp nên kiểm tra "đang mã hoá" cũ BỎ SÓT → các
//!   object mới (/Reason, /Name, ...) nằm ở dạng rõ trong tệp mã hoá.
//! * `list_signature_fields` đọc tên ô chữ ký (chuỗi) → tệp còn khoá chỉ ra bản mã.
//! * Tách theo bookmark / dải trang / dung lượng trên tệp chỉ-mật-khẩu-chủ phải
//!   giữ lớp bảo vệ; tệp có mật khẩu MỞ (đã nhập) vẫn tách được như trước.

use std::path::{Path, PathBuf};
use std::process::Command;

use ff_engine::*;

fn workspace_root() -> PathBuf {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..").join("..").canonicalize().expect("workspace root");
    let s = p.to_string_lossy().into_owned();
    PathBuf::from(s.strip_prefix(r"\\?\").unwrap_or(&s).to_string())
}

fn pdfium() -> &'static pdfium_render::prelude::Pdfium {
    struct Shared(pdfium_render::prelude::Pdfium);
    unsafe impl Send for Shared {}
    unsafe impl Sync for Shared {}
    static P: std::sync::OnceLock<Shared> = std::sync::OnceLock::new();
    &P.get_or_init(|| {
        if std::env::var("FOFREEXIT_PDFIUM_PATH").is_err() {
            std::env::set_var("FOFREEXIT_PDFIUM_PATH", workspace_root());
        }
        Shared(ff_engine::bind_pdfium().expect("nạp PDFium"))
    })
    .0
}

fn sample() -> PathBuf {
    workspace_root().join("corpus").join("sample-multipage.pdf")
}

fn tmp(name: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("ff_enc2ss_{}_{name}", std::process::id()));
    let _ = std::fs::remove_file(&p);
    p
}

fn encrypt(src: &Path, out: &Path, user: &str, owner: &str, bits: &str, aes: bool, extra: &[&str]) -> bool {
    let Ok(qpdf) = ff_engine::find_qpdf() else { return false };
    let mut args: Vec<String> = vec!["--allow-weak-crypto".into(), "--encrypt".into(), user.into(), owner.into(), bits.into()];
    if bits == "128" {
        args.push(if aes { "--use-aes=y".into() } else { "--use-aes=n".into() });
    }
    args.extend(extra.iter().map(|s| s.to_string()));
    args.push("--".into());
    args.push(src.to_string_lossy().into_owned());
    args.push(out.to_string_lossy().into_owned());
    let _ = std::fs::remove_file(out);
    Command::new(qpdf).args(&args).status().map(|s| s.success()).unwrap_or(false) && out.exists()
}

fn encryption_of(p: &Path) -> Option<String> {
    let qpdf = ff_engine::find_qpdf().expect("qpdf");
    let out = Command::new(qpdf).args(["--show-encryption", &p.to_string_lossy()]).output().expect("qpdf");
    let s = String::from_utf8_lossy(&out.stdout).into_owned();
    if s.contains("File is not encrypted") {
        None
    } else {
        Some(s)
    }
}

fn enc_signature(p: &Path) -> Option<String> {
    let s = encryption_of(p)?;
    Some(
        s.lines()
            .filter(|l| l.starts_with("R =") || l.starts_with("P =") || l.contains("encryption method"))
            .collect::<Vec<_>>()
            .join(" | "),
    )
}

const CASES: [(&str, &str, bool); 3] = [("rc4128", "128", false), ("aes128", "128", true), ("aes256", "256", true)];

fn identity(tag: &str) -> PathBuf {
    let id = tmp(&format!("{tag}.pem"));
    generate_self_signed_id("Kiem Thu Ma Hoa", &id).expect("tạo ID");
    id
}

/// KÝ tài liệu chỉ-mật-khẩu-chủ: hoặc từ chối rõ ràng, hoặc cho ra tệp vẫn mã
/// hoá VÀ đọc đúng chuỗi mới (không rác). Tuyệt đối không được cho ra tệp mà
/// /Reason bị giải mã thành rác hoặc mất mã hoá.
#[test]
fn signing_owner_only_document_never_corrupts_or_strips_protection() {
    let id = identity("sign");
    let mut ran = 0;
    for (name, bits, aes) in CASES {
        let enc = tmp(&format!("sign_src_{name}.pdf"));
        if !encrypt(&sample(), &enc, "", "chu-so-huu", bits, aes, &["--extract=n"]) {
            continue;
        }
        ran += 1;
        let want = enc_signature(&enc).unwrap();
        let out = tmp(&format!("sign_out_{name}.pdf"));
        match sign_pdf(&enc, &id, "LY DO KY THU", "Kiem Thu", &out) {
            Err(e) => {
                assert!(e.to_string().contains("mã hoá"), "{name}: thông báo khó hiểu: {e}");
                assert!(!out.exists(), "{name}: báo lỗi mà vẫn ghi tệp ra");
            }
            Ok(()) => {
                // Cho ký thì tệp ra PHẢI còn đúng lớp bảo vệ và đọc lại đúng.
                assert_eq!(enc_signature(&out).as_deref(), Some(want.as_str()), "{name}: ký làm đổi/mất bảo vệ");
                let qpdf = find_qpdf().unwrap();
                let o = Command::new(qpdf)
                    .args(["--password=chu-so-huu", "--qdf", "--object-streams=disable", &out.to_string_lossy(), "-"])
                    .output()
                    .unwrap();
                let text = String::from_utf8_lossy(&o.stdout);
                assert!(text.contains("LY DO KY THU"), "{name}: /Reason bị giải mã thành rác sau khi ký");
            }
        }
    }
    assert!(ran > 0);
}

#[test]
fn signing_locked_document_is_refused() {
    let id = identity("sign_locked");
    let enc = tmp("sign_locked.pdf");
    if !encrypt(&sample(), &enc, "mo-tai-lieu", "chu-so-huu", "256", true, &[]) {
        return;
    }
    let out = tmp("sign_locked_out.pdf");
    let e = sign_pdf(&enc, &id, "x", "y", &out).expect_err("phải từ chối");
    assert!(e.to_string().contains("mã hoá"), "{e}");
    assert!(!out.exists());
}

/// Đọc ô chữ ký của tệp còn khoá = đọc bản mã → phải từ chối; tệp chỉ-mật-khẩu-
/// chủ (xem được tự nhiên) vẫn liệt kê bình thường.
#[test]
fn list_signature_fields_refuses_locked_but_reads_owner_only() {
    let mut ran = 0;
    for (name, bits, aes) in CASES {
        let locked = tmp(&format!("sigl_locked_{name}.pdf"));
        if !encrypt(&sample(), &locked, "mo-tai-lieu", "chu-so-huu", bits, aes, &[]) {
            continue;
        }
        ran += 1;
        let e = list_signature_fields(&locked).expect_err(&format!("{name}: tệp còn khoá phải bị từ chối"));
        assert!(e.to_string().contains("mã hoá"), "{name}: {e}");
        let owner = tmp(&format!("sigl_owner_{name}.pdf"));
        assert!(encrypt(&sample(), &owner, "", "chu-so-huu", bits, aes, &[]));
        list_signature_fields(&owner).unwrap_or_else(|e| panic!("{name}: tệp chỉ-mật-khẩu-chủ phải đọc được: {e}"));
    }
    assert!(ran > 0);
}

#[test]
fn split_commands_keep_owner_protection_and_password_flow_unchanged() {
    let pdf = pdfium();
    let mut ran = 0;
    for (name, bits, aes) in CASES {
        let enc = tmp(&format!("split_{name}.pdf"));
        if !encrypt(&sample(), &enc, "", "chu-so-huu", bits, aes, &["--extract=n"]) {
            continue;
        }
        ran += 1;
        let want = enc_signature(&enc).unwrap();
        let dir = std::env::temp_dir().join(format!("ff_enc2ss_dir_{}_{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let a = split_by_ranges(pdf, &enc, &[(0, 0), (1, 2)], &dir, "r", None).expect("ranges");
        // Tách theo bookmark vẫn TỪ CHỐI tệp mã hoá (chính sách cũ, có test
        // robust_malformed khẳng định) — quan trọng là không ghi tệp nào ra.
        let b = split_by_bookmarks(pdf, &enc, &dir, "b", None).expect_err("bookmark: phải từ chối");
        assert!(b.to_string().contains("mã hoá"), "{name}: {b}");
        // Dung lượng nhỏ → mỗi trang một tệp.
        let c = split_by_size(pdf, &enc, 1, &dir, "s", None).expect("size");
        assert!(!a.is_empty() && !c.is_empty());
        for f in a.iter().chain(&c) {
            assert_eq!(enc_signature(f).as_deref(), Some(want.as_str()), "{name}: RÒ RỈ bảo vệ {}", f.display());
        }
    }
    assert!(ran > 0);

    // Có mật khẩu MỞ, đã nhập mật khẩu: tách theo dung lượng vẫn chạy như trước.
    let enc = tmp("split_userpw.pdf");
    if encrypt(&sample(), &enc, "mo-tai-lieu", "chu-so-huu", "256", true, &[]) {
        let dir = std::env::temp_dir().join(format!("ff_enc2ss_dir_{}_userpw", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let c = split_by_size(pdf, &enc, 1, &dir, "u", Some("mo-tai-lieu")).expect("tách tệp có mật khẩu mở");
        assert!(!c.is_empty());
        let r = split_by_ranges(pdf, &enc, &[(0, 1)], &dir, "ur", Some("mo-tai-lieu")).expect("ranges");
        assert_eq!(page_count(pdf, &r[0], None).unwrap(), 2);
    }
}
