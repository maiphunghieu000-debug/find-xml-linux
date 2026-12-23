mod parser;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet};
use std::env;
use std::fs;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};
use tao::{
    dpi::LogicalSize,
    event::{Event, WindowEvent},
    event_loop::{ControlFlow, EventLoopBuilder},
    window::WindowBuilder,
};
use tiny_http::{Header, Method, Response, Server};
use wry::{DragDropEvent, WebContext, WebViewBuilder};

const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
const INDEX_HTML: &str = include_str!("../../index.html");
const PREFERRED_PORT: u16 = 47823;
const DEFAULT_PORTABLE_LOG_NAME: &str = "XMLInvoiceParser.log";

static PICKER_ACTIVE: AtomicBool = AtomicBool::new(false);
static NEXT_JOB_ID: AtomicU64 = AtomicU64::new(1);

/// Mapping of external CDN URLs used by index.html to local offline vendor paths inside AppImage.
const VENDOR_REPLACEMENTS: &[(&str, &str)] = &[
    (
        "https://code.jquery.com/jquery-3.6.0.min.js",
        "jquery-3.6.0.min.js",
    ),
    (
        "https://cdn.jsdelivr.net/npm/luckysheet/dist/plugins/css/pluginsCss.css",
        "luckysheet/plugins/css/pluginsCss.css",
    ),
    (
        "https://cdn.jsdelivr.net/npm/luckysheet/dist/plugins/plugins.css",
        "luckysheet/plugins/plugins.css",
    ),
    (
        "https://cdn.jsdelivr.net/npm/luckysheet/dist/css/luckysheet.css",
        "luckysheet/css/luckysheet.css",
    ),
    (
        "https://cdn.jsdelivr.net/npm/luckysheet/dist/assets/iconfont/iconfont.css",
        "luckysheet/assets/iconfont/iconfont.css",
    ),
    (
        "https://cdn.jsdelivr.net/npm/luckysheet/dist/plugins/js/plugin.js",
        "luckysheet/plugins/js/plugin.js",
    ),
    (
        "https://cdn.jsdelivr.net/npm/luckysheet/dist/luckysheet.umd.js",
        "luckysheet/luckysheet.umd.js",
    ),
    (
        "https://cdn.jsdelivr.net/npm/xlsx@0.18.5/dist/xlsx.full.min.js",
        "xlsx.full.min.js",
    ),
    (
        "https://cdn.jsdelivr.net/npm/sortablejs@1.15.0/Sortable.min.js",
        "Sortable.min.js",
    ),
    (
        "https://cdn.jsdelivr.net/npm/lucide@0.344.0/dist/umd/lucide.min.js",
        "lucide.min.js",
    ),
    ("https://cdn.tailwindcss.com", "tailwindcss.js"),
    (
        "https://fonts.googleapis.com/css2?family=Inter:wght@400;500;600;700&family=Roboto+Mono:wght@400;500;600&display=swap",
        "fonts.css",
    ),
];

#[derive(Debug)]
enum UserEvent {
    DroppedPaths(Vec<PathBuf>),
    DownloadFinished(String),
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ParsePathsRequest {
    paths: Vec<String>,
    #[serde(default)]
    existing_keys: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReadXmlRequest {
    source_path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PortableLogState {
    #[serde(default = "default_log_version")]
    version: u32,
    #[serde(default = "default_log_app")]
    app: String,
    #[serde(default)]
    updated_at: String,
    #[serde(default)]
    invoice_colors: Map<String, Value>,
    #[serde(default)]
    invoice_notes: Map<String, Value>,
    #[serde(default)]
    saved_presets: Map<String, Value>,
    #[serde(default)]
    active_preset_key: String,
    #[serde(default)]
    current_columns: Vec<Value>,
}

fn default_log_version() -> u32 {
    1
}

fn default_log_app() -> String {
    "XMLInvoiceParser".to_string()
}

impl PortableLogState {
    fn empty_now() -> Self {
        Self {
            version: 1,
            app: "XMLInvoiceParser".to_string(),
            updated_at: current_iso8601_utc(),
            invoice_colors: Map::new(),
            invoice_notes: Map::new(),
            saved_presets: Map::new(),
            active_preset_key: String::new(),
            current_columns: Vec::new(),
        }
    }
}

struct ScanJobEntry {
    progress: Arc<parser::ScanProgress>,
    result: Mutex<Option<parser::BatchScanResponse>>,
}

type ScanJobStore = Arc<Mutex<HashMap<u64, Arc<ScanJobEntry>>>>;

enum PickerResult {
    Selected(Vec<String>),
    Cancelled,
    Unavailable,
}

struct PickerGuard;

impl PickerGuard {
    fn try_acquire() -> Option<Self> {
        if PICKER_ACTIVE
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
        {
            Some(Self)
        } else {
            None
        }
    }
}

impl Drop for PickerGuard {
    fn drop(&mut self) {
        PICKER_ACTIVE.store(false, Ordering::SeqCst);
    }
}

/// Generates an ISO-8601 UTC timestamp (`YYYY-MM-DDTHH:MM:SS.nnnnnnnnn+00:00`) using pure std.
fn current_iso8601_utc() -> String {
    let dur = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let secs = dur.as_secs();
    let nanos = dur.subsec_nanos();
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let hour = rem / 3_600;
    let minute = (rem % 3_600) / 60;
    let second = rem % 60;

    // Howard Hinnant civil-from-days algorithm
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };

    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:09}+00:00",
        year, m, d, hour, minute, second, nanos
    )
}

/// Resolves the directory sitting directly next to the AppImage (or native executable).
fn resolve_portable_base_dir() -> PathBuf {
    if let Some(appimage) = env::var_os("APPIMAGE") {
        let p = PathBuf::from(appimage);
        if let Some(parent) = p.parent() {
            if parent.is_dir() {
                return parent.to_path_buf();
            }
        }
    }
    if let Ok(exe) = env::current_exe() {
        if let Some(parent) = exe.parent() {
            if parent.is_dir() {
                return parent.to_path_buf();
            }
        }
    }
    env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

fn looks_like_portable_log(path: &Path) -> bool {
    let Ok(text) = fs::read_to_string(path) else {
        return false;
    };
    let Ok(val) = serde_json::from_str::<Value>(&text) else {
        return false;
    };
    val.get("app")
        .and_then(|v| v.as_str())
        .map(|s| s == "XMLInvoiceParser")
        .unwrap_or(false)
}

/// Finds an existing compatible `.log` file next to the AppImage/executable,
/// or returns the target path `XMLInvoiceParser.log` in that same directory.
fn resolve_portable_log_path() -> PathBuf {
    let base_dir = resolve_portable_base_dir();
    let default_path = base_dir.join(DEFAULT_PORTABLE_LOG_NAME);
    if default_path.is_file() {
        return default_path;
    }

    // Check if there is a `.log` file named after the AppImage stem or any compatible `.log` in the same folder
    if let Some(appimage) = env::var_os("APPIMAGE") {
        let p = PathBuf::from(appimage);
        if let Some(stem) = p.file_stem().and_then(|s| s.to_str()) {
            let sibling = base_dir.join(format!("{}.log", stem));
            if sibling.is_file() && looks_like_portable_log(&sibling) {
                return sibling;
            }
        }
    }

    if let Ok(entries) = fs::read_dir(&base_dir) {
        let mut candidates: Vec<PathBuf> = entries
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| {
                p.is_file()
                    && p.extension()
                        .and_then(|e| e.to_str())
                        .map(|e| e.eq_ignore_ascii_case("log"))
                        .unwrap_or(false)
            })
            .collect();
        candidates.sort();
        for cand in candidates {
            if looks_like_portable_log(&cand) {
                return cand;
            }
        }
    }

    default_path
}

fn atomic_write_json(path: &Path, content: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let tmp_name = format!(
        ".{}.tmp.{}",
        path.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("XMLInvoiceParser.log"),
        std::process::id()
    );
    let tmp_path = path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join(tmp_name);
    fs::write(&tmp_path, content.as_bytes()).map_err(|e| format!("Lỗi ghi file tạm: {}", e))?;
    if let Err(rename_err) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        fs::write(path, content.as_bytes())
            .map_err(|e| format!("Lỗi ghi file log ({} / {}): {}", rename_err, path.display(), e))?;
    }
    Ok(())
}

/// Loads the portable `.log` file next to the AppImage, or automatically creates it if absent.
fn load_or_init_portable_state() -> (PathBuf, bool, PortableLogState) {
    let mut path = resolve_portable_log_path();
    if path.is_file() {
        if let Ok(raw) = fs::read_to_string(&path) {
            if let Ok(mut parsed) = serde_json::from_str::<PortableLogState>(&raw) {
                if parsed.version == 0 {
                    parsed.version = 1;
                }
                if parsed.app.is_empty() {
                    parsed.app = "XMLInvoiceParser".to_string();
                }
                return (path, true, parsed);
            }
        }
    }

    let empty = PortableLogState::empty_now();
    let serialized = serde_json::to_string_pretty(&empty).unwrap_or_else(|_| "{}".to_string());
    if atomic_write_json(&path, &serialized).is_err() {
        // Fallback to user data dir only if the AppImage directory is strictly read-only
        let fallback_dir = env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|| env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
            .unwrap_or_else(|| PathBuf::from("/tmp"))
            .join("xml-invoice-parser-rust");
        let _ = fs::create_dir_all(&fallback_dir);
        path = fallback_dir.join(DEFAULT_PORTABLE_LOG_NAME);
        let _ = atomic_write_json(&path, &serialized);
    }
    (path, false, empty)
}

fn save_portable_state(path: &Path, mut state: PortableLogState) -> Result<PortableLogState, String> {
    state.version = 1;
    state.app = "XMLInvoiceParser".to_string();
    state.updated_at = current_iso8601_utc();
    let pretty =
        serde_json::to_string_pretty(&state).map_err(|e| format!("Lỗi serialize log: {}", e))?;
    atomic_write_json(path, &pretty)?;
    Ok(state)
}

fn command_exists(name: &str) -> bool {
    if let Some(paths) = env::var_os("PATH") {
        for dir in env::split_paths(&paths) {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return true;
            }
        }
    }
    false
}

fn parse_newline_paths(stdout: &[u8]) -> Vec<String> {
    String::from_utf8_lossy(stdout)
        .lines()
        .map(|l| l.trim())
        .filter(|l| !l.is_empty())
        .map(|l| l.to_string())
        .collect()
}

/// Runs native Linux folder chooser strictly out-of-process so the tao/WebKitGTK main loop
/// NEVER blocks or triggers "Not Responding" on Zorin OS 18 / Ubuntu 24.04 (even with custom
/// file managers like OpenXplorer or slow XDG portals).
fn pick_folders_out_of_process() -> PickerResult {
    if command_exists("zenity") {
        let out = Command::new("zenity")
            .env("GTK_USE_PORTAL", "0")
            .env_remove("GDK_BACKEND")
            .args([
                "--file-selection",
                "--directory",
                "--multiple",
                "--separator=\n",
                "--title=Chọn thư mục chứa hóa đơn XML TT78/NĐ123",
            ])
            .output();
        if let Ok(o) = out {
            match o.status.code() {
                Some(0) => {
                    let paths = parse_newline_paths(&o.stdout);
                    if !paths.is_empty() {
                        return PickerResult::Selected(paths);
                    }
                    return PickerResult::Cancelled;
                }
                Some(1) | Some(5) => return PickerResult::Cancelled,
                _ => {}
            }
        }
    }

    if command_exists("kdialog") {
        let start_dir = env::var("HOME").unwrap_or_else(|_| ".".to_string());
        let out = Command::new("kdialog")
            .env_remove("GDK_BACKEND")
            .args([
                "--getexistingdirectory",
                &start_dir,
                "--title",
                "Chọn thư mục chứa hóa đơn XML TT78/NĐ123",
            ])
            .output();
        if let Ok(o) = out {
            match o.status.code() {
                Some(0) => {
                    let paths = parse_newline_paths(&o.stdout);
                    if !paths.is_empty() {
                        return PickerResult::Selected(paths);
                    }
                    return PickerResult::Cancelled;
                }
                Some(1) => return PickerResult::Cancelled,
                _ => {}
            }
        }
    }

    if command_exists("yad") {
        let out = Command::new("yad")
            .env("GTK_USE_PORTAL", "0")
            .env_remove("GDK_BACKEND")
            .args([
                "--file",
                "--directory",
                "--multiple",
                "--separator=\n",
                "--title=Chọn thư mục chứa hóa đơn XML TT78/NĐ123",
            ])
            .output();
        if let Ok(o) = out {
            match o.status.code() {
                Some(0) => {
                    let paths = parse_newline_paths(&o.stdout);
                    if !paths.is_empty() {
                        return PickerResult::Selected(paths);
                    }
                    return PickerResult::Cancelled;
                }
                Some(1) | Some(252) => return PickerResult::Cancelled,
                _ => {}
            }
        }
    }

    if command_exists("python3") {
        let py = r#"
import sys
try:
    import gi
    gi.require_version('Gtk', '3.0')
    from gi.repository import Gtk
    dlg = Gtk.FileChooserDialog(
        title='Chọn thư mục chứa hóa đơn XML TT78/NĐ123',
        action=Gtk.FileChooserAction.SELECT_FOLDER,
    )
    dlg.add_buttons(Gtk.STOCK_CANCEL, Gtk.ResponseType.CANCEL, Gtk.STOCK_OPEN, Gtk.ResponseType.OK)
    dlg.set_select_multiple(True)
    resp = dlg.run()
    if resp == Gtk.ResponseType.OK:
        for p in dlg.get_filenames():
            print(p)
        dlg.destroy()
        sys.exit(0)
    dlg.destroy()
    sys.exit(1)
except Exception:
    sys.exit(2)
"#;
        if let Ok(o) = Command::new("python3")
            .env("GTK_USE_PORTAL", "0")
            .env_remove("GDK_BACKEND")
            .args(["-c", py])
            .output()
        {
            match o.status.code() {
                Some(0) => {
                    let paths = parse_newline_paths(&o.stdout);
                    if !paths.is_empty() {
                        return PickerResult::Selected(paths);
                    }
                    return PickerResult::Cancelled;
                }
                Some(1) => return PickerResult::Cancelled,
                _ => {}
            }
        }
    }

    PickerResult::Unavailable
}

fn pick_files_out_of_process() -> PickerResult {
    if command_exists("zenity") {
        let out = Command::new("zenity")
            .env("GTK_USE_PORTAL", "0")
            .env_remove("GDK_BACKEND")
            .args([
                "--file-selection",
                "--multiple",
                "--separator=\n",
                "--title=Chọn file hóa đơn XML hoặc ZIP",
                "--file-filter=Hóa đơn XML / ZIP | *.xml *.XML *.zip *.ZIP",
                "--file-filter=Tất cả file | *",
            ])
            .output();
        if let Ok(o) = out {
            match o.status.code() {
                Some(0) => {
                    let paths = parse_newline_paths(&o.stdout);
                    if !paths.is_empty() {
                        return PickerResult::Selected(paths);
                    }
                    return PickerResult::Cancelled;
                }
                Some(1) | Some(5) => return PickerResult::Cancelled,
                _ => {}
            }
        }
    }

    if command_exists("kdialog") {
        let start_dir = env::var("HOME").unwrap_or_else(|_| ".".to_string());
        let out = Command::new("kdialog")
            .env_remove("GDK_BACKEND")
            .args([
                "--getopenfilename",
                &start_dir,
                "*.xml *.XML *.zip *.ZIP|Hóa đơn XML / ZIP",
                "--multiple",
                "--separate-output",
                "--title",
                "Chọn file hóa đơn XML hoặc ZIP",
            ])
            .output();
        if let Ok(o) = out {
            match o.status.code() {
                Some(0) => {
                    let paths = parse_newline_paths(&o.stdout);
                    if !paths.is_empty() {
                        return PickerResult::Selected(paths);
                    }
                    return PickerResult::Cancelled;
                }
                Some(1) => return PickerResult::Cancelled,
                _ => {}
            }
        }
    }

    if command_exists("yad") {
        let out = Command::new("yad")
            .env("GTK_USE_PORTAL", "0")
            .env_remove("GDK_BACKEND")
            .args([
                "--file",
                "--multiple",
                "--separator=\n",
                "--title=Chọn file hóa đơn XML hoặc ZIP",
                "--file-filter=Hóa đơn XML / ZIP | *.xml *.XML *.zip *.ZIP",
            ])
            .output();
        if let Ok(o) = out {
            match o.status.code() {
                Some(0) => {
                    let paths = parse_newline_paths(&o.stdout);
                    if !paths.is_empty() {
                        return PickerResult::Selected(paths);
                    }
                    return PickerResult::Cancelled;
                }
                Some(1) | Some(252) => return PickerResult::Cancelled,
                _ => {}
            }
        }
    }

    if command_exists("python3") {
        let py = r#"
import sys
try:
    import gi
    gi.require_version('Gtk', '3.0')
    from gi.repository import Gtk
    dlg = Gtk.FileChooserDialog(
        title='Chọn file hóa đơn XML hoặc ZIP',
        action=Gtk.FileChooserAction.OPEN,
    )
    dlg.add_buttons(Gtk.STOCK_CANCEL, Gtk.ResponseType.CANCEL, Gtk.STOCK_OPEN, Gtk.ResponseType.OK)
    dlg.set_select_multiple(True)
    flt = Gtk.FileFilter()
    flt.set_name('Hóa đơn XML / ZIP')
    for pat in ('*.xml', '*.XML', '*.zip', '*.ZIP'):
        flt.add_pattern(pat)
    dlg.add_filter(flt)
    resp = dlg.run()
    if resp == Gtk.ResponseType.OK:
        for p in dlg.get_filenames():
            print(p)
        dlg.destroy()
        sys.exit(0)
    dlg.destroy()
    sys.exit(1)
except Exception:
    sys.exit(2)
"#;
        if let Ok(o) = Command::new("python3")
            .env("GTK_USE_PORTAL", "0")
            .env_remove("GDK_BACKEND")
            .args(["-c", py])
            .output()
        {
            match o.status.code() {
                Some(0) => {
                    let paths = parse_newline_paths(&o.stdout);
                    if !paths.is_empty() {
                        return PickerResult::Selected(paths);
                    }
                    return PickerResult::Cancelled;
                }
                Some(1) => return PickerResult::Cancelled,
                _ => {}
            }
        }
    }

    PickerResult::Unavailable
}

fn resolve_vendor_dir() -> Option<PathBuf> {
    if let Some(explicit) = env::var_os("XML_PARSER_VENDOR_DIR") {
        let p = PathBuf::from(explicit);
        if p.is_dir() {
            return Some(p);
        }
    }
    if let Some(appdir) = env::var_os("APPDIR") {
        let p = PathBuf::from(appdir).join("usr/share/xml-invoice-parser/vendor");
        if p.is_dir() {
            return Some(p);
        }
    }
    if let Ok(exe) = env::current_exe() {
        if let Some(bin_dir) = exe.parent() {
            let candidates = [
                bin_dir.join("../share/xml-invoice-parser/vendor"),
                bin_dir.join("vendor"),
            ];
            for c in candidates {
                if c.is_dir() {
                    return Some(c);
                }
            }
        }
    }
    None
}

fn render_html_for_desktop(vendor_dir: Option<&Path>) -> (String, usize) {
    let Some(vdir) = vendor_dir else {
        return (INDEX_HTML.to_string(), 0);
    };

    let mut html = INDEX_HTML.to_string();
    let mut rewritten = 0usize;

    for &(cdn_url, rel_path) in VENDOR_REPLACEMENTS {
        let local_file = vdir.join(rel_path);
        if local_file.is_file() {
            if let Ok(meta) = fs::metadata(&local_file) {
                if meta.len() > 0 && html.contains(cdn_url) {
                    html = html.replace(cdn_url, &format!("/vendor/{}", rel_path));
                    rewritten += 1;
                }
            }
        }
    }

    (html, rewritten)
}

fn sanitize_vendor_subpath(rel: &str) -> Option<PathBuf> {
    let mut clean = PathBuf::new();
    for comp in Path::new(rel).components() {
        match comp {
            Component::Normal(part) => clean.push(part),
            Component::CurDir => {}
            _ => return None,
        }
    }
    if clean.as_os_str().is_empty() {
        None
    } else {
        Some(clean)
    }
}

fn content_type_for_path(path: &Path) -> &'static [u8] {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "js" => b"application/javascript; charset=utf-8",
        "css" => b"text/css; charset=utf-8",
        "woff2" => b"font/woff2",
        "woff" => b"font/woff",
        "ttf" => b"font/ttf",
        "eot" => b"application/vnd.ms-fontobject",
        "svg" => b"image/svg+xml",
        "png" => b"image/png",
        "gif" => b"image/gif",
        "ico" => b"image/x-icon",
        "json" => b"application/json; charset=utf-8",
        _ => b"application/octet-stream",
    }
}

fn resolve_webview_data_dir() -> PathBuf {
    let base = env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
        .unwrap_or_else(|| PathBuf::from("/tmp"));
    let dir = base.join("xml-invoice-parser-rust").join("webview");
    let _ = fs::create_dir_all(&dir);
    dir
}

fn resolve_downloads_dir() -> PathBuf {
    let base = env::var_os("XDG_DOWNLOAD_DIR")
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|h| PathBuf::from(h).join("Downloads")))
        .unwrap_or_else(|| PathBuf::from("/tmp"));
    let _ = fs::create_dir_all(&base);
    base
}

fn make_unique_path(dir: &Path, suggested_name: &str) -> PathBuf {
    let clean_name = Path::new(suggested_name)
        .file_name()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("HoaDon_Export.xlsx");

    let candidate = dir.join(clean_name);
    if !candidate.exists() {
        return candidate;
    }

    let stem = Path::new(clean_name)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("HoaDon_Export");
    let ext = Path::new(clean_name)
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("");

    for i in 1..10_000 {
        let next_name = if ext.is_empty() {
            format!("{} ({})", stem, i)
        } else {
            format!("{} ({}).{}", stem, i, ext)
        };
        let next = dir.join(next_name);
        if !next.exists() {
            return next;
        }
    }
    candidate
}

fn parse_query_job_id(full_url: &str) -> Option<u64> {
    let (_, query) = full_url.split_once('?')?;
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            if k == "jobId" {
                return v.parse::<u64>().ok();
            }
        }
    }
    None
}

fn install_desktop_shortcut() -> Result<(), String> {
    let appimage_path = env::var("APPIMAGE").map_err(|_| {
        "Lệnh --install-desktop chỉ chạy khi mở trực tiếp từ file .AppImage.".to_string()
    })?;
    let home = env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or_else(|| "Không xác định được thư mục HOME.".to_string())?;
    let apps_dir = home.join(".local/share/applications");
    let icons_dir = home.join(".local/share/icons/hicolor/256x256/apps");
    fs::create_dir_all(&apps_dir).map_err(|e| e.to_string())?;
    fs::create_dir_all(&icons_dir).map_err(|e| e.to_string())?;

    if let Some(appdir) = env::var_os("APPDIR") {
        let src_icon = PathBuf::from(appdir).join("xml-invoice-parser-rust.png");
        if src_icon.is_file() {
            let _ = fs::copy(&src_icon, icons_dir.join("xml-invoice-parser-rust.png"));
        }
    }

    let desktop_entry = format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name=Trình Bóc Tách Hóa Đơn XML TT78\n\
         GenericName=Vietnamese Electronic Invoice Parser\n\
         Comment=Phần mềm bóc tách hóa đơn điện tử XML TT78/NĐ123 (Native Rust Ubuntu 24.04 / Zorin 18)\n\
         Exec=\"{}\" %F\n\
         Icon=xml-invoice-parser-rust\n\
         Terminal=false\n\
         Categories=Office;Finance;Utility;\n\
         MimeType=application/xml;text/xml;application/zip;\n\
         StartupWMClass=xml-invoice-parser-rust\n",
        appimage_path
    );
    let desktop_path = apps_dir.join("xml-invoice-parser-rust.desktop");
    fs::write(&desktop_path, desktop_entry).map_err(|e| e.to_string())?;
    println!(
        "✅ Đã cài lối tắt vào menu Applications: {}",
        desktop_path.display()
    );
    Ok(())
}

fn start_embedded_rust_server(
    initial_paths: Vec<String>,
    vendor_dir: Option<PathBuf>,
    portable_log_path: PathBuf,
    portable_existed: bool,
) -> Result<u16, String> {
    let server = Server::http(format!("127.0.0.1:{}", PREFERRED_PORT))
        .or_else(|_| Server::http("127.0.0.1:0"))
        .map_err(|e| format!("Failed to start embedded HTTP server: {}", e))?;

    let port = server
        .server_addr()
        .to_ip()
        .map(|a| a.port())
        .ok_or_else(|| "Failed to determine embedded server port".to_string())?;

    let (rendered_html, offline_assets_count) = render_html_for_desktop(vendor_dir.as_deref());
    let rendered_html_arc = Arc::new(rendered_html);
    let initial_paths_arc = Arc::new(initial_paths);
    let vendor_dir_arc = Arc::new(vendor_dir);
    let portable_path_arc = Arc::new(portable_log_path);
    let portable_io_lock = Arc::new(Mutex::new(()));
    let scan_jobs: ScanJobStore = Arc::new(Mutex::new(HashMap::new()));

    thread::spawn(move || {
        for mut request in server.incoming_requests() {
            let full_url = request.url().to_string();
            let url_path = full_url.split('?').next().unwrap_or("/").to_string();
            let method = request.method().clone();
            let initial_paths_clone = Arc::clone(&initial_paths_arc);
            let html_clone = Arc::clone(&rendered_html_arc);
            let vendor_clone = Arc::clone(&vendor_dir_arc);
            let portable_path_clone = Arc::clone(&portable_path_arc);
            let portable_lock_clone = Arc::clone(&portable_io_lock);
            let jobs_clone = Arc::clone(&scan_jobs);

            thread::spawn(move || match (method, url_path.as_str()) {
                (Method::Get, "/") | (Method::Get, "/index.html") => {
                    let header = Header::from_bytes(
                        &b"Content-Type"[..],
                        &b"text/html; charset=utf-8"[..],
                    )
                    .unwrap();
                    let resp = Response::from_string(html_clone.as_str()).with_header(header);
                    let _ = request.respond(resp);
                }
                (Method::Get, path) if path.starts_with("/vendor/") => {
                    let rel = &path["/vendor/".len()..];
                    if let (Some(vdir), Some(clean_rel)) =
                        (vendor_clone.as_ref().as_deref(), sanitize_vendor_subpath(rel))
                    {
                        let full = vdir.join(clean_rel);
                        if full.is_file() {
                            if let Ok(bytes) = fs::read(&full) {
                                let ct = Header::from_bytes(
                                    &b"Content-Type"[..],
                                    content_type_for_path(&full),
                                )
                                .unwrap();
                                let cc = Header::from_bytes(
                                    &b"Cache-Control"[..],
                                    &b"public, max-age=86400"[..],
                                )
                                .unwrap();
                                let resp = Response::from_data(bytes)
                                    .with_header(ct)
                                    .with_header(cc);
                                let _ = request.respond(resp);
                                return;
                            }
                        }
                    }
                    let resp = Response::from_string("Vendor Asset Not Found").with_status_code(404);
                    let _ = request.respond(resp);
                }
                (Method::Get, "/api/rust/info") => {
                    let body = serde_json::json!({
                        "engine": "rust-rayon-simd",
                        "platform": "ubuntu-24.04-native",
                        "version": APP_VERSION,
                        "threads": rayon::current_num_threads(),
                        "offlineAssets": offline_assets_count,
                        "portableLogPath": portable_path_clone.display().to_string(),
                        "portableLogExisted": portable_existed,
                        "initialPaths": *initial_paths_clone,
                    })
                    .to_string();
                    respond_json(request, 200, body);
                }
                (Method::Get, "/api/rust/portable-state") => {
                    let _guard = portable_lock_clone.lock();
                    let (resolved_path, existed, state) = load_or_init_portable_state();
                    let body = serde_json::json!({
                        "logPath": resolved_path.display().to_string(),
                        "existed": existed,
                        "state": state,
                    })
                    .to_string();
                    respond_json(request, 200, body);
                }
                (Method::Post, "/api/rust/portable-state") => {
                    let mut body_str = String::new();
                    let _ = request.as_reader().read_to_string(&mut body_str);
                    match serde_json::from_str::<PortableLogState>(&body_str) {
                        Ok(incoming) => {
                            let _guard = portable_lock_clone.lock();
                            match save_portable_state(&portable_path_clone, incoming) {
                                Ok(saved) => {
                                    let body = serde_json::json!({
                                        "ok": true,
                                        "logPath": portable_path_clone.display().to_string(),
                                        "updatedAt": saved.updated_at,
                                    })
                                    .to_string();
                                    respond_json(request, 200, body);
                                }
                                Err(e) => {
                                    respond_json(
                                        request,
                                        500,
                                        serde_json::json!({ "ok": false, "error": e }).to_string(),
                                    );
                                }
                            }
                        }
                        Err(e) => {
                            respond_json(
                                request,
                                400,
                                serde_json::json!({ "ok": false, "error": format!("JSON không hợp lệ: {}", e) })
                                    .to_string(),
                            );
                        }
                    }
                }
                (Method::Post, "/api/rust/pick-folder") => {
                    let Some(_guard) = PickerGuard::try_acquire() else {
                        respond_json(request, 200, r#"{"busy":true}"#.to_string());
                        return;
                    };
                    match pick_folders_out_of_process() {
                        PickerResult::Selected(paths) => {
                            let body = serde_json::json!({ "paths": paths }).to_string();
                            respond_json(request, 200, body);
                        }
                        PickerResult::Cancelled => {
                            respond_json(request, 200, r#"{"cancelled":true}"#.to_string());
                        }
                        PickerResult::Unavailable => {
                            respond_json(
                                request,
                                200,
                                r#"{"fallbackToWebInput":true}"#.to_string(),
                            );
                        }
                    }
                }
                (Method::Post, "/api/rust/pick-files") => {
                    let Some(_guard) = PickerGuard::try_acquire() else {
                        respond_json(request, 200, r#"{"busy":true}"#.to_string());
                        return;
                    };
                    match pick_files_out_of_process() {
                        PickerResult::Selected(paths) => {
                            let body = serde_json::json!({ "paths": paths }).to_string();
                            respond_json(request, 200, body);
                        }
                        PickerResult::Cancelled => {
                            respond_json(request, 200, r#"{"cancelled":true}"#.to_string());
                        }
                        PickerResult::Unavailable => {
                            respond_json(
                                request,
                                200,
                                r#"{"fallbackToWebInput":true}"#.to_string(),
                            );
                        }
                    }
                }
                (Method::Post, "/api/rust/start-scan") => {
                    let mut body_str = String::new();
                    let _ = request.as_reader().read_to_string(&mut body_str);
                    match serde_json::from_str::<ParsePathsRequest>(&body_str) {
                        Ok(req) => {
                            let paths: Vec<PathBuf> = req
                                .paths
                                .into_iter()
                                .map(PathBuf::from)
                                .filter(|p| p.exists())
                                .collect();
                            let existing_set: Option<HashSet<String>> = if req.existing_keys.is_empty()
                            {
                                None
                            } else {
                                Some(req.existing_keys.into_iter().collect())
                            };
                            let job_id = NEXT_JOB_ID.fetch_add(1, Ordering::SeqCst);
                            let entry = Arc::new(ScanJobEntry {
                                progress: Arc::new(parser::ScanProgress::new()),
                                result: Mutex::new(None),
                            });
                            if let Ok(mut map) = jobs_clone.lock() {
                                map.insert(job_id, Arc::clone(&entry));
                            }
                            let entry_worker = Arc::clone(&entry);
                            thread::spawn(move || {
                                let scan = parser::scan_paths_parallel_with_progress(
                                    &paths,
                                    existing_set.as_ref(),
                                    Some(&entry_worker.progress),
                                );
                                if let Ok(mut slot) = entry_worker.result.lock() {
                                    *slot = Some(scan);
                                }
                                entry_worker.progress.done.store(true, Ordering::Release);
                            });
                            let body = serde_json::json!({
                                "jobId": job_id,
                                "threads": rayon::current_num_threads(),
                            })
                            .to_string();
                            respond_json(request, 200, body);
                        }
                        Err(e) => {
                            respond_json(
                                request,
                                400,
                                serde_json::json!({ "error": format!("Invalid JSON: {}", e) })
                                    .to_string(),
                            );
                        }
                    }
                }
                (Method::Get, "/api/rust/scan-status") => {
                    let Some(job_id) = parse_query_job_id(&full_url) else {
                        respond_json(request, 400, r#"{"error":"Missing jobId"}"#.to_string());
                        return;
                    };
                    let entry_opt = jobs_clone.lock().ok().and_then(|m| m.get(&job_id).cloned());
                    let Some(entry) = entry_opt else {
                        respond_json(request, 404, r#"{"error":"Job not found"}"#.to_string());
                        return;
                    };
                    let phase = entry
                        .progress
                        .phase
                        .lock()
                        .map(|s| s.clone())
                        .unwrap_or_default();
                    let ready = entry.result.lock().map(|r| r.is_some()).unwrap_or(false);
                    let body = serde_json::json!({
                        "done": entry.progress.done.load(Ordering::Acquire) && ready,
                        "phase": phase,
                        "total": entry.progress.total_discovered.load(Ordering::Relaxed),
                        "processed": entry.progress.processed.load(Ordering::Relaxed),
                        "validCount": entry.progress.valid_count.load(Ordering::Relaxed),
                        "skippedCount": entry.progress.skipped_count.load(Ordering::Relaxed),
                        "errorCount": entry.progress.error_count.load(Ordering::Relaxed),
                        "threads": rayon::current_num_threads(),
                    })
                    .to_string();
                    respond_json(request, 200, body);
                }
                (Method::Get, "/api/rust/scan-result") => {
                    let Some(job_id) = parse_query_job_id(&full_url) else {
                        respond_json(request, 400, r#"{"error":"Missing jobId"}"#.to_string());
                        return;
                    };
                    let entry_opt = jobs_clone.lock().ok().and_then(|mut m| m.remove(&job_id));
                    let Some(entry) = entry_opt else {
                        respond_json(request, 404, r#"{"error":"Job result not found"}"#.to_string());
                        return;
                    };
                    let scan_opt = entry.result.lock().ok().and_then(|mut r| r.take());
                    match scan_opt {
                        Some(scan) => {
                            let body =
                                serde_json::to_string(&scan).unwrap_or_else(|_| "{}".to_string());
                            respond_json(request, 200, body);
                        }
                        None => {
                            respond_json(request, 202, r#"{"pending":true}"#.to_string());
                        }
                    }
                }
                (Method::Post, "/api/rust/parse-paths") => {
                    let mut body_str = String::new();
                    let _ = request.as_reader().read_to_string(&mut body_str);
                    match serde_json::from_str::<ParsePathsRequest>(&body_str) {
                        Ok(req) => {
                            let paths: Vec<PathBuf> = req
                                .paths
                                .into_iter()
                                .map(PathBuf::from)
                                .filter(|p| p.exists())
                                .collect();
                            let existing_set: Option<HashSet<String>> = if req.existing_keys.is_empty()
                            {
                                None
                            } else {
                                Some(req.existing_keys.into_iter().collect())
                            };
                            let scan = parser::scan_paths_parallel_with_progress(
                                &paths,
                                existing_set.as_ref(),
                                None,
                            );
                            let body =
                                serde_json::to_string(&scan).unwrap_or_else(|_| "{}".to_string());
                            respond_json(request, 200, body);
                        }
                        Err(e) => {
                            respond_json(
                                request,
                                400,
                                serde_json::json!({ "error": format!("Invalid JSON: {}", e) })
                                    .to_string(),
                            );
                        }
                    }
                }
                (Method::Post, "/api/rust/read-xml") => {
                    let mut body_str = String::new();
                    let _ = request.as_reader().read_to_string(&mut body_str);
                    match serde_json::from_str::<ReadXmlRequest>(&body_str) {
                        Ok(req) => match parser::read_xml_from_source(&req.source_path) {
                            Ok(xml_content) => {
                                let body = serde_json::json!({ "xmlContent": xml_content }).to_string();
                                respond_json(request, 200, body);
                            }
                            Err(e) => {
                                respond_json(
                                    request,
                                    404,
                                    serde_json::json!({ "error": e }).to_string(),
                                );
                            }
                        },
                        Err(e) => {
                            respond_json(
                                request,
                                400,
                                serde_json::json!({ "error": format!("Invalid JSON: {}", e) })
                                    .to_string(),
                            );
                        }
                    }
                }
                _ => {
                    let resp = Response::from_string("Not Found").with_status_code(404);
                    let _ = request.respond(resp);
                }
            });
        }
    });

    Ok(port)
}

fn respond_json(request: tiny_http::Request, status: u16, body: String) {
    let header = Header::from_bytes(&b"Content-Type"[..], &b"application/json; charset=utf-8"[..])
        .unwrap();
    let resp = Response::from_string(body)
        .with_status_code(status)
        .with_header(header);
    let _ = request.respond(resp);
}

fn check_offline_bundle() -> Result<(), String> {
    let vdir = resolve_vendor_dir()
        .ok_or_else(|| "Offline vendor directory not found inside AppDir/AppImage".to_string())?;
    let required_core = [
        "jquery-3.6.0.min.js",
        "tailwindcss.js",
        "lucide.min.js",
        "xlsx.full.min.js",
        "Sortable.min.js",
        "luckysheet/luckysheet.umd.js",
        "luckysheet/plugins/js/plugin.js",
        "luckysheet/css/luckysheet.css",
        "luckysheet/plugins/plugins.css",
        "luckysheet/plugins/css/pluginsCss.css",
        "luckysheet/assets/iconfont/iconfont.css",
    ];
    let mut missing = Vec::new();
    for rel in required_core {
        let p = vdir.join(rel);
        let ok = p.is_file() && fs::metadata(&p).map(|m| m.len() > 0).unwrap_or(false);
        if !ok {
            missing.push(rel);
        }
    }
    if !missing.is_empty() {
        return Err(format!(
            "Missing offline vendor assets: {}",
            missing.join(", ")
        ));
    }
    let (html, rewritten) = render_html_for_desktop(Some(&vdir));
    if rewritten < required_core.len() {
        return Err(format!(
            "Expected at least {} offline CDN rewrites, got {}",
            required_core.len(),
            rewritten
        ));
    }
    if !html.contains("/vendor/tailwindcss.js")
        || !html.contains("/vendor/luckysheet/luckysheet.umd.js")
    {
        return Err("Rendered offline HTML did not rewrite core CDN URLs".to_string());
    }
    println!(
        "OFFLINE-CHECK PASSED: {} assets bundled in {} ({} CDN links localized)",
        required_core.len(),
        vdir.display(),
        rewritten
    );
    Ok(())
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();

    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!(
            "xml-invoice-parser-rust {} — Trình Bóc Tách Hóa Đơn Điện Tử XML TT78/NĐ123 (Ubuntu 24.04 / Zorin 18 Native Rust • GPU UI • Portable .log)\n\n\
             Cách dùng:\n  \
             xml-invoice-parser-rust [THƯ_MỤC_HOẶC_FILE_XML_ZIP...]\n  \
             xml-invoice-parser-rust --install-desktop   Cài lối tắt vào menu Applications\n  \
             xml-invoice-parser-rust --version\n  \
             xml-invoice-parser-rust --self-test\n  \
             xml-invoice-parser-rust --check-offline",
            APP_VERSION
        );
        return;
    }

    if args.iter().any(|a| a == "--version" || a == "-V") {
        println!(
            "xml-invoice-parser-rust {} (Ubuntu 24.04 / Zorin 18 Native Desktop • GPU UI + Portable .log + Parallel Streaming Rayon SIMD)",
            APP_VERSION
        );
        return;
    }

    if args.iter().any(|a| a == "--install-desktop") {
        match install_desktop_shortcut() {
            Ok(()) => return,
            Err(e) => {
                eprintln!("ERROR: {}", e);
                std::process::exit(1);
            }
        }
    }

    if args.iter().any(|a| a == "--self-test") {
        match parser::run_self_test() {
            Ok(()) => {
                println!(
                    "SELF-TEST PASSED: XML Invoice Parser Rust v{} ({} Rayon threads, embedded UI {} bytes)",
                    APP_VERSION,
                    rayon::current_num_threads(),
                    INDEX_HTML.len()
                );
                return;
            }
            Err(e) => {
                eprintln!("SELF-TEST FAILED: {}", e);
                std::process::exit(1);
            }
        }
    }

    if args.iter().any(|a| a == "--check-offline") {
        match check_offline_bundle() {
            Ok(()) => return,
            Err(e) => {
                eprintln!("OFFLINE-CHECK FAILED: {}", e);
                std::process::exit(1);
            }
        }
    }

    let initial_paths: Vec<String> = args
        .into_iter()
        .filter(|a| !a.starts_with('-'))
        .filter(|p| Path::new(p).exists())
        .collect();

    // Auto-scan or auto-create XMLInvoiceParser.log right next to the AppImage/binary on launch
    let (portable_log_path, portable_existed, _) = load_or_init_portable_state();

    let vendor_dir = resolve_vendor_dir();
    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    let proxy_drop = event_loop.create_proxy();
    let proxy_dl = event_loop.create_proxy();

    let port = match start_embedded_rust_server(
        initial_paths,
        vendor_dir,
        portable_log_path,
        portable_existed,
    ) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("ERROR: {}", e);
            std::process::exit(1);
        }
    };

    let app_url = format!("http://127.0.0.1:{}/", port);

    let window = match WindowBuilder::new()
        .with_title("Trình Bóc Tách Hóa Đơn Điện Tử XML (TT78/NĐ123) — Ubuntu Native")
        .with_inner_size(LogicalSize::new(1360.0, 860.0))
        .with_min_inner_size(LogicalSize::new(900.0, 600.0))
        .build(&event_loop)
    {
        Ok(w) => w,
        Err(e) => {
            eprintln!("ERROR: Failed to create native Linux window: {}", e);
            std::process::exit(1);
        }
    };

    let data_dir = resolve_webview_data_dir();
    let mut web_context = WebContext::new(Some(data_dir));

    let builder = WebViewBuilder::with_web_context(&mut web_context)
        .with_initialization_script("window.__LINUX_RUST_DESKTOP__ = true;")
        .with_url(&app_url)
        .with_drag_drop_handler(move |event| {
            if let DragDropEvent::Drop { paths, .. } = event {
                if !paths.is_empty() {
                    let _ = proxy_drop.send_event(UserEvent::DroppedPaths(paths));
                    return true;
                }
            }
            false
        })
        .with_download_started_handler(|_url, path| {
            let downloads_dir = resolve_downloads_dir();
            let suggested = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("HoaDon_Export.xlsx")
                .to_string();
            *path = make_unique_path(&downloads_dir, &suggested);
            true
        })
        .with_download_completed_handler(move |_url, filepath, success| {
            if success {
                if let Some(p) = filepath {
                    let _ = proxy_dl.send_event(UserEvent::DownloadFinished(p.display().to_string()));
                }
            }
        });

    #[cfg(target_os = "linux")]
    let webview = {
        use tao::platform::unix::WindowExtUnix;
        use wry::WebViewBuilderExtUnix;
        let vbox = match window.default_vbox() {
            Some(v) => v,
            None => {
                eprintln!("ERROR: Failed to get GTK container box from tao window");
                std::process::exit(1);
            }
        };
        match builder.build_gtk(vbox) {
            Ok(wv) => wv,
            Err(e) => {
                eprintln!("ERROR: Failed to initialize WebKitGTK webview: {}", e);
                std::process::exit(1);
            }
        }
    };

    #[cfg(not(target_os = "linux"))]
    let webview = match builder.build(&window) {
        Ok(wv) => wv,
        Err(e) => {
            eprintln!("ERROR: Failed to initialize webview: {}", e);
            std::process::exit(1);
        }
    };

    event_loop.run(move |event, _, control_flow| {
        let _ = (&window, &web_context);
        *control_flow = ControlFlow::Wait;

        match event {
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => {
                *control_flow = ControlFlow::Exit;
            }
            Event::UserEvent(UserEvent::DroppedPaths(paths)) => {
                let path_strs: Vec<String> = paths
                    .into_iter()
                    .map(|p| p.to_string_lossy().into_owned())
                    .collect();
                if let Ok(json_arr) = serde_json::to_string(&path_strs) {
                    let js = format!(
                        "window.__rustLoadPaths && window.__rustLoadPaths({});",
                        json_arr
                    );
                    let _ = webview.evaluate_script(&js);
                }
            }
            Event::UserEvent(UserEvent::DownloadFinished(saved_path)) => {
                if let Ok(json_msg) =
                    serde_json::to_string(&format!("✅ Đã lưu file: {}", saved_path))
                {
                    let js = format!("typeof showToast === 'function' && showToast({});", json_msg);
                    let _ = webview.evaluate_script(&js);
                }
            }
            _ => {}
        }
    });
}
