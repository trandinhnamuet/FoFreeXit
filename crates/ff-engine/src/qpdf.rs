//! Lớp an toàn bao ngoài PDFium, dùng QPDF qua CLI (`qpdf.exe` prebuilt, xem
//! `scripts/fetch-qpdf.ps1`) — đúng vai trò đã chốt ở `docs/02-tech-stack.md`
//! ("QPDF cho cấu trúc/mã hoá/repair"):
//!
//! 1. `repair()` — sửa file hỏng (xref/trailer sai) TRƯỚC khi PDFium mở, để
//!    không bị `FormatError` trên file PDFium tự đọc thô không nổi.
//! 2. `encrypt_with_password()` — áp lại mật khẩu/mã hoá lên file đã được
//!    PDFium/lopdf chỉnh sửa (ghi ra bản KHÔNG mã hoá), để thao tác trang trên
//!    file có mật khẩu không làm hỏng/mất mã hoá gốc.
//!
//! QPDF thoát mã 0 = không vấn đề, 3 = thành công nhưng có cảnh báo (file vẫn
//! ghi ra được — vd khi repair xref hỏng), 2 = lỗi thật. Coi 0 và 3 là OK.

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::EngineError;

/// Tìm `qpdf.exe`. Thứ tự: biến môi trường `FOFREEXIT_QPDF_PATH` (đường dẫn
/// tới file exe hoặc thư mục chứa nó) → `<cwd>/qpdf/bin/qpdf.exe` → cạnh file
/// thực thi hiện tại → `qpdf` trong PATH hệ thống.
pub fn find_qpdf() -> Result<PathBuf, EngineError> {
    let exe_name = if cfg!(windows) { "qpdf.exe" } else { "qpdf" };

    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(p) = std::env::var("FOFREEXIT_QPDF_PATH") {
        let p = PathBuf::from(p);
        if p.is_dir() {
            candidates.push(p.join(exe_name));
        } else {
            candidates.push(p);
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(cwd.join("qpdf").join("bin").join(exe_name));
        candidates.push(cwd.join(exe_name));
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join(exe_name));
        }
    }

    for c in &candidates {
        if c.is_file() {
            return Ok(c.clone());
        }
    }

    // Cuối cùng thử PATH hệ thống.
    if Command::new(exe_name).arg("--version").output().is_ok() {
        return Ok(PathBuf::from(exe_name));
    }

    Err(EngineError::Pdfium(format!(
        "không tìm thấy qpdf. Đặt biến môi trường FOFREEXIT_QPDF_PATH, hoặc chạy scripts/fetch-qpdf.ps1. Đã thử: {}",
        candidates.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join("; ")
    )))
}

/// `qpdf.exe` hiểu nhầm tiền tố verbatim `\\?\...` (sinh ra bởi
/// `Path::canonicalize()` trên Windows) thành đường dẫn UNC, làm sai lệch
/// path truyền qua command-line. Bỏ tiền tố này trước khi đưa vào argv —
/// an toàn vì các path engine dùng đều ngắn, không cần hỗ trợ path dài.
fn path_arg(p: &Path) -> String {
    let s = p.to_string_lossy();
    s.strip_prefix(r"\\?\").unwrap_or(&s).to_string()
}

fn run_qpdf(args: &[&str]) -> Result<(), EngineError> {
    run_qpdf_stdout(args).map(|_| ())
}

/// Như [`run_qpdf`] nhưng trả cả stdout (dùng khi ghi kết quả ra `-`).
fn run_qpdf_stdout(args: &[&str]) -> Result<Vec<u8>, EngineError> {
    let qpdf = find_qpdf()?;
    let output = Command::new(&qpdf)
        .args(args)
        .output()
        .map_err(|e| EngineError::Pdfium(format!("chạy qpdf thất bại: {e}")))?;

    // 0 = OK, 3 = OK nhưng có cảnh báo (vd đã tự sửa xref hỏng). Khác đi = lỗi thật.
    match output.status.code() {
        Some(0) | Some(3) => Ok(output.stdout),
        _ => {
            let stderr = String::from_utf8_lossy(&output.stderr);
            // Sai mật khẩu → câu rõ ràng (giữ "invalid password" để UI nhận diện).
            if stderr.contains("invalid password") {
                return Err(EngineError::Pdfium("sai mật khẩu (invalid password)".into()));
            }
            // Không có header PDF / không dựng lại được trailer → không phải PDF
            // (vd mở nhầm .txt/.docx đổi đuôi) — câu dễ hiểu thay cho log qpdf.
            if stderr.contains("can't find PDF header") || stderr.contains("unable to find trailer dictionary") {
                return Err(EngineError::Pdfium(
                    "tệp không phải PDF hợp lệ hoặc hỏng nặng, không khôi phục được (not a PDF)".into(),
                ));
            }
            // Dòng lỗi cuối của qpdf, bỏ tiền tố "qpdf: <đường dẫn>: " và mã thoát.
            let last = stderr.lines().rev().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
            let last = last.strip_prefix("qpdf: ").unwrap_or(last);
            Err(EngineError::Pdfium(format!("qpdf lỗi: {last}")))
        }
    }
}

/// Sửa file PDF hỏng (xref/trailer sai, thiếu startxref...) bằng cách đọc rồi
/// ghi lại qua QPDF — QPDF tự dựng lại cross-reference table khi cần. Ghi kết
/// quả ra `output`; không sửa `input`.
pub fn repair(input: &Path, output: &Path) -> Result<(), EngineError> {
    let i = path_arg(input);
    let o = path_arg(output);
    run_qpdf(&[&i, &o])?;
    ensure_trailer_size(output)
}

/// Tệp mất cả trailer (bị cắt cụt): qpdf dựng lại xref nhưng giữ nguyên trailer
/// "mồ côi" → thiếu /Size (qpdf chỉ cảnh báo). PDFium bỏ qua, còn lopdf (bookmark,
/// liên kết, đính kèm, form…) từ chối "invalid file trailer". Bổ sung /Size = số
/// mục của bảng xref cuối. Trailer nằm SAU bảng xref nên offset không đổi.
fn ensure_trailer_size(path: &Path) -> Result<(), EngineError> {
    let mut bytes = std::fs::read(path)?;
    let Some(t) = rfind_bytes(&bytes, b"trailer") else { return Ok(()) };
    let Some(open) = find_bytes(&bytes[t..], b"<<").map(|p| p + t) else { return Ok(()) };
    let end = find_bytes(&bytes[open..], b"startxref").map(|p| p + open).unwrap_or(bytes.len());
    if find_bytes(&bytes[open..end], b"/Size").is_some() {
        return Ok(());
    }
    // Dòng "xref" rồi "0 N" của bảng cuối cùng (trước trailer).
    let Some(x) = rfind_bytes(&bytes[..t], b"xref") else { return Ok(()) };
    let head = String::from_utf8_lossy(&bytes[x + 4..(x + 64).min(t)]).into_owned();
    let mut it = head.split_ascii_whitespace();
    let (Some(_first), Some(n)) = (it.next(), it.next().and_then(|v| v.parse::<u64>().ok())) else { return Ok(()) };
    let ins = format!(" /Size {n}");
    bytes.splice(open + 2..open + 2, ins.into_bytes());
    std::fs::write(path, bytes)?;
    Ok(())
}

fn find_bytes(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

fn rfind_bytes(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).rposition(|w| w == needle)
}

/// Quyền hạn áp khi mã hoá (Phase 5) — map thẳng sang cờ AES-256 của qpdf.
/// Mặc định: cho phép tất cả (chỉ chặn bằng mật khẩu mở file).
#[derive(Clone, Copy, Debug)]
pub struct Permissions {
    /// In tài liệu (`--print=full|none`).
    pub allow_print: bool,
    /// Sửa nội dung (`--modify=all|none`).
    pub allow_modify: bool,
    /// Sao chép/trích text & ảnh (`--extract=y|n`).
    pub allow_extract: bool,
    /// Thêm/sửa chú thích + điền form (`--annotate=y|n`).
    pub allow_annotate: bool,
}

impl Default for Permissions {
    fn default() -> Self {
        Self { allow_print: true, allow_modify: true, allow_extract: true, allow_annotate: true }
    }
}

/// Mã hoá `input` (đang KHÔNG mã hoá) thành `output`, AES-256, permissions
/// đầy đủ. Giữ cho tương thích — bản đầy đủ: [`encrypt_with_password_perms`].
pub fn encrypt_with_password(
    input: &Path,
    output: &Path,
    user_password: &str,
    owner_password: &str,
) -> Result<(), EngineError> {
    encrypt_with_password_perms(input, output, user_password, owner_password, Permissions::default())
}

/// Mã hoá AES-256 với user password (mở file), owner password (đổi quyền) và
/// bộ quyền hạn chỉ định. Owner password rỗng → qpdf dùng user password làm
/// owner (tránh file "khoá quyền nhưng ai cũng mở được" thiếu chủ đích).
pub fn encrypt_with_password_perms(
    input: &Path,
    output: &Path,
    user_password: &str,
    owner_password: &str,
    perms: Permissions,
) -> Result<(), EngineError> {
    let i = path_arg(input);
    let o = path_arg(output);
    let owner = if owner_password.is_empty() { user_password } else { owner_password };
    let print = if perms.allow_print { "--print=full" } else { "--print=none" };
    let modify = if perms.allow_modify { "--modify=all" } else { "--modify=none" };
    let extract = if perms.allow_extract { "--extract=y" } else { "--extract=n" };
    let annotate = if perms.allow_annotate { "--annotate=y" } else { "--annotate=n" };
    run_qpdf(&[
        "--encrypt",
        user_password,
        owner,
        "256",
        print,
        modify,
        extract,
        annotate,
        "--",
        &i,
        &o,
    ])
}

/// Giải mã `input` (mở bằng `password`) và trả về BYTES của bản không mã hoá
/// — KHÔNG ghi bản giải mã ra đĩa. Dùng khi engine chỉ cần đọc nội dung của
/// một tài liệu chỉ có mật khẩu chủ sở hữu: bản rõ chỉ tồn tại trong bộ nhớ
/// tiến trình, không để lại tệp tạm cho người/tiến trình khác đọc được.
pub fn decrypt_to_memory(input: &Path, password: &str) -> Result<Vec<u8>, EngineError> {
    let i = path_arg(input);
    let pw = format!("--password={password}");
    run_qpdf_stdout(&[&pw, "--decrypt", "--", &i, "-"])
}

/// Áp lại NGUYÊN VẸN lớp mã hoá của `source` lên `file` (ghi đè tại chỗ):
/// cùng thuật toán (AES-256/AES-128/RC4), cùng cờ quyền `/P`, cùng mật khẩu
/// người dùng VÀ chủ sở hữu — mà KHÔNG cần biết mật khẩu, vì qpdf chép thẳng
/// từ điển `/Encrypt` của `source`.
///
/// Dùng sau khi lopdf ghi ra bản KHÔNG mã hoá của một tài liệu chỉ có mật
/// khẩu chủ sở hữu (lopdf tự mở bằng mật khẩu rỗng và gỡ `/Encrypt`), để kết
/// quả giữ đúng lớp bảo vệ của bản gốc thay vì bị tháo sạch.
///
/// `source` phải mở được bằng mật khẩu rỗng; tệp có mật khẩu MỞ tài liệu sẽ
/// làm qpdf báo "invalid password" (và luồng gọi phải chặn từ trước).
pub fn copy_encryption(source: &Path, file: &Path) -> Result<(), EngineError> {
    let mut tmp = file.as_os_str().to_os_string();
    tmp.push(".ffenc.tmp");
    let tmp = PathBuf::from(tmp);
    let arg = format!("--copy-encryption={}", path_arg(source));
    let i = path_arg(file);
    let o = path_arg(&tmp);
    let r = run_qpdf(&[&arg, "--", &i, &o]).and_then(|_| {
        std::fs::rename(&tmp, file).map_err(|e| EngineError::Pdfium(format!("thay tệp đã mã hoá lại: {e}")))
    });
    if r.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    r
}

/// Lưu tối ưu: nén object stream + dọn object không còn tham chiếu (rác sau
/// khi sửa/redact — object đã tách khỏi trang nhưng vẫn nằm trong file).
/// `--object-streams=generate` gộp object; qpdf tự loại object mồ côi khi ghi.
pub fn optimize_save(input: &Path, output: &Path) -> Result<(), EngineError> {
    let i = path_arg(input);
    let o = path_arg(output);
    run_qpdf(&["--object-streams=generate", "--compress-streams=y", "--", &i, &o])
}

/// GỠ mật khẩu/mã hoá: giải mã `input` (mở bằng `password`) và ghi bản KHÔNG
/// mã hoá ra `output`. Cần đúng password (user hoặc owner).
pub fn decrypt_remove_password(
    input: &Path,
    password: &str,
    output: &Path,
) -> Result<(), EngineError> {
    let i = path_arg(input);
    let o = path_arg(output);
    let pw = format!("--password={password}");
    run_qpdf(&[&pw, "--decrypt", &i, &o])
}

/// Mở `input` bằng PDFium an toàn cho cả file hỏng và file mã hoá:
/// 1. Nếu mở thẳng được (đúng password nếu có) → dùng luôn.
/// 2. Nếu PDFium báo lỗi format (không phải do password) → thử `repair()` rồi mở lại.
/// Trả về đường dẫn THỰC SỰ nên dùng để mở tiếp (có thể là `input` hoặc 1 file tạm đã repair).
pub fn ensure_openable(
    pdfium: &pdfium_render::prelude::Pdfium,
    input: &Path,
    password: Option<&str>,
) -> Result<PathBuf, EngineError> {
    if pdfium.load_pdf_from_file(input, password).is_ok() {
        return Ok(input.to_path_buf());
    }
    // Kèm băm đường dẫn đầy đủ: 2 tệp trùng tên ở 2 thư mục (hoặc 2 cửa sổ app)
    // không ghi đè bản sửa của nhau.
    let tag = {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        input.hash(&mut h);
        h.finish() as u32
    };
    let repaired = std::env::temp_dir().join(format!(
        "ff_repaired_{}_{tag:08x}.pdf",
        // file_stem (không phải file_name) để khỏi thành "x.pdf.pdf".
        input.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
    ));
    repair(input, &repaired)?;
    pdfium
        .load_pdf_from_file(&repaired, password)
        .map_err(|e| EngineError::Pdfium(format!("vẫn không mở được sau khi repair: {e}")))?;
    Ok(repaired)
}
