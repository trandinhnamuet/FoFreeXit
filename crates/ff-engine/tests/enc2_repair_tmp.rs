//! `ensure_openable` (repair qua qpdf) từng để `ff_repaired_*.pdf` trong %TEMP%
//! mãi mãi. Nay: bản dùng một lần (`ensure_openable_guarded`) tự xoá khi hết
//! dùng; bản của giao diện (`ensure_openable`, phải sống tới hết phiên) được
//! ghi nhận để `cleanup_repaired_temp` dọn khi thoát, và bản bỏ lại từ phiên
//! cũ (>3 ngày) bị quét.
//!
//! MỘT test duy nhất: việc quét bản cũ chạy đúng một lần mỗi tiến trình, ở lần
//! repair đầu tiên — nhiều test song song/đan xen sẽ làm kết quả bất định.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

fn workspace_root() -> PathBuf {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..").join("..").canonicalize().expect("workspace root");
    let s = p.to_string_lossy().into_owned();
    PathBuf::from(s.strip_prefix(r"\\?\").unwrap_or(&s).to_string())
}

fn pdfium() -> pdfium_render::prelude::Pdfium {
    if std::env::var("FOFREEXIT_PDFIUM_PATH").is_err() {
        std::env::set_var("FOFREEXIT_PDFIUM_PATH", workspace_root());
    }
    ff_engine::bind_pdfium().expect("nạp PDFium")
}

fn repaired_files(stem_prefix: &str) -> Vec<PathBuf> {
    std::fs::read_dir(std::env::temp_dir())
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().starts_with(&format!("ff_repaired_{stem_prefix}")))
        .map(|e| e.path())
        .collect()
}

fn make_aged(path: &Path, age: Duration) {
    std::fs::write(path, b"%PDF-1.4 stale").unwrap();
    let f = std::fs::OpenOptions::new().write(true).open(path).unwrap();
    f.set_modified(SystemTime::now() - age).unwrap();
}

#[test]
fn repaired_temp_files_are_cleaned_up() {
    let pdf = pdfium();
    let broken = workspace_root().join("corpus").join("corrupt-truncated.pdf");

    // Bản của lần chạy cũ bị bỏ lại: 5 ngày tuổi (phải bị quét) và mới tinh
    // (người dùng khác/cửa sổ khác đang mở — phải giữ).
    let tdir = std::env::temp_dir();
    let stale = tdir.join("ff_repaired_enc2stale_deadbeef.pdf");
    let fresh = tdir.join("ff_repaired_enc2fresh_deadbeef.pdf");
    make_aged(&stale, Duration::from_secs(5 * 24 * 3600));
    make_aged(&fresh, Duration::from_secs(60));

    // 1. Bản dùng một lần: tồn tại khi đang dùng, mất khi hết dùng.
    let kept;
    {
        let g = ff_engine::ensure_openable_guarded(&pdf, &broken, None).expect("repair");
        assert!(g.is_repaired());
        assert_ne!(g.path(), broken.as_path());
        assert!(g.path().exists(), "bản repair phải còn khi đang dùng");
        assert_eq!(ff_engine::page_count(&pdf, g.path(), None).unwrap(), 3);
        kept = g.path().to_path_buf();
    }
    assert!(!kept.exists(), "bản repair PHẢI bị xoá khi guard bị huỷ: {}", kept.display());

    // Tệp mở thẳng được → không tạo gì, guard không xoá tệp GỐC.
    let good = workspace_root().join("corpus").join("sample-multipage.pdf");
    {
        let g = ff_engine::ensure_openable_guarded(&pdf, &good, None).expect("mở thẳng");
        assert!(!g.is_repaired());
        assert_eq!(g.path(), good.as_path());
    }
    assert!(good.exists(), "guard không được xoá tệp gốc");

    // 2. Bản của giao diện: sống tới khi dọn khi thoát.
    let ui = ff_engine::ensure_openable(&pdf, &broken, None).expect("repair");
    assert!(ui.exists());
    let removed = ff_engine::cleanup_repaired_temp();
    assert!(removed >= 1, "phải dọn được bản repair của tiến trình này");
    assert!(!ui.exists(), "bản repair của giao diện phải bị xoá sau cleanup: {}", ui.display());
    assert_eq!(ff_engine::cleanup_repaired_temp(), 0, "dọn lần hai không còn gì");

    // 3. Quét bản cũ: tệp 5 ngày tuổi mất, tệp mới giữ nguyên.
    assert!(!stale.exists(), "bản repair bỏ lại >3 ngày phải bị quét");
    assert!(fresh.exists(), "bản repair mới (có thể đang được cửa sổ khác dùng) phải được giữ");
    let _ = std::fs::remove_file(&fresh);

    // 4. Repair thất bại (không phải PDF) → không để lại tệp dở.
    let notpdf = tdir.join(format!("ff_enc2_notpdf_{}.pdf", std::process::id()));
    std::fs::write(&notpdf, b"not a PDF").unwrap();
    assert!(ff_engine::ensure_openable(&pdf, &notpdf, None).is_err());
    assert!(ff_engine::ensure_openable_guarded(&pdf, &notpdf, None).is_err());
    let left = repaired_files(&format!("ff_enc2_notpdf_{}", std::process::id()));
    assert!(left.is_empty(), "repair lỗi vẫn để lại tệp: {left:?}");
    let _ = std::fs::remove_file(&notpdf);
}
