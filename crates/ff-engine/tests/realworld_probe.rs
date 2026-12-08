//! Probe thủ công trên PDF thật (không chạy trong CI): đặt FF_PROBE=<file.pdf>.
//! Dùng để soi text/search/edit/export trên tài liệu nhiều ngôn ngữ.

use std::path::{Path, PathBuf};

fn probe_file() -> Option<PathBuf> {
    std::env::var("FF_PROBE").ok().map(PathBuf::from)
}

fn show(s: &str, n: usize) -> String {
    s.chars().take(n).collect::<String>().replace('\r', "\\r").replace('\n', "\\n")
}

#[test]
fn probe_text() {
    let Some(f) = probe_file() else { return };
    let page: u16 = std::env::var("FF_PAGE").ok().and_then(|s| s.parse().ok()).unwrap_or(0);
    let pdfium = ff_engine::bind_pdfium().unwrap();
    let n = ff_engine::page_count(&pdfium, &f, None).unwrap();
    println!("FILE {} pages={}", f.display(), n);
    let dims = ff_engine::page_dims(&pdfium, &f, None).unwrap();
    println!("DIM0 {}x{}", dims[0].width_pt, dims[0].height_pt);

    let t = ff_engine::extract_text(&pdfium, &f, page, None).unwrap();
    println!("TEXT[{}] chars={} :: {}", page, t.chars().count(), show(&t, 400));

    let boxes = ff_engine::page_char_boxes(&pdfium, &f, page, None).unwrap();
    println!("BOXES n={} (text chars={})", boxes.len(), t.chars().count());
    // Thứ tự & khớp ký tự: so chuỗi ghép từ boxes với text
    let joined: String = boxes.iter().map(|b| b.ch.as_str()).collect();
    let jn = joined.replace('\u{a0}', " ");
    println!("BOX_JOIN_MATCH={}", jn == t);
    if jn != t {
        let a: Vec<char> = jn.chars().collect();
        let b: Vec<char> = t.chars().collect();
        let mut i = 0;
        while i < a.len() && i < b.len() && a[i] == b[i] {
            i += 1;
        }
        println!(
            "  first diff at {} join={:?} text={:?}",
            i,
            a.get(i..(i + 20).min(a.len())).map(|s| s.iter().collect::<String>()),
            b.get(i..(i + 20).min(b.len())).map(|s| s.iter().collect::<String>())
        );
    }
    // hộp rỗng / ngược
    let bad: Vec<_> = boxes
        .iter()
        .enumerate()
        .filter(|(_, b)| !b.ch.trim().is_empty() && (b.right <= b.left || b.top <= b.bottom))
        .take(5)
        .map(|(i, b)| (i, b.ch.clone(), b.left, b.bottom, b.right, b.top))
        .collect();
    println!("BAD_BOXES(first5)={:?}", bad);
}

#[test]
fn probe_search() {
    let Some(f) = probe_file() else { return };
    let Ok(q) = std::env::var("FF_QUERY") else { return };
    let pdfium = ff_engine::bind_pdfium().unwrap();
    for cs in [true, false] {
        let hits = ff_engine::search(&pdfium, &f, &q, cs, None).unwrap();
        println!("SEARCH {:?} case_sensitive={} hits={}", q, cs, hits.len());
        for h in hits.iter().take(3) {
            println!("  p{} at {} len {} rect {:?}", h.page_index, h.char_start, h.char_len, h.rect);
        }
    }
}

#[test]
fn probe_objects() {
    let Some(f) = probe_file() else { return };
    let page: u16 = std::env::var("FF_PAGE").ok().and_then(|s| s.parse().ok()).unwrap_or(0);
    let pdfium = ff_engine::bind_pdfium().unwrap();
    let objs = ff_engine::list_objects(&pdfium, &f, page, None).unwrap();
    println!("OBJECTS n={}", objs.len());
    for o in objs.iter().take(25) {
        println!(
            "  #{} {:?} nested={} font={:?} emb={:?} size={:?} text={:?}",
            o.index,
            o.kind,
            o.nested,
            o.font_name,
            o.font_embedded,
            o.font_size,
            o.text.as_deref().map(|t| show(t, 60))
        );
    }
}

#[test]
fn probe_settext() {
    let Some(f) = probe_file() else { return };
    let Ok(newtext) = std::env::var("FF_SETTEXT") else { return };
    let page: u16 = std::env::var("FF_PAGE").ok().and_then(|s| s.parse().ok()).unwrap_or(0);
    let idx: u16 = std::env::var("FF_IDX").ok().and_then(|s| s.parse().ok()).unwrap_or(0);
    let pdfium = ff_engine::bind_pdfium().unwrap();
    let out = std::env::temp_dir().join("ff_probe_settext.pdf");
    {
        let b = ff_engine::list_objects(&pdfium, &f, page, None).unwrap();
        let o = b.iter().find(|o| o.index == idx);
        println!("  BEFORE#{idx}: {:?}", o.map(|o| (o.kind, o.text.clone(), o.font_name.clone(), o.font_embedded)));
    }
    let r = ff_engine::apply_edits(
        &pdfium,
        &f,
        page,
        &[ff_engine::EditOp::SetText {
            index: idx,
            text: newtext.clone(),
            font_size: None,
            color: None,
            font_family: None,
            bold: None,
            italic: None,
        }],
        &out,
        None,
    );
    println!("SETTEXT idx={} -> {:?}", idx, r.as_ref().err());
    if r.is_ok() {
        let objs = ff_engine::list_objects(&pdfium, &out, page, None).unwrap();
        let found = objs.iter().find(|o| o.text.as_deref().map(|t| t.trim()) == Some(newtext.trim()));
        println!("  FOUND={:?} nobj={}", found.map(|o| (o.index, o.font_name.clone(), o.font_size, o.rect)), objs.len());
        let before = ff_engine::list_objects(&pdfium, &f, page, None).unwrap();
        println!("  before nobj={}", before.len());
        for o in objs.iter().skip(idx.saturating_sub(2) as usize).take(6) {
            println!("    #{} {:?} {:?}", o.index, o.kind, o.text.as_deref().map(|t| show(t, 40)));
        }
        let t0 = ff_engine::extract_text(&pdfium, &f, page, None).unwrap_or_default();
        let t1 = ff_engine::extract_text(&pdfium, &out, page, None).unwrap_or_default();
        println!("  text before: {}", show(&t0, 120));
        println!("  text after : {}", show(&t1, 120));
        println!("  out: {}", out.display());
    }
}

#[test]
fn probe_exports() {
    let Some(f) = probe_file() else { return };
    if std::env::var("FF_EXPORT").is_err() {
        return;
    }
    let pdfium = ff_engine::bind_pdfium().unwrap();
    let dir = std::env::temp_dir().join("ff_probe_exp");
    std::fs::create_dir_all(&dir).unwrap();
    let pages: Vec<u16> = std::env::var("FF_PAGES")
        .ok()
        .map(|s| s.split(',').filter_map(|x| x.trim().parse().ok()).collect())
        .unwrap_or_default();

    let t = dir.join("o.txt");
    println!("TXT {:?}", ff_engine::export_text(&pdfium, &f, &t, None).err());
    if let Ok(s) = std::fs::read_to_string(&t) {
        println!("  txt chars={} :: {}", s.chars().count(), show(&s, 200));
    }
    let d = dir.join("o.docx");
    println!("DOCX {:?}", ff_engine::export_docx_pages(&pdfium, &f, &d, &pages, None).err());
    println!("  size={:?}", std::fs::metadata(&d).map(|m| m.len()));
    let h = dir.join("o.html");
    println!(
        "HTML {:?}",
        ff_engine::export_html(&pdfium, &f, &h, &pages, ff_engine::HtmlMode::Flowing, 96.0, None).err()
    );
    if let Ok(s) = std::fs::read_to_string(&h) {
        println!("  html chars={}", s.chars().count());
    }
    let x = dir.join("o.xlsx");
    println!("XLSX {:?}", ff_engine::export_xlsx(&pdfium, &f, &x, &pages, "P", None).err());
    println!("  size={:?}", std::fs::metadata(&x).map(|m| m.len()));
    let r = dir.join("o.rtf");
    println!("RTF {:?}", ff_engine::export_rtf(&pdfium, &f, &r, &pages, None).err());
    println!("  dir {}", dir.display());
}

#[test]
fn probe_marks() {
    let Some(f) = probe_file() else { return };
    let Ok(mark) = std::env::var("FF_MARK") else { return };
    let pdfium = ff_engine::bind_pdfium().unwrap();
    let dir = std::env::temp_dir().join("ff_probe_exp");
    std::fs::create_dir_all(&dir).unwrap();
    let wout = dir.join("wm.pdf");
    let spec = ff_engine::WatermarkSpec::text(&mark);
    println!("WM {:?}", ff_engine::add_watermark(&pdfium, &f, &spec, &wout, None).err());
    if wout.exists() {
        let t = ff_engine::extract_text(&pdfium, &wout, 0, None).unwrap_or_default();
        println!("  contains mark: {}", t.contains(&mark));
    }
    let hout = dir.join("hf.pdf");
    let hf = ff_engine::HeaderFooterSpec {
        bottom_center: mark.clone(),
        ..Default::default()
    };
    println!("HF {:?}", ff_engine::add_header_footer(&pdfium, &f, &hf, &hout, None).err());
    if hout.exists() {
        let t = ff_engine::extract_text(&pdfium, &hout, 0, None).unwrap_or_default();
        println!("  contains mark: {} :: {}", t.contains(&mark), show(&t[t.len().saturating_sub(120)..], 120));
    }
}

/// Đo khoảng hở giữa các ký tự CJK liền nhau (chẩn đoán dấu cách thừa).
#[test]
fn probe_gaps() {
    let Some(f) = probe_file() else { return };
    if std::env::var("FF_GAPS").is_err() {
        return;
    }
    let page: u16 = std::env::var("FF_PAGE").ok().and_then(|s| s.parse().ok()).unwrap_or(0);
    let pdfium = ff_engine::bind_pdfium().unwrap();
    let boxes = ff_engine::page_char_boxes(&pdfium, &f, page, None).unwrap();
    let cjk = |s: &str| s.chars().next().map_or(false, |c| {
        matches!(c as u32, 0x3040..=0x30ff | 0x3400..=0x4dbf | 0x4e00..=0x9fff | 0xac00..=0xd7af | 0xf900..=0xfaff | 0xff00..=0xff60)
    });
    let mut gaps: Vec<f32> = Vec::new();
    for w in boxes.windows(2) {
        let (a, b) = (&w[0], &w[1]);
        if !cjk(&a.ch) || !cjk(&b.ch) {
            continue;
        }
        if (a.bottom - b.bottom).abs() > 1.0 || b.left < a.left {
            continue;
        }
        let h = (a.top - a.bottom).max(1.0);
        gaps.push((b.left - a.right) / h);
    }
    gaps.sort_by(|x, y| x.partial_cmp(y).unwrap());
    let n = gaps.len();
    if n > 0 {
        println!(
            "GAPS n={n} min={:.3} p50={:.3} p90={:.3} p99={:.3} max={:.3}",
            gaps[0], gaps[n / 2], gaps[n * 9 / 10], gaps[n * 99 / 100], gaps[n - 1]
        );
        println!("  >0.15em: {}", gaps.iter().filter(|g| **g > 0.15).count());
    }
}

/// Dựng các gia đình tài liệu còn thiếu: trang scan (chỉ ảnh), trang rất
/// rộng/cao, trang nhiều cột — vào thư mục FF_MAKE.
#[test]
fn probe_make_fixtures() {
    let Ok(dir) = std::env::var("FF_MAKE") else { return };
    let dir = PathBuf::from(dir);
    std::fs::create_dir_all(&dir).unwrap();
    let pdfium = ff_engine::bind_pdfium().unwrap();

    // 1) Trang scan: render 1 trang có chữ ra PNG rồi gói lại thành PDF.
    if let Some(src) = probe_file() {
        let png = dir.join("scan.png");
        if ff_engine::render_page_png(&pdfium, &src, 0, &png, 1700, None).is_ok() {
            let out = dir.join("scanned.pdf");
            let r = ff_engine::images_to_pdf(&[png], &ff_engine::ImagePdfOptions::default(), &out);
            println!("scanned.pdf: {:?}", r);
        }
    }
    // 2) Trang rất rộng (A0 ngang) + rất cao, có chữ.
    for (name, w, h) in [("wide.pdf", 3370.0f32, 2384.0f32), ("tall.pdf", 595.0, 10000.0)] {
        let base = dir.join(format!("base_{name}"));
        if ff_engine::blank_pdf(w, h, 1, &base).is_err() {
            continue;
        }
        let out = dir.join(name);
        let ops: Vec<ff_engine::EditOp> = (0..6)
            .map(|i| ff_engine::EditOp::AddText {
                x: 40.0 + i as f32 * 20.0,
                y: h - 60.0 - i as f32 * 40.0,
                text: format!("Dòng {i} – Tiếng Việt có dấu ăn ổn"),
                font_size: 18.0,
                color: [0, 0, 0, 255],
                font_family: None,
                bold: false,
                italic: false,
            })
            .collect();
        let r = ff_engine::apply_edits(&pdfium, &base, 0, &ops, &out, None);
        let _ = std::fs::remove_file(&base);
        println!("{name}: {:?}", r);
    }
}

/// Chạy MỌI thao tác trên từng file trong FF_ALL — soi panic / lỗi lạ.
#[test]
fn probe_everything() {
    let Ok(dir) = std::env::var("FF_ALL") else { return };
    let mut files = Vec::new();
    walk(Path::new(&dir), &mut files);
    files.sort();
    let pdfium = ff_engine::bind_pdfium().unwrap();
    let tmp = std::env::temp_dir().join("ff_probe_all");
    std::fs::create_dir_all(&tmp).unwrap();
    for f in &files {
        let name = f.file_name().unwrap().to_string_lossy().into_owned();
        let mut bad: Vec<String> = Vec::new();
        let n = ff_engine::page_count(&pdfium, f, None).unwrap_or(0);
        let p0 = 0u16;
        let t = ff_engine::extract_text(&pdfium, f, p0, None).unwrap_or_default();
        // Tìm một từ thật của trang để test search.
        let word = t
            .split(|c: char| c.is_whitespace())
            .find(|w| w.chars().count() >= 3)
            .unwrap_or("a")
            .to_string();
        for cs in [true, false] {
            match ff_engine::search(&pdfium, f, &word, cs, None) {
                Ok(h) if h.is_empty() => bad.push(format!("search({word:?},cs={cs}) không thấy")),
                Err(e) => bad.push(format!("search: {e}")),
                _ => {}
            }
        }
        for (label, r) in [
            ("txt", ff_engine::export_text(&pdfium, f, &tmp.join("a.txt"), None)),
            ("docx", ff_engine::export_docx_pages(&pdfium, f, &tmp.join("a.docx"), &[p0], None)),
            (
                "html",
                ff_engine::export_html(&pdfium, f, &tmp.join("a.html"), &[p0], ff_engine::HtmlMode::Flowing, 96.0, None),
            ),
            ("xlsx", ff_engine::export_xlsx(&pdfium, f, &tmp.join("a.xlsx"), &[p0], "P", None)),
            ("rtf", ff_engine::export_rtf(&pdfium, f, &tmp.join("a.rtf"), &[p0], None)),
        ] {
            if let Err(e) = r {
                bad.push(format!("{label}: {e}"));
            }
        }
        for mark in ["Bản mẫu", "機密", "סודי"] {
            if n > 20 && mark != "Bản mẫu" {
                continue; // file dài: chỉ thử 1 dấu cho nhanh
            }
            let out = tmp.join("m.pdf");
            let spec = ff_engine::WatermarkSpec::text(mark);
            if let Err(e) = ff_engine::add_watermark(&pdfium, f, &spec, &out, None) {
                bad.push(format!("watermark({mark}): {e}"));
                continue;
            }
            let got = ff_engine::extract_text(&pdfium, &out, 0, None).unwrap_or_default();
            if !got.contains(mark) {
                bad.push(format!("watermark({mark}) không đọc lại được"));
            }
        }
        println!("[{name}] pages={n} issues={}", if bad.is_empty() { "-".into() } else { bad.join(" | ") });
    }
}

/// Thử từng loại op để khoanh vùng lỗi.
#[test]
fn probe_ops() {
    let Some(f) = probe_file() else { return };
    let Ok(kind) = std::env::var("FF_OP") else { return };
    let page: u16 = std::env::var("FF_PAGE").ok().and_then(|s| s.parse().ok()).unwrap_or(0);
    let idx: u16 = std::env::var("FF_IDX").ok().and_then(|s| s.parse().ok()).unwrap_or(0);
    let pdfium = ff_engine::bind_pdfium().unwrap();
    let out = std::env::temp_dir().join("ff_probe_ops.pdf");
    let op = match kind.as_str() {
        "delete" => ff_engine::EditOp::Delete { index: idx },
        "move" => ff_engine::EditOp::Transform { index: idx, dx: 5.0, dy: 0.0, sx: 1.0, sy: 1.0 },
        "addtext" => ff_engine::EditOp::AddText {
            x: 50.0,
            y: 50.0,
            text: std::env::var("FF_SETTEXT").unwrap_or_else(|_| "ABC".into()),
            font_size: 14.0,
            color: [0, 0, 0, 255],
            font_family: None,
            bold: false,
            italic: false,
        },
        "opacity" => ff_engine::EditOp::SetOpacity { index: idx, opacity: 0.5 },
        _ => return,
    };
    let n0 = ff_engine::list_objects(&pdfium, &f, page, None).map(|o| o.len()).unwrap_or(0);
    let t0 = ff_engine::extract_text(&pdfium, &f, page, None).unwrap_or_default();
    let r = ff_engine::apply_edits(&pdfium, &f, page, &[op], &out, None);
    println!("OP {kind} -> {:?}", r.as_ref().err());
    if r.is_ok() {
        let n1 = ff_engine::list_objects(&pdfium, &out, page, None).map(|o| o.len()).unwrap_or(0);
        let t1 = ff_engine::extract_text(&pdfium, &out, page, None).unwrap_or_default();
        println!("  objs {n0} -> {n1}; chars {} -> {}", t0.chars().count(), t1.chars().count());
        println!("  after: {}", show(&t1, 100));
    }
}

/// apply_edits KHÔNG op: trang có bị hỏng không?
#[test]
fn probe_noop_edit() {
    let Some(f) = probe_file() else { return };
    if std::env::var("FF_NOOP").is_err() {
        return;
    }
    let page: u16 = std::env::var("FF_PAGE").ok().and_then(|s| s.parse().ok()).unwrap_or(0);
    let pdfium = ff_engine::bind_pdfium().unwrap();
    let out = std::env::temp_dir().join("ff_probe_noop.pdf");
    let n0 = ff_engine::list_objects(&pdfium, &f, page, None).map(|o| o.len());
    let t0 = ff_engine::extract_text(&pdfium, &f, page, None).unwrap_or_default();
    let r = ff_engine::apply_edits(&pdfium, &f, page, &[], &out, None);
    println!("NOOP -> {:?}", r.as_ref().err());
    if r.is_ok() {
        let n1 = ff_engine::list_objects(&pdfium, &out, page, None).map(|o| o.len());
        let t1 = ff_engine::extract_text(&pdfium, &out, page, None).unwrap_or_default();
        println!("  objs {:?} -> {:?}", n0, n1);
        println!("  chars {} -> {}", t0.chars().count(), t1.chars().count());
        println!("  after: {}", show(&t1, 120));
        println!(
            "  mismatch={:?}",
            ff_engine::page_render_mismatch(&pdfium, &f, &out, page, 600)
        );
    }
}

/// So text của `extract_text` với chuỗi ghép thô từ char list.
#[test]
fn probe_textdiff() {
    let Ok(dir) = std::env::var("FF_DIR2") else { return };
    let mut files = Vec::new();
    walk(Path::new(&dir), &mut files);
    files.sort();
    let pdfium = ff_engine::bind_pdfium().unwrap();
    for f in &files {
        let name = f.file_name().unwrap().to_string_lossy().into_owned();
        let Ok(n) = ff_engine::page_count(&pdfium, f, None) else { continue };
        for p in (0..n).take(40) {
            let Ok(t) = ff_engine::extract_text(&pdfium, f, p, None) else { continue };
            let Ok(boxes) = ff_engine::page_char_boxes(&pdfium, f, p, None) else { continue };
            let raw: String =
                boxes.iter().map(|b| b.ch.as_str()).collect::<String>().replace('\u{a0}', " ");
            if raw == t {
                continue;
            }
            // In mọi đoạn khác nhau (diff thô theo ký tự).
            let a: Vec<char> = raw.chars().collect();
            let b: Vec<char> = t.chars().collect();
            let (mut i, mut j) = (0usize, 0usize);
            let mut shown = 0;
            while i < a.len() && j < b.len() && shown < 3 {
                if a[i] == b[j] {
                    i += 1;
                    j += 1;
                    continue;
                }
                let ctx_lo = j.saturating_sub(30);
                println!(
                    "[{name} p{p}] raw={} txt={} | raw@{i}={:?} txt@{j}={:?}",
                    a.len(),
                    b.len(),
                    a[i..(i + 24).min(a.len())].iter().collect::<String>(),
                    b[ctx_lo..(j + 24).min(b.len())].iter().collect::<String>()
                );
                shown += 1;
                // bỏ qua ký tự thừa ở raw
                if a.get(i) == Some(&'\r') || a.get(i) == Some(&'\n') {
                    i += 1;
                } else {
                    i += 1;
                    j += 1;
                }
            }
            if shown == 0 {
                println!("[{name} p{p}] raw={} txt={} (đuôi khác)", a.len(), b.len());
            }
        }
    }
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            walk(&p, out);
        } else if p.extension().map(|x| x.eq_ignore_ascii_case("pdf")).unwrap_or(false) {
            out.push(p);
        }
    }
}

/// Quét cả thư mục PDF: tìm panic / lệch box / mất chữ.
#[test]
fn probe_sweep() {
    let Ok(dir) = std::env::var("FF_DIR") else { return };
    let mut files = Vec::new();
    walk(Path::new(&dir), &mut files);
    files.sort();
    let pdfium = ff_engine::bind_pdfium().unwrap();
    for f in &files {
        let name = f.file_name().unwrap().to_string_lossy().into_owned();
        let n = match ff_engine::page_count(&pdfium, f, None) {
            Ok(n) => n,
            Err(e) => {
                println!("[{name}] OPEN-ERR {e}");
                continue;
            }
        };
        let mut total_chars = 0usize;
        let mut mismatch_pages = Vec::new();
        let mut badbox_pages = Vec::new();
        let mut err_pages = Vec::new();
        let probe_pages: Vec<u16> = (0..n).step_by(((n as usize / 6).max(1)).max(1)).take(8).collect();
        for &p in &probe_pages {
            let t = match ff_engine::extract_text(&pdfium, f, p, None) {
                Ok(t) => t,
                Err(e) => {
                    err_pages.push((p, format!("{e}")));
                    continue;
                }
            };
            total_chars += t.chars().count();
            let boxes = match ff_engine::page_char_boxes(&pdfium, f, p, None) {
                Ok(b) => b,
                Err(e) => {
                    err_pages.push((p, format!("boxes: {e}")));
                    continue;
                }
            };
            let joined: String = boxes.iter().map(|b| b.ch.as_str()).collect();
            if joined.replace('\u{a0}', " ") != t {
                mismatch_pages.push(p);
            }
            let bad = boxes
                .iter()
                .filter(|b| !b.ch.trim().is_empty() && (b.right <= b.left || b.top <= b.bottom))
                .count();
            if bad > 0 {
                badbox_pages.push((p, bad));
            }
        }
        let objs = ff_engine::list_objects(&pdfium, f, 0, None);
        println!(
            "[{name}] pages={n} probed={:?} chars={total_chars} boxmismatch={:?} badbox={:?} err={:?} objs0={:?}",
            probe_pages.len(),
            mismatch_pages,
            badbox_pages,
            err_pages,
            objs.as_ref().map(|o| o.len()).map_err(|e| e.to_string())
        );
    }
}
