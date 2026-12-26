use memchr::memmem;
use rayon::prelude::*;
use serde::Serialize;
use std::collections::HashSet;
use std::fs;
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::Instant;
use walkdir::WalkDir;
use zip::ZipArchive;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InvoiceItem {
    pub item_stt: String,
    pub name: String,
    pub nature: String,
    pub nature_raw: String,
    pub unit: String,
    pub qty: f64,
    pub price: f64,
    pub amount: f64,
    pub tax_rate: String,
    pub tax_amount: f64,
    pub number: String,
    pub series: String,
    pub date: String,
    pub seller_name: String,
    pub seller_tax: String,
    pub buyer_name: String,
    pub buyer_tax: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Invoice {
    pub file_name: String,
    pub relative_path: String,
    pub root_folder: String,
    pub source_path: String,
    pub xml_content: String,
    pub lookup_url: String,
    pub lookup_code: String,
    pub series: String,
    pub number: String,
    pub date: String,
    pub seller_tax: String,
    pub seller_name: String,
    pub seller_address: String,
    pub buyer_tax: String,
    pub buyer_name: String,
    pub buyer_address: String,
    pub mccqt: String,
    pub payment_method: String,
    pub invoice_type_name: String,
    pub process_status: String,
    pub total_before_tax: f64,
    pub tax_amount: f64,
    pub total_amount: f64,
    pub items: Vec<InvoiceItem>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ErrorFile {
    pub file_name: String,
    pub relative_path: String,
    pub root_folder: String,
    pub error: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchScanResponse {
    pub total_files_read: usize,
    pub skipped_existing: usize,
    pub elapsed_ms: u128,
    pub threads_used: usize,
    pub invoices: Vec<Invoice>,
    pub errors: Vec<ErrorFile>,
}

pub struct ScanProgress {
    pub total_discovered: AtomicUsize,
    pub processed: AtomicUsize,
    pub valid_count: AtomicUsize,
    pub skipped_count: AtomicUsize,
    pub error_count: AtomicUsize,
    pub done: AtomicBool,
    pub phase: Mutex<String>,
}

impl ScanProgress {
    pub fn new() -> Self {
        Self {
            total_discovered: AtomicUsize::new(0),
            processed: AtomicUsize::new(0),
            valid_count: AtomicUsize::new(0),
            skipped_count: AtomicUsize::new(0),
            error_count: AtomicUsize::new(0),
            done: AtomicBool::new(false),
            phase: Mutex::new("Đang quét danh sách file XML/ZIP...".to_string()),
        }
    }

    pub fn set_phase(&self, msg: &str) {
        if let Ok(mut p) = self.phase.lock() {
            *p = msg.to_string();
        }
    }
}

enum RawWorkUnit {
    XmlFile {
        abs_path: PathBuf,
        relative_path: String,
        file_name: String,
        root_folder: String,
    },
    ZipFile {
        abs_path: PathBuf,
        relative_path: String,
        root_folder: String,
    },
}

enum ParseOutcome {
    Ok(Invoice),
    SkippedExisting,
    Err(ErrorFile),
}

pub fn compute_invoice_unique_key(seller_tax: &str, series: &str, number: &str) -> String {
    let stripped: String = number.chars().filter(|c| !c.is_whitespace()).collect();
    let trimmed = stripped.trim_start_matches('0');
    let norm_number = if trimmed.is_empty() { "0" } else { trimmed };
    let tax = if seller_tax.is_empty() {
        "UNKNOWN"
    } else {
        seller_tax
    };
    let ser = if series.is_empty() { "NOSERIES" } else { series };
    format!("{}_{}_{}", tax, ser, norm_number)
}

/// Reads the original raw XML on demand (supports both regular `.xml` files and `archive.zip!/inner.xml`).
pub fn read_xml_from_source(source_path: &str) -> Result<String, String> {
    if let Some((zip_part, inner_entry)) = source_path.split_once("!/") {
        let bytes = fs::read(zip_part).map_err(|e| format!("Không đọc được file ZIP: {}", e))?;
        let mut archive = ZipArchive::new(Cursor::new(bytes))
            .map_err(|e| format!("File ZIP không hợp lệ: {}", e))?;
        let mut entry = archive
            .by_name(inner_entry)
            .map_err(|e| format!("Không tìm thấy file XML trong ZIP: {}", e))?;
        let mut buf = Vec::with_capacity(entry.size().min(16 * 1024 * 1024) as usize);
        entry
            .read_to_end(&mut buf)
            .map_err(|e| format!("Lỗi giải nén XML từ ZIP: {}", e))?;
        Ok(decode_xml_bytes(&buf))
    } else {
        read_xml_string(Path::new(source_path))
            .map_err(|e| format!("Không đọc được file XML gốc: {}", e))
    }
}

/// Convenience wrapper for synchronous scan without progress tracking or existing key filtering.
#[allow(dead_code)]
pub fn scan_paths_parallel(paths: &[PathBuf]) -> BatchScanResponse {
    scan_paths_parallel_with_progress(paths, None, None)
}

/// High-throughput multi-threaded scanner across all CPU cores using Rayon + SIMD memchr.
/// - Discovers files across multiple root directories in parallel
/// - Extracts and parses XML files & ZIP archives in parallel across all CPU threads
/// - Omits raw `xmlContent` from batch payloads (95%+ less RAM & JSON overhead) and stores `sourcePath` for on-demand loading
/// - Skips already-loaded invoices in O(1) inside worker threads during incremental sync
pub fn scan_paths_parallel_with_progress(
    paths: &[PathBuf],
    existing_keys: Option<&HashSet<String>>,
    progress: Option<&ScanProgress>,
) -> BatchScanResponse {
    let start = Instant::now();
    if let Some(p) = progress {
        p.set_phase("Đang quét nhanh thư mục & gom danh sách file XML/ZIP...");
    }

    let work_units: Vec<RawWorkUnit> = paths
        .par_iter()
        .flat_map(|input_path| discover_work_units(input_path))
        .collect();

    if let Some(p) = progress {
        p.total_discovered
            .store(work_units.len(), Ordering::Relaxed);
        p.set_phase(&format!(
            "Rust đa luồng ({} luồng CPU) đang bóc tách song song...",
            rayon::current_num_threads()
        ));
    }

    let outcomes: Vec<ParseOutcome> = work_units
        .into_par_iter()
        .flat_map(|unit| match unit {
            RawWorkUnit::XmlFile {
                abs_path,
                relative_path,
                file_name,
                root_folder,
            } => {
                let source_path = abs_path.to_string_lossy().into_owned();
                let outcome = match read_xml_string(&abs_path) {
                    Ok(xml_str) => match parse_xml_invoice_internal(
                        &xml_str,
                        &relative_path,
                        &file_name,
                        &root_folder,
                        &source_path,
                        false,
                    ) {
                        Ok(inv) => {
                            let is_existing = existing_keys
                                .map(|set| {
                                    let key = compute_invoice_unique_key(
                                        &inv.seller_tax,
                                        &inv.series,
                                        &inv.number,
                                    );
                                    set.contains(&key)
                                })
                                .unwrap_or(false);
                            if is_existing {
                                if let Some(p) = progress {
                                    p.skipped_count.fetch_add(1, Ordering::Relaxed);
                                }
                                ParseOutcome::SkippedExisting
                            } else {
                                if let Some(p) = progress {
                                    p.valid_count.fetch_add(1, Ordering::Relaxed);
                                }
                                ParseOutcome::Ok(inv)
                            }
                        }
                        Err(err) => {
                            if let Some(p) = progress {
                                p.error_count.fetch_add(1, Ordering::Relaxed);
                            }
                            ParseOutcome::Err(ErrorFile {
                                file_name,
                                relative_path,
                                root_folder,
                                error: err,
                            })
                        }
                    },
                    Err(e) => {
                        if let Some(p) = progress {
                            p.error_count.fetch_add(1, Ordering::Relaxed);
                        }
                        ParseOutcome::Err(ErrorFile {
                            file_name,
                            relative_path,
                            root_folder,
                            error: format!("Lỗi đọc file: {}", e),
                        })
                    }
                };
                if let Some(p) = progress {
                    p.processed.fetch_add(1, Ordering::Relaxed);
                }
                vec![outcome]
            }
            RawWorkUnit::ZipFile {
                abs_path,
                relative_path,
                root_folder,
            } => {
                let res = process_zip_archive(
                    &abs_path,
                    &relative_path,
                    &root_folder,
                    existing_keys,
                    progress,
                );
                if let Some(p) = progress {
                    p.processed.fetch_add(1, Ordering::Relaxed);
                }
                res
            }
        })
        .collect();

    let total_files_read = outcomes.len();
    let mut invoices = Vec::with_capacity(total_files_read);
    let mut errors = Vec::new();
    let mut skipped_existing = 0usize;

    for outcome in outcomes {
        match outcome {
            ParseOutcome::Ok(inv) => invoices.push(inv),
            ParseOutcome::SkippedExisting => skipped_existing += 1,
            ParseOutcome::Err(err) => errors.push(err),
        }
    }

    if let Some(p) = progress {
        p.set_phase("Hoàn tất bóc tách CPU, đang đồng bộ lên giao diện...");
        p.done.store(true, Ordering::Release);
    }

    BatchScanResponse {
        total_files_read,
        skipped_existing,
        elapsed_ms: start.elapsed().as_millis(),
        threads_used: rayon::current_num_threads(),
        invoices,
        errors,
    }
}

fn discover_work_units(input_path: &Path) -> Vec<RawWorkUnit> {
    let mut units = Vec::new();
    if input_path.is_dir() {
        let root_folder = input_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("ThuMucHoaDon")
            .to_string();

        for entry in WalkDir::new(input_path)
            .follow_links(true)
            .into_iter()
            .filter_map(|e| e.ok())
        {
            if !entry.file_type().is_file() {
                continue;
            }
            let path = entry.path();
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();

            if ext != "xml" && ext != "zip" {
                continue;
            }

            let file_name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("hoadon.xml")
                .to_string();
            let rel = path
                .strip_prefix(input_path)
                .ok()
                .map(|p| format!("{}/{}", root_folder, p.to_string_lossy().replace('\\', "/")))
                .unwrap_or_else(|| format!("{}/{}", root_folder, file_name));

            if ext == "xml" {
                units.push(RawWorkUnit::XmlFile {
                    abs_path: path.to_path_buf(),
                    relative_path: rel,
                    file_name,
                    root_folder: root_folder.clone(),
                });
            } else {
                units.push(RawWorkUnit::ZipFile {
                    abs_path: path.to_path_buf(),
                    relative_path: rel,
                    root_folder: root_folder.clone(),
                });
            }
        }
    } else if input_path.is_file() {
        let ext = input_path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let file_name = input_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("hoadon.xml")
            .to_string();
        let root_folder = input_path
            .parent()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
            .unwrap_or("ThuMucHoaDon")
            .to_string();

        if ext == "xml" {
            units.push(RawWorkUnit::XmlFile {
                abs_path: input_path.to_path_buf(),
                relative_path: file_name.clone(),
                file_name,
                root_folder,
            });
        } else if ext == "zip" {
            units.push(RawWorkUnit::ZipFile {
                abs_path: input_path.to_path_buf(),
                relative_path: file_name.clone(),
                root_folder,
            });
        }
    }
    units
}

fn read_xml_string(path: &Path) -> Result<String, std::io::Error> {
    let bytes = fs::read(path)?;
    Ok(decode_xml_bytes(&bytes))
}

fn decode_xml_bytes(bytes: &[u8]) -> String {
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        String::from_utf8_lossy(&bytes[3..]).into_owned()
    } else if bytes.starts_with(&[0xFF, 0xFE]) && bytes.len() >= 2 {
        let u16s: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        String::from_utf16_lossy(&u16s)
    } else if bytes.starts_with(&[0xFE, 0xFF]) && bytes.len() >= 2 {
        let u16s: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|c| u16::from_be_bytes([c[0], c[1]]))
            .collect();
        String::from_utf16_lossy(&u16s)
    } else {
        String::from_utf8_lossy(bytes).into_owned()
    }
}

fn process_zip_archive(
    abs_path: &Path,
    zip_rel_path: &str,
    root_folder: &str,
    existing_keys: Option<&HashSet<String>>,
    progress: Option<&ScanProgress>,
) -> Vec<ParseOutcome> {
    let bytes = match fs::read(abs_path) {
        Ok(b) => b,
        Err(e) => {
            let file_name = abs_path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("archive.zip")
                .to_string();
            if let Some(p) = progress {
                p.error_count.fetch_add(1, Ordering::Relaxed);
            }
            return vec![ParseOutcome::Err(ErrorFile {
                file_name,
                relative_path: zip_rel_path.to_string(),
                root_folder: root_folder.to_string(),
                error: format!("Lỗi đọc file ZIP: {}", e),
            })];
        }
    };

    let mut archive = match ZipArchive::new(Cursor::new(bytes)) {
        Ok(a) => a,
        Err(e) => {
            let file_name = abs_path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("archive.zip")
                .to_string();
            if let Some(p) = progress {
                p.error_count.fetch_add(1, Ordering::Relaxed);
            }
            return vec![ParseOutcome::Err(ErrorFile {
                file_name,
                relative_path: zip_rel_path.to_string(),
                root_folder: root_folder.to_string(),
                error: format!("File ZIP không hợp lệ: {}", e),
            })];
        }
    };

    let abs_zip_str = abs_path.to_string_lossy().into_owned();
    let mut extracted: Vec<(String, String, String, Vec<u8>)> = Vec::new();
    for i in 0..archive.len() {
        let mut entry = match archive.by_index(i) {
            Ok(f) => f,
            Err(_) => continue,
        };
        if entry.is_dir() {
            continue;
        }
        let inner_name = entry.name().to_string();
        if !inner_name.to_ascii_lowercase().ends_with(".xml") {
            continue;
        }
        let mut buf = Vec::with_capacity(entry.size().min(16 * 1024 * 1024) as usize);
        if entry.read_to_end(&mut buf).is_err() {
            continue;
        }
        let short_name = inner_name
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or(&inner_name)
            .to_string();
        let rel = format!("{}!/{}", zip_rel_path, inner_name);
        let source = format!("{}!/{}", abs_zip_str, inner_name);
        extracted.push((rel, short_name, source, buf));
    }

    extracted
        .into_par_iter()
        .map(|(rel, short_name, source, buf)| {
            let xml_str = decode_xml_bytes(&buf);
            match parse_xml_invoice_internal(
                &xml_str,
                &rel,
                &short_name,
                root_folder,
                &source,
                false,
            ) {
                Ok(inv) => {
                    let is_existing = existing_keys
                        .map(|set| {
                            let key = compute_invoice_unique_key(
                                &inv.seller_tax,
                                &inv.series,
                                &inv.number,
                            );
                            set.contains(&key)
                        })
                        .unwrap_or(false);
                    if is_existing {
                        if let Some(p) = progress {
                            p.skipped_count.fetch_add(1, Ordering::Relaxed);
                        }
                        ParseOutcome::SkippedExisting
                    } else {
                        if let Some(p) = progress {
                            p.valid_count.fetch_add(1, Ordering::Relaxed);
                        }
                        ParseOutcome::Ok(inv)
                    }
                }
                Err(err) => {
                    if let Some(p) = progress {
                        p.error_count.fetch_add(1, Ordering::Relaxed);
                    }
                    ParseOutcome::Err(ErrorFile {
                        file_name: short_name,
                        relative_path: rel,
                        root_folder: root_folder.to_string(),
                        error: err,
                    })
                }
            }
        })
        .collect()
}

/// Zero-copy SIMD tag finder supporting optional XML namespace prefixes and attributes.
fn find_tag_inner<'a>(xml: &'a str, tag: &str) -> Option<&'a str> {
    let bytes = xml.as_bytes();
    let tag_bytes = tag.as_bytes();
    let finder = memmem::Finder::new(tag_bytes);
    let mut pos = 0usize;

    while let Some(rel) = finder.find(&bytes[pos..]) {
        let idx = pos + rel;
        let open_lt = find_open_bracket(bytes, idx);
        if let Some(lt) = open_lt {
            if lt + 1 < bytes.len()
                && bytes[lt + 1] != b'/'
                && bytes[lt + 1] != b'!'
                && bytes[lt + 1] != b'?'
            {
                let after_name = idx + tag_bytes.len();
                if after_name < bytes.len() {
                    let next_b = bytes[after_name];
                    if next_b == b'>' || next_b.is_ascii_whitespace() || next_b == b'/' {
                        if let Some(open_gt_rel) = memchr::memchr(b'>', &bytes[after_name..]) {
                            let open_gt = after_name + open_gt_rel;
                            if open_gt > 0 && bytes[open_gt - 1] == b'/' {
                                pos = open_gt + 1;
                                continue;
                            }
                            let content_start = open_gt + 1;
                            if let Some(close_start) =
                                find_closing_tag(bytes, content_start, tag_bytes)
                            {
                                return Some(&xml[content_start..close_start]);
                            }
                        }
                    }
                }
            }
        }
        pos = idx + tag_bytes.len();
    }
    None
}

fn find_open_bracket(bytes: &[u8], name_start: usize) -> Option<usize> {
    if name_start == 0 {
        return None;
    }
    let prev = bytes[name_start - 1];
    if prev == b'<' {
        return Some(name_start - 1);
    }
    if prev == b':' {
        let mut i = name_start - 1;
        while i > 0 {
            i -= 1;
            let b = bytes[i];
            if b == b'<' {
                return Some(i);
            }
            if !(b.is_ascii_alphanumeric() || b == b'_' || b == b'-') {
                return None;
            }
        }
    }
    None
}

fn find_closing_tag(bytes: &[u8], from: usize, tag_bytes: &[u8]) -> Option<usize> {
    let finder = memmem::Finder::new(tag_bytes);
    let mut pos = from;
    while let Some(rel) = finder.find(&bytes[pos..]) {
        let idx = pos + rel;
        let after = idx + tag_bytes.len();
        if after < bytes.len() && (bytes[after] == b'>' || bytes[after].is_ascii_whitespace()) {
            if idx >= 2 && bytes[idx - 1] == b'/' && bytes[idx - 2] == b'<' {
                return Some(idx - 2);
            }
            if idx >= 3 && bytes[idx - 1] == b':' {
                let mut i = idx - 1;
                while i > 1 {
                    i -= 1;
                    let b = bytes[i];
                    if b == b'/' && bytes[i - 1] == b'<' {
                        return Some(i - 1);
                    }
                    if !(b.is_ascii_alphanumeric() || b == b'_' || b == b'-') {
                        break;
                    }
                }
            }
        }
        pos = idx + tag_bytes.len();
    }
    None
}

fn find_all_tag_inners<'a>(xml: &'a str, tag: &str) -> Vec<&'a str> {
    let mut results = Vec::new();
    let bytes = xml.as_bytes();
    let tag_bytes = tag.as_bytes();
    let finder = memmem::Finder::new(tag_bytes);
    let mut pos = 0usize;

    while let Some(rel) = finder.find(&bytes[pos..]) {
        let idx = pos + rel;
        if let Some(lt) = find_open_bracket(bytes, idx) {
            if lt + 1 < bytes.len()
                && bytes[lt + 1] != b'/'
                && bytes[lt + 1] != b'!'
                && bytes[lt + 1] != b'?'
            {
                let after_name = idx + tag_bytes.len();
                if after_name < bytes.len() {
                    let next_b = bytes[after_name];
                    if next_b == b'>' || next_b.is_ascii_whitespace() {
                        if let Some(open_gt_rel) = memchr::memchr(b'>', &bytes[after_name..]) {
                            let open_gt = after_name + open_gt_rel;
                            if open_gt > 0 && bytes[open_gt - 1] == b'/' {
                                pos = open_gt + 1;
                                continue;
                            }
                            let content_start = open_gt + 1;
                            if let Some(close_start) =
                                find_closing_tag(bytes, content_start, tag_bytes)
                            {
                                results.push(&xml[content_start..close_start]);
                                pos = close_start + tag_bytes.len() + 3;
                                if pos > bytes.len() {
                                    break;
                                }
                                continue;
                            }
                        }
                    }
                }
            }
        }
        pos = idx + tag_bytes.len();
    }
    results
}

fn get_section<'a>(xml: &'a str, tags: &[&str]) -> &'a str {
    for &t in tags {
        if let Some(inner) = find_tag_inner(xml, t) {
            if !inner.is_empty() {
                return inner;
            }
        }
    }
    ""
}

fn clean_xml_text(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let slice = if let Some(cstart) = trimmed.find("<![CDATA[") {
        let after = &trimmed[cstart + 9..];
        if let Some(cend) = after.find("]]>") {
            &after[..cend]
        } else {
            after
        }
    } else {
        trimmed
    };

    let mut no_tags = String::with_capacity(slice.len());
    let mut in_tag = false;
    for ch in slice.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => no_tags.push(ch),
            _ => {}
        }
    }

    decode_xml_entities(no_tags.trim())
}

fn decode_xml_entities(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'&' {
            if let Some(semi_rel) = memchr::memchr(b';', &bytes[i..]) {
                if semi_rel <= 12 {
                    let entity = &s[i + 1..i + semi_rel];
                    let decoded = match entity {
                        "amp" => Some('&'),
                        "lt" => Some('<'),
                        "gt" => Some('>'),
                        "quot" => Some('"'),
                        "apos" => Some('\''),
                        e if e.starts_with("#x") || e.starts_with("#X") => {
                            u32::from_str_radix(&e[2..], 16)
                                .ok()
                                .and_then(char::from_u32)
                        }
                        e if e.starts_with('#') => {
                            e[1..].parse::<u32>().ok().and_then(char::from_u32)
                        }
                        _ => None,
                    };
                    if let Some(ch) = decoded {
                        out.push(ch);
                        i += semi_rel + 1;
                        continue;
                    }
                }
            }
        }
        let ch = s[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out.trim().to_string()
}

fn get_tag_value(xml: &str, tags: &[&str]) -> String {
    if xml.is_empty() {
        return String::new();
    }
    for &t in tags {
        if let Some(raw) = find_tag_inner(xml, t) {
            let val = clean_xml_text(raw);
            if !val.is_empty() {
                return val;
            }
        }
    }
    String::new()
}

fn parse_vn_number(val: &str) -> f64 {
    let mut s = String::with_capacity(val.len());
    for ch in val.chars() {
        if !ch.is_whitespace() {
            s.push(ch);
        }
    }
    if s.is_empty() {
        return 0.0;
    }
    let has_comma = s.contains(',');
    let has_dot = s.contains('.');
    let normalized = if has_comma && has_dot {
        if s.find('.').unwrap_or(0) < s.find(',').unwrap_or(0) {
            s.replace('.', "").replace(',', ".")
        } else {
            s.replace(',', "")
        }
    } else if has_comma {
        let parts: Vec<&str> = s.split(',').collect();
        if parts.len() == 2 && parts[1].len() <= 3 {
            s.replace(',', ".")
        } else {
            s.replace(',', "")
        }
    } else {
        s
    };
    normalized.parse::<f64>().unwrap_or(0.0)
}

fn parse_first_int(s: &str) -> Option<i64> {
    let mut started = false;
    let mut acc: i64 = 0;
    for b in s.bytes() {
        if b.is_ascii_digit() {
            started = true;
            acc = acc.saturating_mul(10).saturating_add((b - b'0') as i64);
        } else if started {
            break;
        }
    }
    if started {
        Some(acc)
    } else {
        None
    }
}

pub fn parse_xml_invoice(
    xml_str: &str,
    relative_path: &str,
    original_file_name: &str,
    root_folder_name: &str,
) -> Result<Invoice, String> {
    parse_xml_invoice_internal(
        xml_str,
        relative_path,
        original_file_name,
        root_folder_name,
        "",
        true,
    )
}

fn parse_xml_invoice_internal(
    xml_str: &str,
    relative_path: &str,
    original_file_name: &str,
    root_folder_name: &str,
    source_path: &str,
    include_raw_xml: bool,
) -> Result<Invoice, String> {
    let file_name = if !original_file_name.is_empty() {
        original_file_name.to_string()
    } else {
        relative_path
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or("hoadon.xml")
            .to_string()
    };
    let rel_path = if !relative_path.is_empty() {
        relative_path.to_string()
    } else {
        file_name.clone()
    };
    let resolved_root = if !root_folder_name.is_empty() {
        root_folder_name.to_string()
    } else if let Some(first) = rel_path.split('/').next() {
        if rel_path.contains('/') {
            first.to_string()
        } else {
            "ThuMucHoaDon".to_string()
        }
    } else {
        "ThuMucHoaDon".to_string()
    };

    let dlhdon_section = get_section(xml_str, &["DLHDon", "dlhdon"]);
    let core_xml = if dlhdon_section.is_empty() {
        xml_str
    } else {
        dlhdon_section
    };

    let seller_node = get_section(core_xml, &["NBan", "nban", "Seller", "SellerInfo"]);
    let buyer_node = get_section(core_xml, &["NMua", "nmua", "Buyer", "BuyerInfo"]);

    let seller_tax = get_tag_value(seller_node, &["MST", "mst", "TaxCode"]);
    let series = get_tag_value(core_xml, &["KHHDon", "khhdon", "InvoiceSeries", "KHMSHDon"]);
    let number = get_tag_value(core_xml, &["SHDon", "shdon", "InvoiceNumber", "SoHDon"]);
    let seller_name = get_tag_value(seller_node, &["Ten", "ten", "Name", "SellerName"]);

    if number.is_empty() && seller_tax.is_empty() && seller_name.is_empty() {
        return Err("Không tìm thấy thông tin hóa đơn chuẩn (Thiếu Số HĐ hoặc MST).".to_string());
    }

    let seller_address = get_tag_value(seller_node, &["DChi", "dchi", "Address", "DiaChi"]);
    let buyer_tax = get_tag_value(buyer_node, &["MST", "mst", "TaxCode"]);
    let buyer_name = get_tag_value(buyer_node, &["Ten", "ten", "Name", "BuyerName"]);
    let buyer_address = get_tag_value(buyer_node, &["DChi", "dchi", "Address", "DiaChi"]);

    let mut lookup_url = get_tag_value(
        core_xml,
        &[
            "UrlTraCuu",
            "urltracuu",
            "LinkTraCuu",
            "TrangTraCuu",
            "TrCuu",
            "trcuu",
            "TrangThuVien",
            "URL",
            "url",
        ],
    );
    let mut lookup_code = get_tag_value(
        core_xml,
        &[
            "MaTraCuu",
            "matracuu",
            "MTCuu",
            "mtcuu",
            "MaBaoMat",
            "MaSoBiMat",
            "SecretCode",
            "Macqt",
            "macqt",
            "MDCQThue",
            "mdcqthue",
        ],
    );

    if lookup_url.is_empty() || lookup_code.is_empty() {
        for block in find_all_tag_inners(core_xml, "TTin") {
            let ttruong = get_tag_value(block, &["TTruong", "ttruong"]).to_lowercase();
            let dlieu = get_tag_value(block, &["DLieu", "dlieu"]);
            if !ttruong.is_empty() && !dlieu.is_empty() {
                if lookup_url.is_empty()
                    && (ttruong.contains("url")
                        || ttruong.contains("tracuu")
                        || ttruong.contains("link")
                        || ttruong.contains("website"))
                    && (dlieu.starts_with("http") || dlieu.contains(".vn") || dlieu.contains(".com"))
                {
                    lookup_url = dlieu.clone();
                }
                if lookup_code.is_empty()
                    && (ttruong.contains("matracuu")
                        || ttruong.contains("mabaomat")
                        || ttruong.contains("secret")
                        || ttruong == "mtcuu")
                {
                    lookup_code = dlieu;
                }
            }
        }
    }

    if !lookup_url.is_empty() && !lookup_url.starts_with("http") {
        lookup_url = format!("https://{}", lookup_url);
    }

    let ttoan = get_section(
        core_xml,
        &["TToan", "ttoan", "TongHop", "tonghop", "Payment", "Total"],
    );
    let total_amount_tags = [
        "TgTTToan",
        "tgtttoan",
        "TotalAmount",
        "totalAmount",
        "TTToan",
        "tttoan",
        "TongTienThanhToan",
        "tongtienthanhtoan",
        "SoTienThanhToan",
        "sotienthanhtoan",
        "SoTienBangSo",
    ];
    let raw_total = {
        let a = get_tag_value(ttoan, &total_amount_tags);
        if a.is_empty() {
            get_tag_value(core_xml, &total_amount_tags)
        } else {
            a
        }
    };
    let mut total_amount = parse_vn_number(&raw_total);

    let before_tax_tags = [
        "TgTCThue",
        "tgtcthue",
        "TotalBeforeTax",
        "totalBeforeTax",
        "TgThTien",
        "tgtthtien",
        "thtien",
        "TongTienChuaThue",
        "tongtienchuathue",
    ];
    let raw_before = {
        let a = get_tag_value(ttoan, &before_tax_tags);
        if a.is_empty() {
            get_tag_value(core_xml, &before_tax_tags)
        } else {
            a
        }
    };
    let mut total_before_tax = parse_vn_number(&raw_before);

    let tax_amount_tags = [
        "TgTThue",
        "tgtthue",
        "TaxAmount",
        "taxAmount",
        "TienThue",
        "tienthue",
        "TongTienThue",
        "tongtienthue",
    ];
    let raw_tax = {
        let a = get_tag_value(ttoan, &tax_amount_tags);
        if a.is_empty() {
            get_tag_value(core_xml, &tax_amount_tags)
        } else {
            a
        }
    };
    let mut tax_amount = parse_vn_number(&raw_tax);

    if total_amount <= 0.0 && (total_before_tax > 0.0 || tax_amount > 0.0) {
        total_amount = total_before_tax + tax_amount;
    }

    let mccqt = {
        let m = get_tag_value(
            core_xml,
            &["MCCQT", "mccqt", "MaCQT", "macqt", "MDCQThue", "mdcqthue"],
        );
        if !m.is_empty() {
            m
        } else {
            get_tag_value(
                xml_str,
                &["MCCQT", "mccqt", "MaCQT", "macqt", "MDCQThue", "mdcqthue"],
            )
        }
    };
    let payment_method = {
        let a = get_tag_value(ttoan, &["HTTT", "httt", "PaymentMethod", "HThucTT"]);
        if !a.is_empty() {
            a
        } else {
            let b = get_tag_value(core_xml, &["HTTT", "httt", "PaymentMethod"]);
            if !b.is_empty() {
                b
            } else {
                "TM/CK".to_string()
            }
        }
    };

    let mut invoice_type_name =
        get_tag_value(core_xml, &["THDon", "thdon", "InvoiceName", "TenHDon"]);
    if invoice_type_name.is_empty() {
        invoice_type_name = if series.starts_with('1') {
            "Hóa đơn giá trị gia tăng (1C...)".to_string()
        } else if series.starts_with('2') {
            "Hóa đơn bán hàng (2C...)".to_string()
        } else if series.starts_with('M') {
            "Hóa đơn khởi tạo từ máy tính tiền (NĐ 123)".to_string()
        } else {
            "Hóa đơn giá trị gia tăng".to_string()
        };
    }

    let process_status = if series.starts_with('M') {
        "Hóa đơn khởi tạo từ máy tính tiền".to_string()
    } else if !mccqt.is_empty() {
        "Đã cấp mã CQT (Hợp lệ)".to_string()
    } else if series.contains('K') {
        "Hóa đơn không có mã của CQT".to_string()
    } else {
        "Đã tiếp nhận vào hệ thống CQT".to_string()
    };

    let date = get_tag_value(
        core_xml,
        &["NLap", "nlap", "IssueDate", "InvoiceDate", "NgayLap"],
    );

    let dshhdvu = {
        let s = get_section(core_xml, &["DSHHDVu", "dshhdvu", "InvoiceLines"]);
        if s.is_empty() {
            core_xml
        } else {
            s
        }
    };

    let mut item_blocks = find_all_tag_inners(dshhdvu, "HHDVu");
    if item_blocks.is_empty() {
        item_blocks = find_all_tag_inners(dshhdvu, "hhdvu");
    }
    if item_blocks.is_empty() {
        item_blocks = find_all_tag_inners(dshhdvu, "Item");
    }
    if item_blocks.is_empty() {
        item_blocks = find_all_tag_inners(dshhdvu, "InvoiceItem");
    }

    let mut items = Vec::with_capacity(item_blocks.len());
    for block in item_blocks {
        let name = get_tag_value(block, &["THHDVu", "thhdvu", "ItemName", "Ten"]);
        if name.is_empty() {
            continue;
        }
        let xml_stt = get_tag_value(
            block,
            &["STT", "stt", "STTDong", "sttdong", "LineNumber", "ItemNo"],
        );
        let item_stt = if xml_stt.is_empty() {
            (items.len() + 1).to_string()
        } else {
            xml_stt
        };

        let tax_rate_str = get_tag_value(block, &["TSuat", "tsuat", "TaxRate"]);
        let amount = parse_vn_number(&get_tag_value(block, &["ThTien", "thtien", "Amount"]));
        let qty = parse_vn_number(&get_tag_value(block, &["SLuong", "sluong", "Quantity"]));
        let mut price = parse_vn_number(&get_tag_value(block, &["DGia", "dgia", "UnitPrice"]));
        if price <= 0.0 && qty > 0.0 && amount > 0.0 {
            price = (amount / qty).round();
        }

        let mut calc_tax = parse_vn_number(&get_tag_value(
            block,
            &["TienThue", "tienthue", "TaxAmount", "TThue"],
        ));
        let upper_rate = tax_rate_str.to_uppercase();
        if !tax_rate_str.is_empty() && upper_rate != "KCT" && upper_rate != "KKKNT" {
            if let Some(parsed_rate) = parse_first_int(&tax_rate_str) {
                if calc_tax <= 0.0 {
                    calc_tax = (amount * (parsed_rate as f64 / 100.0)).round();
                }
            }
        }

        let raw_nature = {
            let v = get_tag_value(block, &["TChat", "tchat", "Nature", "ItemType"]);
            if v.is_empty() {
                "1".to_string()
            } else {
                v
            }
        };
        let lower_nature = raw_nature.to_lowercase();
        let nature = if raw_nature == "1" || lower_nature.contains("hàng") {
            "Hàng hóa, dịch vụ".to_string()
        } else if raw_nature == "2" || lower_nature.contains("khuyến") {
            "Khuyến mại".to_string()
        } else if raw_nature == "3" || lower_nature.contains("chiết") {
            "Chiết khấu".to_string()
        } else if raw_nature == "4"
            || lower_nature.contains("ghi chú")
            || lower_nature.contains("diễn giải")
        {
            "Ghi chú/Diễn giải".to_string()
        } else {
            raw_nature.clone()
        };

        let unit = {
            let u = get_tag_value(block, &["DVTinh", "dvtinh", "UnitName"]);
            if u.is_empty() {
                "Cái".to_string()
            } else {
                u
            }
        };
        let eff_qty = if qty == 0.0 { 1.0 } else { qty };
        let eff_amount = if amount == 0.0 { qty * price } else { amount };

        items.push(InvoiceItem {
            item_stt,
            name,
            nature,
            nature_raw: raw_nature,
            unit,
            qty: eff_qty,
            price,
            amount: eff_amount,
            tax_rate: tax_rate_str,
            tax_amount: calc_tax,
            number: number.clone(),
            series: series.clone(),
            date: date.clone(),
            seller_name: seller_name.clone(),
            seller_tax: seller_tax.clone(),
            buyer_name: buyer_name.clone(),
            buyer_tax: buyer_tax.clone(),
        });
    }

    if total_amount <= 0.0 && !items.is_empty() {
        let items_before: f64 = items.iter().map(|i| i.amount).sum();
        let items_tax: f64 = items.iter().map(|i| i.tax_amount).sum();
        if items_before > 0.0 {
            if total_before_tax <= 0.0 {
                total_before_tax = items_before;
            }
            if tax_amount <= 0.0 {
                tax_amount = items_tax;
            }
            total_amount = total_before_tax + tax_amount;
        }
    }

    Ok(Invoice {
        file_name,
        relative_path: rel_path,
        root_folder: resolved_root,
        source_path: source_path.to_string(),
        xml_content: if include_raw_xml {
            xml_str.to_string()
        } else {
            String::new()
        },
        lookup_url,
        lookup_code,
        series,
        number,
        date,
        seller_tax,
        seller_name,
        seller_address,
        buyer_tax,
        buyer_name,
        buyer_address,
        mccqt,
        payment_method,
        invoice_type_name,
        process_status,
        total_before_tax,
        tax_amount,
        total_amount,
        items,
    })
}

pub fn run_self_test() -> Result<(), String> {
    let sample_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<HDon>
  <DLHDon>
    <TTChung>
      <THDon>Hóa đơn giá trị gia tăng</THDon>
      <KHHDon>1C25TAA</KHHDon>
      <SHDon>00001234</SHDon>
      <NLap>2025-05-12</NLap>
    </TTChung>
    <NDHDon>
      <NBan><Ten>CÔNG TY TNHH CÔNG NGHỆ RUST VIỆT NAM</Ten><MST>0109998888</MST><DChi>Hà Nội</DChi></NBan>
      <NMua><Ten>CÔNG TY CP KẾ TOÁN SỐ</Ten><MST>0301112222</MST><DChi>TP.HCM</DChi></NMua>
      <DSHHDVu>
        <HHDVu>
          <STT>3</STT>
          <TChat>1</TChat>
          <THHDVu>Phần mềm kế toán TT78 &amp; NĐ123</THHDVu>
          <DVTinh>Gói</DVTinh>
          <SLuong>2</SLuong>
          <DGia>5000000</DGia>
          <ThTien>10000000</ThTien>
          <TSuat>8%</TSuat>
        </HHDVu>
      </DSHHDVu>
      <TToan>
        <TgTCThue>10000000</TgTCThue>
        <TgTThue>800000</TgTThue>
        <TgTTToan>10800000</TgTTToan>
        <HTTT>TM/CK</HTTT>
      </TToan>
    </NDHDon>
  </DLHDon>
  <MCCQT>00A1B2C3D4E5F6</MCCQT>
</HDon>"#;

    let start = Instant::now();
    let results: Vec<Result<Invoice, String>> = (0..1000)
        .into_par_iter()
        .map(|i| {
            let fname = format!("hd_{:04}.xml", i);
            parse_xml_invoice(sample_xml, &fname, &fname, "SelfTest")
        })
        .collect();

    let elapsed = start.elapsed();
    if results.len() != 1000 {
        return Err("Expected 1000 results".to_string());
    }
    let first = results[0].as_ref().map_err(|e| e.clone())?;
    if first.number != "00001234"
        || first.seller_tax != "0109998888"
        || (first.total_amount - 10_800_000.0).abs() > 0.01
    {
        return Err(format!("Unexpected invoice fields: {:?}", first.number));
    }
    if first.items.len() != 1
        || first.items[0].name != "Phần mềm kế toán TT78 & NĐ123"
        || first.items[0].item_stt != "3"
    {
        return Err(format!("Unexpected item decode: {:?}", first.items));
    }
    let key = compute_invoice_unique_key(&first.seller_tax, &first.series, &first.number);
    if key != "0109998888_1C25TAA_1234" {
        return Err(format!("Unexpected unique key: {}", key));
    }
    println!(
        "Benchmark: parsed 1,000 TT78 XML invoices in {:.2} ms across {} Rayon threads",
        elapsed.as_secs_f64() * 1000.0,
        rayon::current_num_threads()
    );
    Ok(())
}
