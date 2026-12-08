//! Khớp & kiểm tra font cho chỉnh sửa text (Phase 4 iteration 2).
//!
//! Mục tiêu chuẩn Foxit: sửa text KHÔNG được đổi font. Chiến lược 3 tầng
//! (dùng ở `edit.rs`):
//! 1. Giữ nguyên font gốc của object nếu font mã hoá được text mới
//!    (`FPDFText_SetText` dùng charmap của font hiện tại) — kiểm bằng
//!    charset-subset hoặc cmap của font bytes (`coverage_ok`).
//! 2. Nếu font gốc thiếu glyph (subset) → tìm font HỆ THỐNG CÙNG HỌ
//!    (`find_family_font_bytes`) đúng đậm/nghiêng — trông gần như y hệt.
//! 3. Bất đắc dĩ mới rơi về font mặc định (`annot::find_font_bytes`).

/// Chuẩn hoá tên family để so khớp: chữ thường, chỉ giữ chữ+số.
pub(crate) fn normalize_key(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// Tách tên font PDF (PostScript name) thành (family sạch, đậm?, nghiêng?).
/// Ví dụ: "ABCDEF+TimesNewRomanPS-BoldItalicMT" → ("TimesNewRoman", true, true).
pub(crate) fn clean_font_name(raw: &str) -> (String, bool, bool) {
    let mut name = raw.trim();
    // Bỏ prefix subset "ABCDEF+".
    let bytes = name.as_bytes();
    if bytes.len() > 7 && bytes[6] == b'+' && bytes[..6].iter().all(|b| b.is_ascii_uppercase()) {
        name = &name[7..];
    }
    let lower = name.to_ascii_lowercase();
    let bold = ["bold", "black", "heavy", "semibold", "demibold"]
        .iter()
        .any(|k| lower.contains(k));
    let italic = lower.contains("italic") || lower.contains("oblique");

    // Family = phần trước dấu '-' hoặc ',' đầu tiên (quy ước PostScript).
    let mut family = name.split(['-', ',']).next().unwrap_or(name).to_string();
    // Bỏ từ khoá kiểu dính liền cuối family ("ArialBold", "CalibriItalic"...).
    let lower_fam = family.to_ascii_lowercase();
    for suffix in ["bolditalic", "boldoblique", "bold", "italic", "oblique", "regular"] {
        if lower_fam.ends_with(suffix) && lower_fam.len() > suffix.len() {
            family.truncate(family.len() - suffix.len());
            break;
        }
    }
    // Bỏ hậu tố PostScript vô nghĩa với người dùng.
    for suffix in ["PSMT", "PS", "MT"] {
        if family.ends_with(suffix) && family.len() > suffix.len() {
            family.truncate(family.len() - suffix.len());
        }
    }
    (family.trim().to_string(), bold, italic)
}

/// Đọc đậm/nghiêng TRỰC TIẾP từ bytes font sfnt/TTC, không qua ttf-parser:
/// ưu tiên OS/2 (usWeightClass ≥600, fsSelection bit BOLD/ITALIC), fallback
/// `head.macStyle` (bit0 bold, bit1 italic). Lý do: LibreOffice subset font
/// khi xuất PDF thường VỨT bảng OS/2 (ttf-parser weight() trả 400 mặc định)
/// nhưng `head` là bảng bắt buộc luôn còn — macStyle vẫn khai đúng kiểu chữ.
pub(crate) fn style_from_font_bytes(bytes: &[u8]) -> (bool, bool) {
    fn u16_at(b: &[u8], o: usize) -> Option<u16> {
        Some(u16::from_be_bytes([*b.get(o)?, *b.get(o + 1)?]))
    }
    fn u32_at(b: &[u8], o: usize) -> Option<u32> {
        Some(u32::from_be_bytes([*b.get(o)?, *b.get(o + 1)?, *b.get(o + 2)?, *b.get(o + 3)?]))
    }
    // TTC: nhảy tới face đầu tiên; sfnt thường: bảng directory ở offset 0.
    let base = if bytes.get(0..4) == Some(b"ttcf") {
        match u32_at(bytes, 12) {
            Some(v) => v as usize,
            None => return (false, false),
        }
    } else {
        0
    };
    let num = match u16_at(bytes, base + 4) {
        Some(n) => n as usize,
        None => return (false, false),
    };
    let (mut bold, mut italic) = (false, false);
    for i in 0..num.min(64) {
        let e = base + 12 + i * 16;
        let tag = match bytes.get(e..e + 4) {
            Some(t) => t,
            None => break,
        };
        let off = match u32_at(bytes, e + 8) {
            Some(v) => v as usize,
            None => break,
        };
        if tag == b"OS/2" {
            if let Some(w) = u16_at(bytes, off + 4) {
                bold |= (600..=1000).contains(&w);
            }
            if let Some(fs) = u16_at(bytes, off + 62) {
                bold |= fs & 0x20 != 0;
                italic |= fs & 0x01 != 0;
            }
        } else if tag == b"head" {
            if let Some(mac) = u16_at(bytes, off + 44) {
                bold |= mac & 0x01 != 0;
                italic |= mac & 0x02 != 0;
            }
        }
    }
    (bold, italic)
}

/// Font bytes (TTF/OTF/TTC) có glyph cho MỌI ký tự của `text` không?
/// Parse hỏng (Type1 thuần...) → false (caller sẽ thử đường khác).
pub(crate) fn coverage_ok(font_bytes: &[u8], text: &str) -> bool {
    let n = ttf_parser::fonts_in_collection(font_bytes).unwrap_or(1).max(1);
    'face: for i in 0..n {
        let face = match ttf_parser::Face::parse(font_bytes, i) {
            Ok(f) => f,
            Err(_) => continue,
        };
        for ch in text.chars() {
            if ch.is_control() {
                continue;
            }
            if face.glyph_index(ch).is_none() {
                continue 'face;
            }
        }
        return true;
    }
    false
}

/// Tên font "bản sao" của TeX/URW/Ghostscript → family base-14 tương đương.
///
/// Bài LaTeX (CMR12, NimbusRomNo9L, SFRM1000…) và tài liệu Ghostscript dùng
/// những tên không tồn tại trên bất kỳ hệ điều hành nào. Không nhận ra thì
/// mọi lần phải thay font, chữ SERIF của bài báo bị thay bằng font SANS mặc
/// định — khác hẳn phần chữ xung quanh.
fn clone_alias(key: &str) -> Option<&'static str> {
    const SANS: &[&str] = &["nimbussanl", "nimbussans", "texgyreheros", "lmsans", "cmss", "phvr"];
    const MONO: &[&str] =
        &["nimbusmonl", "nimbusmono", "texgyrecursor", "lmmono", "cmtt", "sftt", "cmvtt", "pcrr"];
    const SERIF: &[&str] = &[
        "nimbusroman", "nimbusromno9l", "texgyretermes", "texgyrepagella", "lmroman",
        "latinmodernroman", "centuryschl", "urwpalladiol", "urwbookmanl", "bitstreamcharter",
        "charter", "ptmr", "cmr", "cmbx", "cmti", "cmsl", "cmcsc", "cmmi", "cmbxti", "cmdunh",
        "sfrm", "sfbx", "sfti", "stixgeneral", "libertinusserif", "linlibertine", "minionpro",
    ];
    // Mono/sans xét TRƯỚC: "cmtt"/"cmss" cũng bắt đầu bằng "cm" như serif.
    for (list, fam) in [(MONO, "couriernew"), (SANS, "arial"), (SERIF, "timesnewroman")] {
        if list.iter().any(|p| key.starts_with(p)) {
            return Some(fam);
        }
    }
    None
}

/// Face ĐẦU TIÊN trong `font_bytes` (TTF/OTF/TTC) phủ hết glyph của `text`.
/// None = không face nào phủ đủ (hoặc parse hỏng).
pub(crate) fn covering_face(font_bytes: &[u8], text: &str) -> Option<u32> {
    let n = ttf_parser::fonts_in_collection(font_bytes).unwrap_or(1).max(1);
    'face: for i in 0..n {
        let Ok(face) = ttf_parser::Face::parse(font_bytes, i) else { continue };
        for ch in text.chars() {
            if ch.is_control() {
                continue;
            }
            if face.glyph_index(ch).is_none() {
                continue 'face;
            }
        }
        return Some(i);
    }
    None
}

/// Font ĐỌC ĐƯỢC nhưng THIẾU glyph cho `text`? Khác `!coverage_ok`: font
/// không parse nổi (Type1 trần, định dạng lạ) trả `false` — không có cơ sở
/// để loại nó, caller cứ dùng như trước.
pub(crate) fn lacks_glyphs(font_bytes: &[u8], text: &str) -> bool {
    let parsable = ttf_parser::fonts_in_collection(font_bytes).is_some()
        || ttf_parser::Face::parse(font_bytes, 0).is_ok();
    parsable && !coverage_ok(font_bytes, text)
}

/// Tách 1 face của TTC (`ttcf`) thành font sfnt ĐỘC LẬP.
///
/// Font CJK của Windows (msgothic.ttc, msyh.ttc…) là TTC; nhúng NGUYÊN khối
/// TTC vào /FontFile2 là sai chuẩn (viewer khác không đọc được), nên phải
/// dựng lại bảng directory chỉ với các bảng của face cần dùng. Không phải
/// TTC (hoặc hỏng) → None, caller dùng nguyên bytes.
pub(crate) fn ttc_face_to_sfnt(bytes: &[u8], index: u32) -> Option<Vec<u8>> {
    if bytes.get(0..4)? != b"ttcf" {
        return None;
    }
    let u16_at = |o: usize| -> Option<u16> { Some(u16::from_be_bytes(bytes.get(o..o + 2)?.try_into().ok()?)) };
    let u32_at = |o: usize| -> Option<u32> { Some(u32::from_be_bytes(bytes.get(o..o + 4)?.try_into().ok()?)) };
    let num_fonts = u32_at(8)?;
    if index >= num_fonts {
        return None;
    }
    let dir = u32_at(12 + index as usize * 4)? as usize;
    let num_tables = u16_at(dir + 4)? as usize;
    if num_tables == 0 || num_tables > 512 {
        return None;
    }
    // (tag, checksum, dữ liệu) của từng bảng — offset trong TTC là tuyệt đối.
    let mut tables: Vec<([u8; 4], u32, &[u8])> = Vec::with_capacity(num_tables);
    for i in 0..num_tables {
        let e = dir + 12 + i * 16;
        let tag: [u8; 4] = bytes.get(e..e + 4)?.try_into().ok()?;
        let checksum = u32_at(e + 4)?;
        let off = u32_at(e + 8)? as usize;
        let len = u32_at(e + 12)? as usize;
        tables.push((tag, checksum, bytes.get(off..off + len)?));
    }
    tables.sort_by_key(|t| t.0);
    let mut out = Vec::with_capacity(12 + num_tables * 16 + tables.iter().map(|t| t.2.len() + 3).sum::<usize>());
    out.extend_from_slice(&u32_at(dir)?.to_be_bytes()); // sfntVersion của face
    out.extend_from_slice(&(num_tables as u16).to_be_bytes());
    // searchRange / entrySelector / rangeShift theo công thức sfnt.
    let mut sel = 0u16;
    while (1usize << (sel + 1)) <= num_tables {
        sel += 1;
    }
    let search = (1u16 << sel) * 16;
    out.extend_from_slice(&search.to_be_bytes());
    out.extend_from_slice(&sel.to_be_bytes());
    out.extend_from_slice(&((num_tables as u16) * 16 - search).to_be_bytes());
    // Dữ liệu bảng nối ngay sau header (12) + directory (16 byte × số bảng).
    let offset = 12 + num_tables * 16;
    let mut data = Vec::new();
    for (tag, checksum, body) in &tables {
        out.extend_from_slice(tag);
        out.extend_from_slice(&checksum.to_be_bytes());
        out.extend_from_slice(&((offset + data.len()) as u32).to_be_bytes());
        out.extend_from_slice(&(body.len() as u32).to_be_bytes());
        data.extend_from_slice(body);
        while data.len() % 4 != 0 {
            data.push(0);
        }
    }
    out.extend_from_slice(&data);
    Some(out)
}

/// Tìm font HỆ THỐNG cùng family (đúng đậm/nghiêng) — trả về bytes TTF.
/// Family so khớp mềm theo `normalize_key` (chứa nhau, tối thiểu 4 ký tự).
pub(crate) fn find_family_font_bytes(family: &str, bold: bool, italic: bool) -> Option<Vec<u8>> {
    let mut key = normalize_key(family);
    if key.is_empty() {
        return None;
    }
    // Alias các tên chuẩn PDF (base-14) → family hệ thống tương đương.
    // So theo TIỀN TỐ: file thật hay dùng tên mở rộng ("HelveticaNeueLTStd",
    // "TimesTen") mà không máy nào có font trùng tên.
    if key.starts_with("helvetica") {
        key = "arial".into();
    } else if key.starts_with("timesroman") || key == "times" {
        key = "timesnewroman".into();
    } else if key.starts_with("courier") && key != "couriernew" {
        key = "couriernew".into();
    } else if let Some(k) = clone_alias(&key) {
        key = k.into();
    }
    let style_idx = match (bold, italic) {
        (false, false) => 0,
        (true, false) => 1,
        (false, true) => 2,
        (true, true) => 3,
    };

    #[cfg(windows)]
    {
        // (key, [regular, bold, italic, bold-italic]) trong C:\Windows\Fonts.
        const TABLE: &[(&str, [&str; 4])] = &[
            ("timesnewroman", ["times.ttf", "timesbd.ttf", "timesi.ttf", "timesbi.ttf"]),
            ("arial", ["arial.ttf", "arialbd.ttf", "ariali.ttf", "arialbi.ttf"]),
            ("calibri", ["calibri.ttf", "calibrib.ttf", "calibrii.ttf", "calibriz.ttf"]),
            ("cambria", ["cambria.ttc", "cambriab.ttf", "cambriai.ttf", "cambriaz.ttf"]),
            ("candara", ["candara.ttf", "candarab.ttf", "candarai.ttf", "candaraz.ttf"]),
            ("georgia", ["georgia.ttf", "georgiab.ttf", "georgiai.ttf", "georgiaz.ttf"]),
            ("verdana", ["verdana.ttf", "verdanab.ttf", "verdanai.ttf", "verdanaz.ttf"]),
            ("tahoma", ["tahoma.ttf", "tahomabd.ttf", "tahoma.ttf", "tahomabd.ttf"]),
            ("trebuchetms", ["trebuc.ttf", "trebucbd.ttf", "trebucit.ttf", "trebucbi.ttf"]),
            ("couriernew", ["cour.ttf", "courbd.ttf", "couri.ttf", "courbi.ttf"]),
            ("segoeui", ["segoeui.ttf", "segoeuib.ttf", "segoeuii.ttf", "segoeuiz.ttf"]),
            ("consolas", ["consola.ttf", "consolab.ttf", "consolai.ttf", "consolaz.ttf"]),
            ("comicsansms", ["comic.ttf", "comicbd.ttf", "comici.ttf", "comicz.ttf"]),
            ("impact", ["impact.ttf", "impact.ttf", "impact.ttf", "impact.ttf"]),
            ("garamond", ["gara.ttf", "garabd.ttf", "garait.ttf", "garabd.ttf"]),
            ("palatinolinotype", ["pala.ttf", "palab.ttf", "palai.ttf", "palabi.ttf"]),
        ];
        for (k, files) in TABLE {
            if keys_match(&key, k) {
                if let Ok(bytes) = std::fs::read(format!(r"C:\Windows\Fonts\{}", files[style_idx])) {
                    return Some(bytes);
                }
            }
        }
        None
    }

    #[cfg(target_os = "macos")]
    {
        const TABLE: &[(&str, &str)] = &[
            ("timesnewroman", "Times New Roman"),
            ("arial", "Arial"),
            ("georgia", "Georgia"),
            ("verdana", "Verdana"),
            ("tahoma", "Tahoma"),
            ("trebuchetms", "Trebuchet MS"),
            ("couriernew", "Courier New"),
            ("comicsansms", "Comic Sans MS"),
            ("impact", "Impact"),
        ];
        let style = ["", " Bold", " Italic", " Bold Italic"][style_idx];
        for (k, display) in TABLE {
            if keys_match(&key, k) {
                for dir in ["/System/Library/Fonts/Supplemental", "/Library/Fonts"] {
                    if let Ok(bytes) = std::fs::read(format!("{dir}/{display}{style}.ttf")) {
                        return Some(bytes);
                    }
                }
            }
        }
        None
    }

    #[cfg(not(any(windows, target_os = "macos")))]
    {
        // 1) Liberation: tương thích metric với Arial/Times/Courier — ưu tiên.
        let lib = match key.as_str() {
            "arial" => Some("LiberationSans"),
            "timesnewroman" => Some("LiberationSerif"),
            "couriernew" => Some("LiberationMono"),
            _ => None,
        };
        if let Some(base) = lib {
            let style = ["Regular", "Bold", "Italic", "BoldItalic"][style_idx];
            for dir in [
                "/usr/share/fonts/truetype/liberation",
                "/usr/share/fonts/liberation",
                "/usr/share/fonts/TTF",
            ] {
                if let Ok(bytes) = std::fs::read(format!("{dir}/{base}-{style}.ttf")) {
                    return Some(bytes);
                }
            }
        }
        // 2) fontconfig: fc-match trả family+file; chỉ nhận khi family khớp thật
        //    (fc-match luôn trả "gần nhất" kể cả khi không có font đó).
        let style = ["Regular", "Bold", "Italic", "Bold Italic"][style_idx];
        let pattern = format!("{family}:style={style}");
        if let Ok(out) = std::process::Command::new("fc-match")
            .args(["-f", "%{family}\t%{file}", &pattern])
            .output()
        {
            if out.status.success() {
                let s = String::from_utf8_lossy(&out.stdout);
                if let Some((fam, file)) = s.trim().split_once('\t') {
                    if keys_match(&key, &normalize_key(fam)) {
                        if let Ok(bytes) = std::fs::read(file) {
                            return Some(bytes);
                        }
                    }
                }
            }
        }
        None
    }
}

/// Bẻ dòng kiểu Word cho reflow đoạn (Phase 4 iteration 3): greedy theo TỪ,
/// tôn trọng `\n` là ngắt dòng cứng; từ đơn dài hơn bề rộng thì cắt theo ký
/// tự. `measure(c)` trả bề rộng 1 ký tự theo pt (đã nhân cỡ chữ). Dòng rỗng
/// (từ `\n\n`) được GIỮ trong kết quả để caller giữ nhịp baseline.
pub(crate) fn wrap_lines(text: &str, max_width: f32, measure: &dyn Fn(char) -> f32) -> Vec<String> {
    // TUYẾN TÍNH theo độ dài văn bản. Bản cũ đo lại TOÀN BỘ dòng hiện tại cho từng
    // từ (và cả mảnh khi cắt từ dài) → O(n × độ dài dòng); với font Unicode nhúng
    // mỗi lần đo là một lần tra cmap nên 45k ký tự mất ~45 s (debug). Nay:
    //  1. nhớ bề rộng từng ký tự đã đo (`measure` thuần theo ký tự) — chỉ gọi
    //     `measure` một lần cho mỗi ký tự KHÁC NHAU;
    //  2. giữ bề rộng dòng đang dựng (`line_w`) cộng dồn, không đo lại.
    // `line_w` cộng theo ĐÚNG thứ tự ký tự như `sum()` trên cả dòng nên kết quả
    // so sánh với `limit` y hệt bản cũ (không lệch dấu phẩy động → không đổi chỗ ngắt).
    let cache: std::cell::RefCell<std::collections::HashMap<char, f32>> = Default::default();
    let m = |c: char| -> f32 { *cache.borrow_mut().entry(c).or_insert_with(|| measure(c)) };
    let width_of = |s: &str| s.chars().map(m).sum::<f32>();
    // Nới 2% để tránh bẻ sớm vì sai số đo (không kerning).
    let limit = max_width.max(1.0) * 1.02;
    let mut out = Vec::new();
    for para in text.split('\n') {
        let words: Vec<&str> = para.split_whitespace().collect();
        if words.is_empty() {
            out.push(String::new());
            continue;
        }
        let mut line = String::new();
        let mut line_w = 0.0f32; // == width_of(&line)
        for word in words {
            let ww = width_of(word);
            let candidate_extra = if line.is_empty() { ww } else { m(' ') + ww };
            if !line.is_empty() && line_w + candidate_extra > limit {
                out.push(std::mem::take(&mut line));
                line_w = 0.0;
            }
            if line.is_empty() && ww > limit {
                // Từ đơn quá dài: cắt theo ký tự.
                let mut piece = String::new();
                let mut piece_w = 0.0f32;
                for ch in word.chars() {
                    let cw = m(ch);
                    if !piece.is_empty() && piece_w + cw > limit {
                        out.push(std::mem::take(&mut piece));
                        piece_w = 0.0;
                    }
                    piece.push(ch);
                    piece_w += cw;
                }
                line = piece;
                line_w = piece_w;
            } else {
                if !line.is_empty() {
                    line.push(' ');
                    line_w += m(' ');
                }
                line.push_str(word);
                for ch in word.chars() {
                    line_w += m(ch);
                }
            }
        }
        if !line.is_empty() {
            out.push(line);
        }
    }
    out
}

/// Bề rộng 1 ký tự (pt) theo hmtx của font tại cỡ `size_pt`. Glyph thiếu hoặc
/// không đo được → xấp xỉ 0.5em (đủ tốt cho bẻ dòng, không dùng để vẽ).
pub(crate) fn char_advance(face: &ttf_parser::Face<'_>, ch: char, size_pt: f32) -> f32 {
    let upem = face.units_per_em() as f32;
    face.glyph_index(ch)
        .and_then(|g| face.glyph_hor_advance(g))
        .map(|adv| adv as f32 / upem * size_pt)
        .unwrap_or(size_pt * 0.5)
}

/// So khớp mềm 2 key đã chuẩn hoá: bằng nhau, hoặc chứa nhau (đủ dài để tránh nhiễu).
fn keys_match(a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }
    let (short, long) = if a.len() <= b.len() { (a, b) } else { (b, a) };
    short.len() >= 4 && long.contains(short)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_subset_postscript_name() {
        let (fam, bold, italic) = clean_font_name("ABCDEF+TimesNewRomanPS-BoldItalicMT");
        assert_eq!(fam, "TimesNewRoman");
        assert!(bold);
        assert!(italic);
    }

    #[test]
    fn clean_simple_names() {
        assert_eq!(clean_font_name("Helvetica"), ("Helvetica".into(), false, false));
        assert_eq!(clean_font_name("Arial-Bold"), ("Arial".into(), true, false));
        assert_eq!(clean_font_name("CalibriItalic"), ("Calibri".into(), false, true));
    }

    // sfnt tối thiểu: header + 1 entry bảng + payload bảng tại offset 28.
    fn sfnt_one_table(tag: &[u8; 4], table: &[u8]) -> Vec<u8> {
        let mut f = vec![0u8; 28 + table.len()];
        f[0..4].copy_from_slice(&0x00010000u32.to_be_bytes());
        f[4..6].copy_from_slice(&1u16.to_be_bytes());
        f[12..16].copy_from_slice(tag);
        f[20..24].copy_from_slice(&28u32.to_be_bytes());
        f[24..28].copy_from_slice(&(table.len() as u32).to_be_bytes());
        f[28..].copy_from_slice(table);
        f
    }

    #[test]
    fn style_from_bytes_macstyle_when_os2_stripped() {
        // Như font LibreOffice subset: KHÔNG có OS/2, chỉ còn head.
        let mut head = [0u8; 54];
        head[44..46].copy_from_slice(&0x0003u16.to_be_bytes()); // Bold|Italic
        assert_eq!(style_from_font_bytes(&sfnt_one_table(b"head", &head)), (true, true));
        head[44..46].copy_from_slice(&0x0000u16.to_be_bytes());
        assert_eq!(style_from_font_bytes(&sfnt_one_table(b"head", &head)), (false, false));
    }

    #[test]
    fn style_from_bytes_os2_weight() {
        let mut os2 = [0u8; 96];
        os2[4..6].copy_from_slice(&700u16.to_be_bytes()); // usWeightClass
        assert_eq!(style_from_font_bytes(&sfnt_one_table(b"OS/2", &os2)), (true, false));
        os2[4..6].copy_from_slice(&400u16.to_be_bytes());
        os2[62..64].copy_from_slice(&0x0001u16.to_be_bytes()); // fsSelection ITALIC
        assert_eq!(style_from_font_bytes(&sfnt_one_table(b"OS/2", &os2)), (false, true));
    }

    // Tên font clone của TeX/URW phải quy về base-14 ĐÚNG KIỂU: bài LaTeX
    // (serif) không được thay bằng font sans mặc định.
    #[test]
    fn tex_and_urw_clone_names_map_to_right_family() {
        assert_eq!(clone_alias("nimbusromno9l"), Some("timesnewroman"));
        assert_eq!(clone_alias("cmr12"), Some("timesnewroman"));
        assert_eq!(clone_alias("sfrm1000"), Some("timesnewroman"));
        assert_eq!(clone_alias("cmtt10"), Some("couriernew"));
        assert_eq!(clone_alias("cmss10"), Some("arial"));
        assert_eq!(clone_alias("nimbussanl"), Some("arial"));
        assert_eq!(clone_alias("arial"), None);
    }

    // TTC (font CJK của Windows) phải tách được thành sfnt ĐỘC LẬP: nhúng
    // nguyên khối 'ttcf' vào /FontFile2 là sai chuẩn PDF.
    #[test]
    fn ttc_face_extracted_as_standalone_sfnt() {
        let mut head = [0u8; 54];
        head[44..46].copy_from_slice(&0x0001u16.to_be_bytes());
        let face = sfnt_one_table(b"head", &head);
        // TTC 1 face: 'ttcf' + version + numFonts + offset tới directory.
        let mut ttc = Vec::new();
        ttc.extend_from_slice(b"ttcf");
        ttc.extend_from_slice(&0x00010000u32.to_be_bytes());
        ttc.extend_from_slice(&1u32.to_be_bytes());
        ttc.extend_from_slice(&16u32.to_be_bytes());
        assert_eq!(ttc.len(), 16);
        ttc.extend_from_slice(&face); // offset bảng trong face = tuyệt đối + 16
        // Sửa offset bảng cho đúng vị trí trong TTC.
        let off = 16 + 28u32;
        ttc[16 + 20..16 + 24].copy_from_slice(&off.to_be_bytes());

        let out = ttc_face_to_sfnt(&ttc, 0).expect("tách được face 0");
        assert_eq!(&out[0..4], &0x00010000u32.to_be_bytes(), "phải là sfnt, không phải ttcf");
        assert_eq!(style_from_font_bytes(&out), (true, false), "bảng head giữ nguyên nội dung");
        assert!(ttc_face_to_sfnt(&ttc, 1).is_none(), "face ngoài phạm vi → None");
        assert!(ttc_face_to_sfnt(&face, 0).is_none(), "không phải TTC → None");
    }

    #[test]
    fn keys_match_soft() {
        assert!(keys_match("timesnewroman", "timesnewromanps"));
        assert!(!keys_match("arial", "georgia"));
        assert!(keys_match("arial", "arial"));
    }

    #[test]
    fn wrap_greedy_by_words() {
        // Mỗi ký tự rộng 10pt (kể cả space) → bề rộng 35pt chứa tối đa 3 ký tự/dòng…
        // dùng câu chữ 2-2-3 để kiểm greedy: "ab cd efg", limit 5 ký tự (50pt).
        let m = |_c: char| 10.0;
        let lines = wrap_lines("ab cd efg", 50.0, &m);
        assert_eq!(lines, vec!["ab cd".to_string(), "efg".to_string()]);
    }

    #[test]
    fn wrap_respects_hard_breaks_and_empty_lines() {
        let m = |_c: char| 10.0;
        let lines = wrap_lines("mot\n\nhai ba", 100.0, &m);
        assert_eq!(lines, vec!["mot".to_string(), String::new(), "hai ba".to_string()]);
    }

    #[test]
    fn wrap_splits_overlong_word() {
        let m = |_c: char| 10.0;
        let lines = wrap_lines("abcdefgh", 30.0, &m);
        // limit 30*1.02 → 3 ký tự/dòng
        assert_eq!(lines, vec!["abc".to_string(), "def".to_string(), "gh".to_string()]);
    }

    /// Bản cũ (O(n²)) giữ lại làm chuẩn để so khớp từng chữ với bản tuyến tính.
    fn wrap_lines_reference(text: &str, max_width: f32, measure: &dyn Fn(char) -> f32) -> Vec<String> {
        let width_of = |s: &str| s.chars().map(measure).sum::<f32>();
        let limit = max_width.max(1.0) * 1.02;
        let mut out = Vec::new();
        for para in text.split('\n') {
            let words: Vec<&str> = para.split_whitespace().collect();
            if words.is_empty() {
                out.push(String::new());
                continue;
            }
            let mut line = String::new();
            for word in words {
                let candidate_extra = if line.is_empty() { width_of(word) } else { measure(' ') + width_of(word) };
                if !line.is_empty() && width_of(&line) + candidate_extra > limit {
                    out.push(std::mem::take(&mut line));
                }
                if line.is_empty() && width_of(word) > limit {
                    let mut piece = String::new();
                    for ch in word.chars() {
                        if !piece.is_empty() && width_of(&piece) + measure(ch) > limit {
                            out.push(std::mem::take(&mut piece));
                        }
                        piece.push(ch);
                    }
                    line = piece;
                } else {
                    if !line.is_empty() {
                        line.push(' ');
                    }
                    line.push_str(word);
                }
            }
            if !line.is_empty() {
                out.push(line);
            }
        }
        out
    }

    #[test]
    fn wrap_golden_matches_reference_on_varied_input() {
        // Bề rộng không đều (kiểu Helvetica) + ký tự có dấu rộng khác → thử cả
        // chỗ ngắt sát ngưỡng, từ dài phải cắt, dòng trống, nhiều khoảng trắng.
        let m = |c: char| -> f32 {
            match c {
                ' ' => 2.78,
                'i' | 'l' | 'j' | '.' | ',' => 2.22,
                'm' | 'w' | 'M' | 'W' => 8.33,
                c if (c as u32) > 127 => 5.61,
                c if c.is_ascii_uppercase() => 6.67,
                _ => 5.56,
            }
        };
        let samples = [
            "The quick brown fox jumps over the lazy dog. Pack my box with five dozen liquor jugs.",
            "Tiếng Việt có dấu: đường người Việt Nam\n\nđoạn hai   nhiều   khoảng   trắng\r\nxuống dòng",
            "supercalifragilisticexpialidocious_and_then_some_more_without_any_break_at_all end",
            "a b c d e f g h i j k l m n o p q r s t u v w x y z",
            "",
            "\n\n\n",
        ];
        for text in samples {
            for width in [1.0f32, 10.0, 33.3, 60.0, 99.9, 150.0, 301.0, 1000.0] {
                assert_eq!(wrap_lines(text, width, &m), wrap_lines_reference(text, width, &m), "width {width}: {text:?}");
            }
        }
        // Văn bản lớn giả ngẫu nhiên (LCG) — nhiều ranh giới sát ngưỡng.
        let mut seed = 0x2545F491u32;
        let mut big = String::new();
        for _ in 0..4000 {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let len = 1 + (seed >> 24) as usize % 12;
            for k in 0..len {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                big.push(char::from_u32(0x61 + (seed >> 20) % 26 + if k % 5 == 4 { 0 } else { 0 }).unwrap());
            }
            big.push(if seed % 17 == 0 { '\n' } else { ' ' });
        }
        for width in [47.0f32, 120.5, 333.3, 500.0] {
            assert_eq!(wrap_lines(&big, width, &m), wrap_lines_reference(&big, width, &m), "big width {width}");
        }
    }

    #[test]
    fn wrap_calls_measure_once_per_distinct_char() {
        // Đo từng ký tự khác nhau đúng 1 lần dù văn bản dài (cơ chế khiến nó tuyến tính).
        let calls = std::cell::Cell::new(0usize);
        let m = |_c: char| {
            calls.set(calls.get() + 1);
            5.0
        };
        let text = "abc def ghi ".repeat(5000);
        let lines = wrap_lines(&text, 200.0, &m);
        assert!(lines.len() > 100);
        assert!(calls.get() <= 10, "measure bị gọi {} lần", calls.get());
    }
}
