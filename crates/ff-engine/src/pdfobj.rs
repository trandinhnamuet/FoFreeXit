//! Tiện ích tầng PDF object (lopdf) dùng chung cho sanitize / đính kèm /
//! thuộc tính / trợ năng: giải mã/mã hoá text string, deref, name tree,
//! đọc/ghi stream, ngày PDF.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use lopdf::{Dictionary, Document, Object, ObjectId, StringFormat};

use crate::EngineError;

pub(crate) fn lerr<E: std::fmt::Display>(ctx: &'static str) -> impl Fn(E) -> EngineError {
    move |e| EngineError::Pdfium(format!("{ctx}: {e}"))
}

// --------------------------------------------------------------- đệm tài liệu
//
// Mở 1 tài liệu trong app bắn 5–6 lệnh đọc (chú thích, bookmark, liên kết,
// đính kèm, trường form, chữ ký) và MỖI lệnh phân tích lại TOÀN BỘ tệp bằng
// lopdf — đo được 1,5–3,4 s mỗi lệnh với bài báo 15 trang, 6–27 s với sổ tay
// IRS 126 trang. Đệm bản đã phân tích để cả loạt chỉ trả giá 1 lần.
//
// AN TOÀN LÀ TRÊN HẾT: khoá đệm gồm đường dẫn + độ dài + VÂN TAY NỘI DUNG của
// toàn bộ tệp (không chỉ mtime — mtime có thể không đổi khi ghi đè rất nhanh,
// và trả bản cũ sau khi lưu là lỗi nặng hơn nhiều so với chậm). Mọi lần `load`
// vẫn đọc tệp từ đĩa; chỉ bỏ qua bước PHÂN TÍCH (phần đắt gấp hàng trăm lần).

/// Số tài liệu giữ trong đệm (đủ cho thao tác so sánh/trộn 2 tệp + tệp đang mở).
const CACHE_SLOTS: usize = 3;
/// Không đệm tệp lớn hơn mức này (bộ nhớ của Document lớn gấp nhiều lần tệp).
const CACHE_MAX_FILE: u64 = 64 * 1024 * 1024;
/// Mục không được dùng lại trong khoảng này sẽ bị bỏ — phiên làm việc dài
/// không giữ mãi tài liệu đã rời khỏi màn hình.
const CACHE_TTL_SECS: u64 = 90;

struct CacheEntry {
    path: PathBuf,
    len: u64,
    fp: u64,
    used: Instant,
    doc: Arc<Document>,
}

static DOC_CACHE: Mutex<Vec<CacheEntry>> = Mutex::new(Vec::new());

/// Khoá "một chuyến bay" theo đường dẫn: 5 lệnh sidebar cùng mở 1 tệp bắn ra
/// CÙNG LÚC → nếu không chặn, cả 5 đều trượt đệm và phân tích song song (5 lần
/// CPU + 5 lần bộ nhớ, đo được lệnh còn treo 24 s sau khi người dùng đã sang
/// tài liệu khác). Chặn ở đây: lệnh đầu phân tích, 4 lệnh sau chờ rồi lấy bản
/// đã đệm.
static INFLIGHT: Mutex<Vec<(PathBuf, Arc<Mutex<()>>)>> = Mutex::new(Vec::new());

fn inflight_gate(path: &Path) -> Arc<Mutex<()>> {
    let mut m = INFLIGHT.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, g)) = m.iter().find(|(p, _)| p == path) {
        return g.clone();
    }
    let g = Arc::new(Mutex::new(()));
    m.push((path.to_path_buf(), g.clone()));
    // Mục không còn ai cầm (chỉ bảng giữ) → bỏ, để bảng không phình theo phiên.
    m.retain(|(_, g)| Arc::strong_count(g) > 1);
    g
}

/// Đặt `FOFREEXIT_DOC_CACHE=0` để tắt đệm (dùng khi đo trước/sau).
///
/// Đọc biến môi trường ĐÚNG MỘT LẦN: app gọi `std::env::set_var` lúc khởi động
/// trên luồng lệnh bất kỳ, mà `set_var` chạy song song với `var` là hành vi
/// không xác định.
fn cache_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| !matches!(std::env::var("FOFREEXIT_DOC_CACHE").as_deref(), Ok("0") | Ok("off")))
}

/// Vân tay nội dung tệp (FNV-1a 64 trên khối 8 byte + xoay bit). Không phải
/// hàm băm mật mã — chỉ cần phát hiện tệp ĐÃ ĐỔI, và đã có cả độ dài trong khoá.
fn fingerprint(b: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325 ^ (b.len() as u64);
    let mut it = b.chunks_exact(8);
    for w in &mut it {
        h ^= u64::from_le_bytes([w[0], w[1], w[2], w[3], w[4], w[5], w[6], w[7]]);
        h = h.wrapping_mul(0x100_0000_01b3);
        h = h.rotate_left(27);
    }
    for &x in it.remainder() {
        h ^= x as u64;
        h = h.wrapping_mul(0x100_0000_01b3);
    }
    h
}

/// Xoá mọi bản đệm (dùng trong test và khi cần chắc chắn đọc lại từ đĩa).
#[allow(dead_code)]
pub(crate) fn cache_clear() {
    if let Ok(mut c) = DOC_CACHE.lock() {
        c.clear();
    }
}

/// Mở tài liệu bằng lopdf; file có trailer phi chuẩn → chuẩn hoá qua qpdf
/// (file tạm) rồi mở lại.
///
/// Có đệm: tệp đọc lại y nguyên (cùng độ dài + vân tay) không phân tích lại.
pub(crate) fn load(input: &Path) -> Result<Document, EngineError> {
    if !cache_enabled() {
        return load_uncached(input);
    }
    // Đọc tệp để lấy vân tay. Tệp không đọc được (thư mục, không tồn tại,
    // quá lớn) → đi đường cũ, y như trước.
    let len = match std::fs::metadata(input) {
        Ok(m) if m.is_file() && m.len() <= CACHE_MAX_FILE => m.len(),
        _ => return load_uncached(input),
    };
    let Ok(bytes) = std::fs::read(input) else { return load_uncached(input) };
    let fp = fingerprint(&bytes);
    drop(bytes);

    if let Some(d) = cache_get(input, len, fp) {
        return Ok(d);
    }

    // Trượt đệm: chỉ MỘT luồng được phân tích tệp này; các luồng khác chờ ở
    // đây rồi lấy bản vừa phân tích xong.
    //
    // Khoá chỉ bao phần PHÂN TÍCH, KHÔNG bao phần nhân bản: nhân bản tài liệu
    // lớn mất hàng trăm ms, nếu làm trong khoá thì 4 lệnh còn lại của loạt mở
    // sẽ nối đuôi nhau thay vì chạy song song.
    let gate = inflight_gate(input);
    let shared = {
        let _flight = gate.lock().unwrap_or_else(|e| e.into_inner());
        match cache_get_arc(input, len, fp) {
            Some(a) => a,
            None => {
                let doc = load_uncached(input)?;
                // Tệp có thể vừa bị ghi đè GIỮA lúc lấy vân tay và lúc phân
                // tích. Đọc lại vân tay: lệch → trả tài liệu nhưng KHÔNG đệm
                // (thà chậm còn hơn đệm sai).
                let same = std::fs::read(input)
                    .map(|b| b.len() as u64 == len && fingerprint(&b) == fp)
                    .unwrap_or(false);
                if !same {
                    return Ok(doc);
                }
                let shared = Arc::new(doc);
                cache_put(input, len, fp, shared.clone());
                shared
            }
        }
    };
    Ok((*shared).clone())
}

/// Bản đã đệm của đúng nội dung này (chưa nhân bản), và dọn mục quá hạn.
fn cache_get_arc(path: &Path, len: u64, fp: u64) -> Option<Arc<Document>> {
    let now = Instant::now();
    let mut c = DOC_CACHE.lock().ok()?;
    c.retain(|e| now.duration_since(e.used).as_secs() < CACHE_TTL_SECS);
    let e = c.iter_mut().find(|e| e.path == path && e.len == len && e.fp == fp)?;
    e.used = now;
    Some(e.doc.clone())
}

/// Bản sao độc lập của tài liệu đã đệm (nhân bản NGOÀI khoá).
fn cache_get(path: &Path, len: u64, fp: u64) -> Option<Document> {
    cache_get_arc(path, len, fp).map(|a| (*a).clone())
}

fn cache_put(path: &Path, len: u64, fp: u64, doc: Arc<Document>) {
    let Ok(mut c) = DOC_CACHE.lock() else { return };
    // Cùng đường dẫn nhưng nội dung khác → bản cũ vô dụng, bỏ đi.
    c.retain(|e| e.path != path);
    c.push(CacheEntry { path: path.to_path_buf(), len, fp, used: Instant::now(), doc });
    while c.len() > CACHE_SLOTS {
        let oldest = c.iter().enumerate().min_by_key(|(_, e)| e.used).map(|(i, _)| i).unwrap_or(0);
        c.remove(oldest);
    }
}

/// Số lần THẬT SỰ phân tích tệp (dùng cho test đệm/một-chuyến-bay).
static PARSES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

#[allow(dead_code)]
pub(crate) fn parse_count() -> u64 {
    PARSES.load(std::sync::atomic::Ordering::Relaxed)
}

fn load_uncached(input: &Path) -> Result<Document, EngineError> {
    PARSES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    match Document::load(input) {
        Ok(d) => Ok(d),
        Err(first) => {
            let norm = std::env::temp_dir().join(format!(
                "ff_lopdf_norm_{}_{}.pdf",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_nanos())
                    .unwrap_or(0)
            ));
            if crate::qpdf::repair(input, &norm).is_err() {
                return Err(EngineError::Pdfium(format!("không đọc được cấu trúc PDF: {first}")));
            }
            let r = Document::load(&norm).map_err(lerr("lopdf load"));
            let _ = std::fs::remove_file(&norm);
            r
        }
    }
}

/// Mức bảo vệ của tài liệu VỪA mở bằng lopdf.
///
/// lopdf (`Reader::read`) tự thử mật khẩu RỖNG khi nạp: mở được thì nó giải mã
/// hết object VÀ GỠ `/Encrypt` khỏi trailer. Vì vậy `Document::is_encrypted()`
/// một mình KHÔNG đủ để biết tệp có được bảo vệ hay không:
///
/// * `Locked` — còn `/Encrypt`: mật khẩu rỗng không mở được (tệp có mật khẩu
///   mở tài liệu, hoặc lopdf không hỗ trợ kiểu mã hoá đó — lopdf 0.36 KHÔNG
///   xác thực nổi mật khẩu rỗng của AES-256, nên tệp AES-256 chỉ-mật-khẩu-chủ
///   cũng rơi vào đây và phải nhờ qpdf mở, xem [`unlock_owner_only`]). Mọi
///   string/stream đọc ra là BẢN MÃ → đọc ra nội dung rác, ghi vào thì hỏng tệp.
/// * `OwnerOnly` — `encryption_state` có giá trị: tệp CHỈ có mật khẩu chủ
///   (ai cũng mở xem được, nhưng bị giới hạn quyền). Nội dung đọc ra là THẬT,
///   nhưng lopdf đã gỡ `/Encrypt` → ghi lại bằng lopdf sẽ cho ra bản KHÔNG mã
///   hoá, tức là tự ý tháo lớp bảo vệ của tài liệu.
/// * `None` — tệp không mã hoá.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Protection {
    None,
    OwnerOnly,
    Locked,
}

pub(crate) fn protection(doc: &Document) -> Protection {
    if doc.is_encrypted() {
        Protection::Locked
    } else if doc.encryption_state.is_some() {
        Protection::OwnerOnly
    } else {
        Protection::None
    }
}

/// Câu báo lỗi cho tài liệu còn khoá. Giữ nguyên từ "mã hoá" (test/robust_malformed
/// và UI dựa vào đó) và kèm mã "ENCRYPTED" để lớp trên phân loại được.
fn locked_msg() -> EngineError {
    EngineError::Pdfium(
        "tài liệu đang mã hoá bằng mật khẩu mở tài liệu — hãy mở tệp bằng mật khẩu \
         (hoặc Bảo vệ ▸ Gỡ mật khẩu) rồi thử lại (ENCRYPTED)"
            .into(),
    )
}

fn owner_only_msg() -> EngineError {
    EngineError::Pdfium(
        "tài liệu được mã hoá bằng mật khẩu chủ sở hữu (giới hạn quyền) — ghi đè bằng \
         chức năng này sẽ làm MẤT lớp bảo vệ. Hãy Bảo vệ ▸ Gỡ mật khẩu trước nếu thật sự \
         muốn bỏ bảo vệ (ENCRYPTED)"
            .into(),
    )
}

/// Tệp lopdf báo `Locked` nhưng THỰC RA mở được bằng mật khẩu rỗng (chỉ có
/// mật khẩu chủ sở hữu): lopdf 0.36 không xác thực nổi mật khẩu rỗng của
/// AES-256 (R=6), nên một tài liệu mà PDFium/Acrobat mở tự nhiên lại bị coi
/// như có mật khẩu mở. Nhờ qpdf giải mã ra bản tạm rồi đọc bản đó, để AES-256
/// hành xử GIỐNG HỆT RC4-128/AES-128 thay vì tuỳ thuật toán mà lúc được lúc
/// không.
///
/// `None` = đúng là có mật khẩu mở tài liệu (qpdf cũng không mở nổi).
fn unlock_owner_only(input: &Path) -> Option<Document> {
    // Giải mã THẲNG VÀO BỘ NHỚ: không để lại tệp rõ trong thư mục tạm, kể cả
    // trong tích tắc. Bản rõ này cũng KHÔNG được coi là "tệp thường" — người
    // gọi vẫn phải áp lại mã hoá khi ghi (xem [`Writer::save`]).
    let bytes = crate::qpdf::decrypt_to_memory(input, "").ok()?;
    Document::load_mem(&bytes).ok().filter(|d| !d.is_encrypted())
}

/// Mở tài liệu để ĐỌC NỘI DUNG: từ chối tệp có mật khẩu MỞ tài liệu
/// (string/stream là bản mã nên mọi thứ đọc ra đều là rác). Tệp chỉ có mật
/// khẩu chủ vẫn đọc được — đúng như qpdf/PDFium, vì người dùng mở xem tệp đó
/// không cần mật khẩu.
pub(crate) fn load_readable(input: &Path) -> Result<Document, EngineError> {
    let doc = load(input)?;
    match protection(&doc) {
        Protection::Locked => unlock_owner_only(input).ok_or_else(locked_msg),
        _ => Ok(doc),
    }
}

/// Mở tài liệu để GHI bằng lopdf: từ chối MỌI tệp có mã hoá.
///
/// lopdf writer không mã hoá lại: ghi ra tệp chỉ-mật-khẩu-chủ sẽ cho bản giải
/// mã hoàn toàn (rò rỉ), còn ghi ra tệp còn khoá thì chuỗi mới nằm ở dạng rõ
/// trong tệp mã hoá → người đọc giải mã nó thành rác (mất dữ liệu âm thầm).
///
/// Dùng cho luồng KHÔNG thể áp lại mã hoá (vd tách tệp ra nhiều tệp con).
/// Luồng ghi 1 tệp ra nên dùng [`open_for_write`] để giữ được lớp bảo vệ.
pub(crate) fn load_for_write(input: &Path) -> Result<Document, EngineError> {
    let doc = load(input)?;
    match protection(&doc) {
        Protection::Locked => Err(locked_msg()),
        Protection::OwnerOnly => Err(owner_only_msg()),
        Protection::None => Ok(doc),
    }
}

/// Hộ tống việc GHI bằng lopdf: nhớ lớp mã hoá của tệp nguồn để áp lại sau
/// khi lưu. Xem [`open_for_write`].
pub(crate) struct Writer {
    /// Bản sao tạm của tệp NGUỒN còn nguyên `/Encrypt`, dùng làm "khuôn" cho
    /// `qpdf --copy-encryption`. Phải là bản sao: nhiều lệnh cho phép
    /// `output == input`, lúc seal thì tệp gốc đã bị ghi đè mất mã hoá.
    donor: Option<PathBuf>,
}

impl Drop for Writer {
    fn drop(&mut self) {
        if let Some(d) = &self.donor {
            let _ = std::fs::remove_file(d);
        }
    }
}

impl Writer {
    /// Lưu `doc` ra `output` rồi áp lại lớp bảo vệ của tệp nguồn (nếu có).
    ///
    /// Áp lại thất bại → XOÁ `output` và báo lỗi: thà không có kết quả còn
    /// hơn để lại một bản đã tháo sạch mã hoá mà người dùng không biết.
    pub(crate) fn save(&self, doc: &mut Document, output: &Path) -> Result<(), EngineError> {
        sync_max_id(doc);
        doc.save(output).map_err(lerr("lopdf save"))?;
        let Some(donor) = &self.donor else { return Ok(()) };
        if let Err(e) = crate::qpdf::copy_encryption(donor, output) {
            let _ = std::fs::remove_file(output);
            return Err(EngineError::Pdfium(format!(
                "không áp lại được lớp bảo vệ (mã hoá) của tài liệu sau khi sửa nên đã huỷ tệp kết quả \
                 — nếu muốn bản không bảo vệ, hãy Bảo vệ ▸ Gỡ mật khẩu trước. Chi tiết: {e}"
            )));
        }
        Ok(())
    }
}

/// Mở tài liệu để GHI RA MỘT TỆP, giữ nguyên lớp bảo vệ của bản gốc.
///
/// * Tệp còn khoá (có mật khẩu mở tài liệu) → từ chối: lopdf chỉ đọc được bản
///   mã, mọi thứ ghi vào sẽ là rác.
/// * Tệp CHỈ có mật khẩu chủ → cho sửa, nhưng [`Writer::save`] sẽ chép lại
///   `/Encrypt` của bản gốc (qpdf `--copy-encryption`: đúng thuật toán, đúng
///   cờ quyền `/P`, đúng cả mật khẩu chủ) nên kết quả KHÔNG bị tháo bảo vệ.
/// * Tệp thường → như cũ.
pub(crate) fn open_for_write(input: &Path) -> Result<(Document, Writer), EngineError> {
    let doc = load(input)?;
    let doc = match protection(&doc) {
        Protection::None => return Ok((doc, Writer { donor: None })),
        Protection::OwnerOnly => doc,
        // AES-256 chỉ-mật-khẩu-chủ: lopdf không tự giải được, nhờ qpdf.
        Protection::Locked => unlock_owner_only(input).ok_or_else(locked_msg)?,
    };
    // Bản sao của tệp NGUỒN còn nguyên /Encrypt làm khuôn mã hoá lại.
    let donor = std::env::temp_dir().join(format!(
        "ff_encdonor_{}_{}.pdf",
        std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0)
    ));
    std::fs::copy(input, &donor)?;
    Ok((doc, Writer { donor: Some(donor) }))
}

pub(crate) fn save(doc: &mut Document, output: &Path) -> Result<(), EngineError> {
    sync_max_id(doc);
    doc.save(output).map_err(lerr("lopdf save"))?;
    Ok(())
}

/// lopdf ghi trailer `/Size = max_id + 1` nhưng KHÔNG tự hạ `max_id` khi
/// object bị xoá (`prune_objects`, `objects.remove`) → `/Size` lớn hơn số
/// object thật, `qpdf --check` báo "reported number of objects is not one plus
/// the highest object number". Gọi ngay trước MỌI lần ghi bằng lopdf.
///
/// Bỏ qua object lopdf không ghi ra (ObjStm/XRef/Linearized) — y như writer.
pub(crate) fn sync_max_id(doc: &mut Document) {
    let skipped = |o: &Object| {
        let ty = match o {
            Object::Dictionary(d) => d.get(b"Type").ok(),
            Object::Stream(s) => s.dict.get(b"Type").ok(),
            _ => None,
        };
        matches!(ty, Some(Object::Name(n))
            if n.as_slice() == b"ObjStm" || n.as_slice() == b"XRef" || n.as_slice() == b"Linearized")
    };
    let mut max = 0u32;
    for (&(id, _), o) in doc.objects.iter() {
        if id > max && !skipped(o) {
            max = id;
        }
    }
    doc.max_id = max;
}

/// Theo tham chiếu (nhiều tầng) tới object thật.
pub(crate) fn deref<'a>(doc: &'a Document, mut o: &'a Object) -> &'a Object {
    for _ in 0..16 {
        match o {
            Object::Reference(id) => match doc.get_object(*id) {
                Ok(t) => o = t,
                Err(_) => return &Object::Null,
            },
            _ => return o,
        }
    }
    o
}

pub(crate) fn dict_get<'a>(doc: &'a Document, d: &'a Dictionary, key: &[u8]) -> Option<&'a Object> {
    d.get(key).ok().map(|o| deref(doc, o)).filter(|o| !matches!(o, Object::Null))
}

pub(crate) fn dict_of<'a>(doc: &'a Document, d: &'a Dictionary, key: &[u8]) -> Option<&'a Dictionary> {
    match dict_get(doc, d, key)? {
        Object::Dictionary(x) => Some(x),
        Object::Stream(s) => Some(&s.dict),
        _ => None,
    }
}

pub(crate) fn name_of(doc: &Document, d: &Dictionary, key: &[u8]) -> Option<String> {
    match dict_get(doc, d, key)? {
        Object::Name(n) => Some(String::from_utf8_lossy(n).into_owned()),
        _ => None,
    }
}

pub(crate) fn obj_dict<'a>(o: &'a Object) -> Option<&'a Dictionary> {
    match o {
        Object::Dictionary(d) => Some(d),
        Object::Stream(s) => Some(&s.dict),
        _ => None,
    }
}

pub(crate) fn obj_dict_mut(o: &mut Object) -> Option<&mut Dictionary> {
    match o {
        Object::Dictionary(d) => Some(d),
        Object::Stream(s) => Some(&mut s.dict),
        _ => None,
    }
}

/// Giải mã text string PDF: UTF-16BE (BOM FE FF), UTF-8 (BOM EF BB BF) hoặc
/// PDFDocEncoding (≈ Latin-1 cho phần in được).
pub(crate) fn decode_text(bytes: &[u8]) -> String {
    if bytes.len() >= 2 && bytes[0] == 0xFE && bytes[1] == 0xFF {
        let u: Vec<u16> = bytes[2..]
            .chunks(2)
            .map(|c| u16::from_be_bytes([c[0], *c.get(1).unwrap_or(&0)]))
            .collect();
        String::from_utf16_lossy(&u)
    } else if bytes.len() >= 3 && bytes[..3] == [0xEF, 0xBB, 0xBF] {
        String::from_utf8_lossy(&bytes[3..]).into_owned()
    } else {
        bytes.iter().map(|&b| pdfdoc_char(b)).collect()
    }
}

/// PDFDocEncoding: khác Latin-1 ở dải 0x80–0x9F (dấu câu kiểu chữ).
fn pdfdoc_char(b: u8) -> char {
    const HI: [char; 32] = [
        '•', '†', '‡', '…', '—', '–', 'ƒ', '⁄', '‹', '›', '−', '‰', '„', '“', '”', '‘', '’', '‚', '™', 'ﬁ',
        'ﬂ', 'Ł', 'Œ', 'Š', 'Ÿ', 'Ž', 'ı', 'ł', 'œ', 'š', 'ž', '\u{FFFD}',
    ];
    if (0x80..=0x9F).contains(&b) {
        HI[(b - 0x80) as usize]
    } else if b == 0xA0 {
        '€'
    } else {
        b as char
    }
}

pub(crate) fn text_of(doc: &Document, o: &Object) -> Option<String> {
    match deref(doc, o) {
        Object::String(b, _) => Some(decode_text(b)),
        Object::Name(n) => Some(String::from_utf8_lossy(n).into_owned()),
        _ => None,
    }
}

pub(crate) fn dict_text(doc: &Document, d: &Dictionary, key: &[u8]) -> Option<String> {
    d.get(key).ok().and_then(|o| text_of(doc, o))
}

/// Mã hoá text string: ASCII → literal; còn lại UTF-16BE có BOM (hex).
pub(crate) fn text_obj(s: &str) -> Object {
    if s.is_ascii() {
        Object::String(s.as_bytes().to_vec(), StringFormat::Literal)
    } else {
        let mut b = vec![0xFE, 0xFF];
        for u in s.encode_utf16() {
            b.extend_from_slice(&u.to_be_bytes());
        }
        Object::String(b, StringFormat::Hexadecimal)
    }
}

/// Nội dung đã giải nén của stream (lỗi giải nén → bytes thô).
pub(crate) fn stream_data(s: &lopdf::Stream) -> Vec<u8> {
    if s.dict.get(b"Filter").is_ok() {
        s.decompressed_content().unwrap_or_else(|_| s.content.clone())
    } else {
        s.content.clone()
    }
}

/// ID catalog.
pub(crate) fn root_id(doc: &Document) -> Option<ObjectId> {
    doc.trailer.get(b"Root").ok().and_then(|o| o.as_reference().ok())
}

pub(crate) fn info_dict(doc: &Document) -> Option<&Dictionary> {
    let o = doc.trailer.get(b"Info").ok()?;
    obj_dict(deref(doc, o))
}

/// Ngày PDF "D:YYYYMMDDHHmmSSOHH'mm'" → ISO 8601 (thiếu phần nào bỏ qua).
pub(crate) fn pdf_date_to_iso(s: &str) -> Option<String> {
    let s = s.trim();
    let s = s.strip_prefix("D:").unwrap_or(s);
    let digits: String = s.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.len() < 4 {
        return None;
    }
    let part = |a: usize, b: usize, def: &str| digits.get(a..b).map(|x| x.to_string()).unwrap_or_else(|| def.into());
    let (y, mo, d, h, mi, se) = (part(0, 4, ""), part(4, 6, "01"), part(6, 8, "01"), part(8, 10, "00"), part(10, 12, "00"), part(12, 14, "00"));
    let rest = &s[digits.len()..];
    let tz = match rest.chars().next() {
        Some('Z') => "Z".to_string(),
        Some(c @ ('+' | '-')) => {
            let t: String = rest[1..].chars().filter(|c| c.is_ascii_digit()).collect();
            let hh = t.get(0..2).unwrap_or("00");
            let mm = t.get(2..4).unwrap_or("00");
            format!("{c}{hh}:{mm}")
        }
        _ => String::new(),
    };
    Some(format!("{y}-{mo}-{d}T{h}:{mi}:{se}{tz}"))
}

/// Thời điểm hiện tại dạng ngày PDF (UTC).
pub(crate) fn pdf_date_now() -> String {
    let (y, mo, d, h, mi, s) = civil_now();
    format!("D:{y:04}{mo:02}{d:02}{h:02}{mi:02}{s:02}Z")
}

/// Thời điểm hiện tại dạng ISO (XMP).
pub(crate) fn iso_now() -> String {
    let (y, mo, d, h, mi, s) = civil_now();
    format!("{y:04}-{mo:02}-{d:02}T{h:02}:{mi:02}:{s:02}Z")
}

pub(crate) fn system_time_to_pdf(t: std::time::SystemTime) -> String {
    let secs = t.duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    let (y, mo, d, h, mi, s) = civil_from_secs(secs);
    format!("D:{y:04}{mo:02}{d:02}{h:02}{mi:02}{s:02}Z")
}

fn civil_now() -> (i64, u32, u32, u32, u32, u32) {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    civil_from_secs(secs)
}

/// Giây Unix → (năm, tháng, ngày, giờ, phút, giây) UTC (thuật toán Howard Hinnant).
fn civil_from_secs(secs: i64) -> (i64, u32, u32, u32, u32, u32) {
    let days = secs.div_euclid(86_400);
    let tod = secs.rem_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = if m <= 2 { y + 1 } else { y };
    (y, m, d, (tod / 3600) as u32, ((tod % 3600) / 60) as u32, (tod % 60) as u32)
}

/// Làm phẳng name tree (/Names + /Kids) thành danh sách (key bytes, value).
pub(crate) fn name_tree_entries(doc: &Document, node: &Dictionary) -> Vec<(Vec<u8>, Object)> {
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    walk_name_tree(doc, node, &mut out, &mut seen, 0);
    out
}

fn walk_name_tree(
    doc: &Document,
    node: &Dictionary,
    out: &mut Vec<(Vec<u8>, Object)>,
    seen: &mut BTreeSet<ObjectId>,
    depth: u32,
) {
    if depth > 32 {
        return;
    }
    if let Some(Object::Array(names)) = dict_get(doc, node, b"Names") {
        let mut it = names.iter();
        while let (Some(k), Some(v)) = (it.next(), it.next()) {
            if let Object::String(kb, _) = deref(doc, k) {
                out.push((kb.clone(), v.clone()));
            }
        }
    }
    if let Some(Object::Array(kids)) = dict_get(doc, node, b"Kids") {
        for k in kids {
            if let Object::Reference(id) = k {
                if !seen.insert(*id) {
                    continue;
                }
            }
            if let Some(d) = obj_dict(deref(doc, k)) {
                walk_name_tree(doc, d, out, seen, depth + 1);
            }
        }
    }
}

/// Mọi page object id theo thứ tự trang.
pub(crate) fn page_ids(doc: &Document) -> Vec<ObjectId> {
    doc.get_pages().values().copied().collect()
}

/// Mảng /Annots của trang (đã deref), kèm ID từng annot (nếu là tham chiếu).
pub(crate) fn page_annots(doc: &Document, page_id: ObjectId) -> Vec<(Option<ObjectId>, Dictionary)> {
    let Ok(page) = doc.get_dictionary(page_id) else { return Vec::new() };
    let Some(Object::Array(arr)) = dict_get(doc, page, b"Annots") else { return Vec::new() };
    arr.iter()
        .filter_map(|o| {
            let id = o.as_reference().ok();
            obj_dict(deref(doc, o)).map(|d| (id, d.clone()))
        })
        .collect()
}

/// Rect của annot [l,b,r,t] (chuẩn hoá thứ tự).
pub(crate) fn rect_of(doc: &Document, d: &Dictionary, key: &[u8]) -> Option<[f32; 4]> {
    let Some(Object::Array(a)) = dict_get(doc, d, key) else { return None };
    if a.len() < 4 {
        return None;
    }
    let v: Vec<f32> = a.iter().take(4).filter_map(|o| num(deref(doc, o))).collect();
    if v.len() < 4 {
        return None;
    }
    Some([v[0].min(v[2]), v[1].min(v[3]), v[0].max(v[2]), v[1].max(v[3])])
}

pub(crate) fn num(o: &Object) -> Option<f32> {
    match o {
        Object::Integer(i) => Some(*i as f32),
        Object::Real(r) => Some(*r),
        _ => None,
    }
}

/// Hàm ghi đè /Annots của trang bằng danh sách mới (mảng trực tiếp).
pub(crate) fn set_page_annots(doc: &mut Document, page_id: ObjectId, annots: Vec<Object>) {
    if let Ok(page) = doc.get_dictionary_mut(page_id) {
        if annots.is_empty() {
            page.remove(b"Annots");
        } else {
            page.set("Annots", Object::Array(annots));
        }
    }
}

/// Mảng /Annots thô (chưa deref) của trang.
pub(crate) fn page_annots_raw(doc: &Document, page_id: ObjectId) -> Vec<Object> {
    let Ok(page) = doc.get_dictionary(page_id) else { return Vec::new() };
    match dict_get(doc, page, b"Annots") {
        Some(Object::Array(a)) => a.clone(),
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod cache_tests {
    use super::*;
    use std::sync::atomic::Ordering;

    fn write_pdf(path: &Path, title: &str) {
        use lopdf::dictionary;
        let mut doc = Document::with_version("1.5");
        let pages_id = doc.new_object_id();
        let page_id = doc.add_object(dictionary! {
            "Type" => "Page", "Parent" => pages_id,
            "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
        });
        doc.objects.insert(
            pages_id,
            Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => vec![page_id.into()], "Count" => 1 }),
        );
        let cat = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
        let info = doc.add_object(dictionary! { "Title" => Object::string_literal(title) });
        doc.trailer.set("Root", cat);
        doc.trailer.set("Info", info);
        doc.save(path).unwrap();
    }

    fn title(doc: &Document) -> String {
        info_dict(doc).and_then(|d| dict_text(doc, d, b"Title")).unwrap_or_default()
    }

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ff_pdfobj_cache_{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        d.join(name)
    }

    /// Đọc lặp lại cùng tệp chỉ phân tích 1 lần; ghi đè → phân tích lại và ra
    /// nội dung MỚI.
    #[test]
    fn hits_then_reparses_after_overwrite() {
        cache_clear();
        let p = scratch("hit.pdf");
        write_pdf(&p, "ONE");
        let n0 = PARSES.load(Ordering::Relaxed);
        assert_eq!(title(&load(&p).unwrap()), "ONE");
        assert_eq!(PARSES.load(Ordering::Relaxed) - n0, 1, "lần đầu phải phân tích");
        for _ in 0..4 {
            assert_eq!(title(&load(&p).unwrap()), "ONE");
        }
        assert_eq!(PARSES.load(Ordering::Relaxed) - n0, 1, "các lần sau phải lấy từ đệm");

        write_pdf(&p, "TWO");
        assert_eq!(title(&load(&p).unwrap()), "TWO");
        assert_eq!(PARSES.load(Ordering::Relaxed) - n0, 2, "tệp đã đổi phải phân tích lại");
    }

    /// Sửa bản lấy ra từ đệm KHÔNG được làm bẩn bản gốc trong đệm.
    #[test]
    fn copy_is_independent() {
        cache_clear();
        let p = scratch("indep.pdf");
        write_pdf(&p, "ORIG");
        let mut a = load(&p).unwrap();
        let info_id = a.trailer.get(b"Info").unwrap().as_reference().unwrap();
        if let Ok(Object::Dictionary(d)) = a.get_object_mut(info_id) {
            d.set("Title", Object::string_literal("HACKED"));
        }
        assert_eq!(title(&a), "HACKED");
        assert_eq!(title(&load(&p).unwrap()), "ORIG", "bản trong đệm bị sửa lây");
    }

    /// 8 luồng mở CÙNG tệp cùng lúc → chỉ 1 lần phân tích.
    #[test]
    fn concurrent_opens_parse_once() {
        cache_clear();
        let p = scratch("flight.pdf");
        write_pdf(&p, "SHARED");
        let n0 = PARSES.load(Ordering::Relaxed);
        let hs: Vec<_> = (0..8)
            .map(|_| {
                let p = p.clone();
                std::thread::spawn(move || title(&load(&p).unwrap()))
            })
            .collect();
        for h in hs {
            assert_eq!(h.join().unwrap(), "SHARED");
        }
        assert_eq!(PARSES.load(Ordering::Relaxed) - n0, 1, "nhiều luồng cùng mở phải chỉ phân tích 1 lần");
    }

    /// Bảng khoá một-chuyến-bay không phình theo số tệp đã mở.
    #[test]
    fn inflight_table_stays_small() {
        let dir = scratch("many");
        std::fs::create_dir_all(&dir).unwrap();
        for i in 0..40 {
            let p = dir.join(format!("f{i}.pdf"));
            write_pdf(&p, &format!("T{i}"));
            let _ = load(&p).unwrap();
        }
        let n = INFLIGHT.lock().unwrap().len();
        assert!(n <= 2, "bảng một-chuyến-bay phình: {n} mục");
        let c = DOC_CACHE.lock().unwrap().len();
        assert!(c <= CACHE_SLOTS, "đệm vượt số ô cho phép: {c}");
    }

    #[test]
    fn fingerprint_differs_on_small_change() {
        let a = b"hello world, this is a pdf-ish buffer 0123456789";
        let mut b = a.to_vec();
        b[7] = b'W';
        assert_ne!(fingerprint(a), fingerprint(&b));
        assert_ne!(fingerprint(a), fingerprint(&a[..a.len() - 1]));
        assert_eq!(fingerprint(a), fingerprint(&a.to_vec()));
    }
}
