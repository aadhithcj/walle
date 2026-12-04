use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};

const CREATE_NO_WINDOW: u32 = 0x08000000;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DownloadStatus {
    pub active: bool,
    pub title: String,
    pub progress_pct: f32,
    pub detail: String,
    pub error: Option<String>,
}

impl Default for DownloadStatus {
    fn default() -> Self {
        Self {
            active: false,
            title: String::new(),
            progress_pct: 0.0,
            detail: String::new(),
            error: None,
        }
    }
}

pub fn find_ytdlp_executable(configured: Option<&str>) -> Option<PathBuf> {
    if let Some(p) = configured {
        let pb = PathBuf::from(p);
        if pb.is_file() {
            return Some(pb);
        }
    }
    if let Ok(path_var) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let cand = dir.join("yt-dlp.exe");
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    if let Some(home) = dirs::home_dir() {
        let scoop = home.join(r"scoop\shims\yt-dlp.exe");
        if scoop.is_file() {
            return Some(scoop);
        }
    }
    None
}

fn sanitize_filename(name: &str) -> String {
    let clean: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ' ') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let trimmed = clean.trim();
    if trimmed.is_empty() {
        "wallpaper".to_string()
    } else {
        trimmed.chars().take(64).collect()
    }
}

fn looks_like_direct_video_url(url: &str) -> bool {
    let lower = url.to_lowercase();
    let base = lower.split('?').next().unwrap_or(&lower);
    base.ends_with(".mp4")
        || base.ends_with(".webm")
        || base.ends_with(".mkv")
        || base.ends_with(".mov")
        || base.ends_with(".avi")
        || base.ends_with(".ogv")
}

const BROWSER_UA: &str =
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0 Safari/537.36";

// ---------- Page-link resolver ----------
//
// Turns a wallpaper *page* link (MotionBGs, MoeWalls, DesktopHut, ...) into a video
// file by looking only at what the page itself exposes: embedded <video>/<source>
// files, og:video tags, and plain download links. It never runs site scripts, so
// downloads a site hides behind a scripted button are out of reach by design.

struct PageVideo {
    url: String,
    title: String,
    height_hint: u32,
}

fn decode_entities(s: &str) -> String {
    s.replace("&amp;", "&")
        .replace("&#038;", "&")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&#8211;", "-")
        .replace("&#8217;", "'")
}

fn resolve_url(base: &str, rel: &str) -> Option<String> {
    let rel = rel.trim();
    if rel.is_empty() || rel.starts_with('#') || rel.starts_with("data:") || rel.starts_with("javascript:") {
        return None;
    }
    if rel.starts_with("http://") || rel.starts_with("https://") {
        return Some(rel.to_string());
    }
    let scheme_end = base.find("://")? + 3;
    let origin_end = base[scheme_end..]
        .find('/')
        .map(|i| scheme_end + i)
        .unwrap_or(base.len());
    if let Some(rest) = rel.strip_prefix("//") {
        return Some(format!("{}{}", &base[..scheme_end], rest));
    }
    if rel.starts_with('/') {
        return Some(format!("{}{}", &base[..origin_end], rel));
    }
    let base_path = base.split(['?', '#']).next().unwrap_or(base);
    let dir_end = base_path.rfind('/').filter(|&i| i >= origin_end).unwrap_or(base_path.len());
    Some(format!("{}/{}", &base_path[..dir_end], rel))
}

// Every value of href=, src=, content=, data-src=, quoted or not
fn attribute_values(html: &str) -> Vec<String> {
    let mut out = Vec::new();
    let lower = html.to_ascii_lowercase();
    for key in ["href=", "src=", "content=", "data-src=", "data-video="] {
        let mut from = 0;
        while let Some(pos) = lower[from..].find(key) {
            let start = from + pos + key.len();
            from = start;
            let bytes = html.as_bytes();
            if start >= bytes.len() {
                break;
            }
            let (open, close): (usize, &[u8]) = match bytes[start] {
                b'"' => (start + 1, b"\""),
                b'\'' => (start + 1, b"'"),
                _ => (start, b" >\t\n\r"),
            };
            let end = html[open..]
                .bytes()
                .position(|b| close.contains(&b))
                .map(|i| open + i)
                .unwrap_or(html.len());
            if end > open && end - open < 2048 {
                out.push(decode_entities(&html[open..end]));
            }
        }
    }
    out
}

fn meta_content(html: &str, property: &str) -> Option<String> {
    let lower = html.to_ascii_lowercase();
    let pos = lower.find(&format!("\"{}\"", property))?;
    let tag_start = lower[..pos].rfind('<')?;
    let tag_end = pos + lower[pos..].find('>')?;
    let tag = &html[tag_start..tag_end];
    let c = tag.to_ascii_lowercase().find("content=\"")? + 9;
    let e = tag[c..].find('"')? + c;
    Some(decode_entities(&tag[c..e]))
}

fn page_title(html: &str) -> Option<String> {
    let raw = meta_content(html, "og:title").or_else(|| {
        let lower = html.to_ascii_lowercase();
        let s = lower.find("<title")?;
        let s = s + lower[s..].find('>')? + 1;
        let e = s + lower[s..].find("</title>")?;
        Some(decode_entities(html[s..e].trim()))
    })?;
    // "Yin And Yang Live Wallpaper - MoeWalls" -> "Yin And Yang"
    let mut t = raw.split(" - ").next().unwrap_or(&raw).split(" | ").next().unwrap_or(&raw).to_string();
    for suffix in [" Live Wallpaper", " Animated Wallpaper", " Wallpaper"] {
        if let Some(stripped) = t.strip_suffix(suffix) {
            t = stripped.to_string();
        }
    }
    let t = t.trim().to_string();
    (!t.is_empty()).then_some(t)
}

// Rough vertical resolution implied by a link, so 4K links beat HD beat previews
fn height_hint(url: &str) -> u32 {
    let l = url.to_lowercase();
    let mut h = if l.contains("2160") || l.contains("3840") || l.contains("/4k") || l.contains("4k.") || l.contains("_4k") || l.contains("-4k") || l.contains("uhd") {
        2160
    } else if l.contains("1440") || l.contains("2560") || l.contains("2k") {
        1440
    } else if l.contains("1080") || l.contains("1920") || l.contains("fhd") || l.contains("/hd") || l.contains("_hd") || l.contains("-hd") {
        1080
    } else if l.contains("720") || l.contains("1280") {
        720
    } else if l.contains("540") || l.contains("960x") {
        540
    } else {
        800
    };
    if l.contains("preview") || l.contains("thumb") || l.contains("sample") {
        h = h.min(500);
    }
    h
}

fn is_download_link(url: &str) -> bool {
    let l = url.to_lowercase();
    let path = l.split('?').next().unwrap_or(&l);
    (path.contains("/dl/") || path.contains("/download"))
        && !path.ends_with(".js")
        && !path.ends_with(".css")
        && !path.ends_with(".png")
        && !path.ends_with(".jpg")
        && !path.ends_with(".svg")
}

// GET just far enough to see the headers; returns the final URL if it serves video
fn probe_video(url: &str, referer: &str) -> Option<(String, u64)> {
    let resp = ureq::get(url)
        .set("User-Agent", BROWSER_UA)
        .set("Referer", referer)
        .timeout(std::time::Duration::from_secs(12))
        .call()
        .ok()?;
    let ct = resp.header("Content-Type").unwrap_or("").to_lowercase();
    let disp = resp.header("Content-Disposition").unwrap_or("").to_lowercase();
    let is_video = ct.starts_with("video/")
        || (ct.contains("octet-stream") && looks_like_direct_video_url(&disp.replace('"', "")));
    if !is_video {
        return None;
    }
    let len = resp.header("Content-Length").and_then(|v| v.parse().ok()).unwrap_or(0);
    Some((resp.get_url().to_string(), len))
}

fn resolve_page_video(page_url: &str) -> Result<PageVideo, String> {
    let resp = ureq::get(page_url)
        .set("User-Agent", BROWSER_UA)
        .timeout(std::time::Duration::from_secs(15))
        .call()
        .map_err(|e| format!("Couldn't open that page: {e}"))?;
    let ct = resp.header("Content-Type").unwrap_or("").to_lowercase();
    if !ct.contains("html") {
        return Err("That link isn't a web page".to_string());
    }
    let mut html = String::new();
    resp.into_reader()
        .take(4 * 1024 * 1024)
        .read_to_string(&mut html)
        .map_err(|e| e.to_string())?;
    let base = page_url.to_string();

    let mut direct: Vec<String> = Vec::new();
    let mut downloads: Vec<String> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for v in attribute_values(&html)
        .into_iter()
        .chain(meta_content(&html, "og:video"))
        .chain(meta_content(&html, "og:video:url"))
    {
        let Some(abs) = resolve_url(&base, &v) else { continue };
        if !seen.insert(abs.clone()) {
            continue;
        }
        if looks_like_direct_video_url(&abs) {
            direct.push(abs);
        } else if is_download_link(&abs) {
            downloads.push(abs);
        }
    }

    // Plain download links usually lead to the full-quality file; confirm before trusting
    downloads.sort_by_key(|u| std::cmp::Reverse(height_hint(u)));
    let mut best: Option<(u32, u64, String)> = None;
    for link in downloads.iter().take(4) {
        if let Some((final_url, len)) = probe_video(link, &base) {
            let h = height_hint(link).max(height_hint(&final_url));
            if best.as_ref().map_or(true, |b| (h, len) > (b.0, b.1)) {
                best = Some((h, len, final_url));
            }
        }
    }
    for u in &direct {
        let h = height_hint(u);
        if best.as_ref().map_or(true, |b| h > b.0) {
            best = Some((h, 0, u.clone()));
        }
    }

    let (h, _, url) = best.ok_or_else(|| {
        "No video found on that page. Download it in your browser, then drag the file into WALLE."
            .to_string()
    })?;
    Ok(PageVideo {
        url,
        title: page_title(&html).unwrap_or_else(|| "Wallpaper".to_string()),
        height_hint: h,
    })
}

pub fn download_from_url(
    url: &str,
    title_hint: Option<&str>,
    dest_dir: &Path,
    ytdlp_path: Option<&Path>,
    progress: Arc<Mutex<DownloadStatus>>,
) -> Result<(PathBuf, String, String), String> {
    let label = title_hint
        .map(|s| s.to_string())
        .unwrap_or_else(|| "Remote wallpaper".to_string());

    {
        let mut st = progress.lock().unwrap();
        *st = DownloadStatus {
            active: true,
            title: label.clone(),
            progress_pct: 0.0,
            detail: "Connecting...".to_string(),
            error: None,
        };
    }

    let fail = |e: &String| {
        let mut st = progress.lock().unwrap();
        st.active = false;
        st.error = Some(e.clone());
    };

    if looks_like_direct_video_url(url) {
        let res = download_direct_http(url, &label, dest_dir, None, Arc::clone(&progress));
        if let Err(ref e) = res {
            fail(e);
        }
        return res.map(|p| (p, label, "url".to_string()));
    }

    progress.lock().unwrap().detail = "Looking for the video on that page...".to_string();
    let page_err = match resolve_page_video(url) {
        Ok(found) => {
            let title = title_hint.map(|s| s.to_string()).unwrap_or(found.title);
            {
                let mut st = progress.lock().unwrap();
                st.title = title.clone();
                if found.height_hint < 600 {
                    st.detail = "Only a preview-quality video is available on this page".to_string();
                }
            }
            let res = download_direct_http(&found.url, &title, dest_dir, Some(url), Arc::clone(&progress));
            if let Err(ref e) = res {
                fail(e);
            }
            return res.map(|p| (p, title, "page".to_string()));
        }
        Err(e) => e,
    };

    if let Some(ytdlp) = ytdlp_path {
        let res = download_with_ytdlp(ytdlp, url, &label, dest_dir, Arc::clone(&progress));
        if let Err(ref e) = res {
            fail(e);
        }
        return res.map(|(p, t)| (p, t, "yt-dlp".to_string()));
    }

    fail(&page_err);
    Err(page_err)
}

fn download_direct_http(
    url: &str,
    title: &str,
    dest_dir: &Path,
    referer: Option<&str>,
    progress: Arc<Mutex<DownloadStatus>>,
) -> Result<PathBuf, String> {
    // Connect/read timeouts instead of a whole-request cap, so large 4K files can finish
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(std::time::Duration::from_secs(15))
        .timeout_read(std::time::Duration::from_secs(30))
        .build();
    let mut req = agent.get(url).set("User-Agent", BROWSER_UA);
    // Many wallpaper hosts refuse hotlinked file requests without the page as referer
    if let Some(r) = referer {
        req = req.set("Referer", r);
    }
    let resp = req.call().map_err(|e| format!("Download failed: {e}"))?;

    let content_type = resp.header("Content-Type").unwrap_or("").to_lowercase();
    // Never save an HTML error or login page as a .mp4
    if content_type.starts_with("text/") || content_type.contains("html") || content_type.contains("json") {
        return Err("That link didn't return a video file".to_string());
    }
    let total_bytes: Option<u64> = resp
        .header("Content-Length")
        .and_then(|v| v.parse::<u64>().ok());

    let url_base = url.split('?').next().unwrap_or(url);
    let ext = Path::new(url_base)
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_lowercase())
        .filter(|e| matches!(e.as_str(), "mp4" | "webm" | "mkv" | "mov" | "avi" | "ogv"))
        .unwrap_or_else(|| {
            if content_type.contains("webm") {
                "webm".to_string()
            } else if content_type.contains("matroska") {
                "mkv".to_string()
            } else {
                "mp4".to_string()
            }
        });

    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let filename = format!("{}_{}.{}", sanitize_filename(title), ts, ext);
    let out_path = dest_dir.join(filename);
    let tmp_path = out_path.with_extension("part");

    let mut reader = resp.into_reader();
    let mut file = File::create(&tmp_path).map_err(|e| e.to_string())?;
    let mut buf = vec![0u8; 256 * 1024];
    let mut downloaded = 0u64;

    let copy_result = (|| -> Result<(), String> {
        loop {
            let n = reader.read(&mut buf).map_err(|e| e.to_string())?;
            if n == 0 {
                return Ok(());
            }
            file.write_all(&buf[..n]).map_err(|e| e.to_string())?;
            downloaded += n as u64;

            let mut st = progress.lock().unwrap();
            if let Some(tot) = total_bytes {
                st.progress_pct = ((downloaded as f64 / tot.max(1) as f64) * 100.0) as f32;
                st.detail = format!(
                    "{:.1} / {:.1} MB",
                    downloaded as f64 / 1_048_576.0,
                    tot as f64 / 1_048_576.0
                );
            } else {
                st.progress_pct = 50.0;
                st.detail = format!("{:.1} MB downloaded", downloaded as f64 / 1_048_576.0);
            }
        }
    })();
    drop(file);
    // Never leave half-written .part files behind in the wallpapers folder
    if let Err(e) = copy_result {
        let _ = fs::remove_file(&tmp_path);
        return Err(e);
    }
    if let Err(e) = fs::rename(&tmp_path, &out_path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(e.to_string());
    }

    let mut st = progress.lock().unwrap();
    st.active = false;
    st.progress_pct = 100.0;
    st.detail = "Complete".to_string();

    Ok(out_path)
}

fn download_with_ytdlp(
    ytdlp_exe: &Path,
    url: &str,
    _title_hint: &str,
    dest_dir: &Path,
    progress: Arc<Mutex<DownloadStatus>>,
) -> Result<(PathBuf, String), String> {
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let template = dest_dir.join(format!("yt_{}_%(title).50s.%(ext)s", ts));

    let mut child = Command::new(ytdlp_exe)
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        // stderr is never read; piping it would deadlock yt-dlp once the pipe buffer fills
        .stderr(Stdio::null())
        .arg("--newline")
        .arg("--no-playlist")
        .arg("-f")
        .arg("bestvideo[height<=2160][ext=mp4]+bestaudio[ext=m4a]/best[ext=mp4]/best")
        .arg("--merge-output-format")
        .arg("mp4")
        .arg("--print")
        .arg("after_move:filepath")
        .arg("-o")
        .arg(template.to_string_lossy().to_string())
        .arg(url)
        .spawn()
        .map_err(|e| format!("Failed to start yt-dlp: {e}"))?;

    let stdout = child.stdout.take().ok_or("Missing yt-dlp stdout")?;
    let reader = BufReader::new(stdout);
    let mut final_path: Option<PathBuf> = None;

    for line in reader.lines().map_while(Result::ok) {
        let trimmed = line.trim();
        if trimmed.contains("[download]") && trimmed.contains('%') {
            if let Some(pct_str) = trimmed
                .split_whitespace()
                .find(|tok| tok.ends_with('%'))
                .and_then(|tok| tok.strip_suffix('%'))
            {
                if let Ok(pct) = pct_str.parse::<f32>() {
                    let mut st = progress.lock().unwrap();
                    st.progress_pct = pct.clamp(0.0, 99.0);
                    st.detail = trimmed.to_string();
                }
            }
        } else if !trimmed.starts_with('[') && Path::new(trimmed).exists() {
            final_path = Some(PathBuf::from(trimmed));
        }
    }

    let status = child.wait().map_err(|e| e.to_string())?;
    if !status.success() {
        return Err("yt-dlp failed to download URL (verify link is supported)".to_string());
    }

    let saved = final_path.ok_or("yt-dlp finished but output path was not reported")?;
    let title = saved
        .file_stem()
        .map(|s| {
            let st = s.to_string_lossy().to_string();
            st.strip_prefix(&format!("yt_{}_", ts))
                .unwrap_or(&st)
                .to_string()
        })
        .unwrap_or_else(|| "Downloaded Wallpaper".to_string());

    let mut st = progress.lock().unwrap();
    st.active = false;
    st.progress_pct = 100.0;
    st.detail = "Complete".to_string();

    Ok((saved, title))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_relative_urls() {
        let base = "https://site.com/anime/some-page/";
        assert_eq!(resolve_url(base, "/dl/4k/1").unwrap(), "https://site.com/dl/4k/1");
        assert_eq!(resolve_url(base, "//cdn.site.com/a.mp4").unwrap(), "https://cdn.site.com/a.mp4");
        assert_eq!(resolve_url(base, "a.webm").unwrap(), "https://site.com/anime/some-page/a.webm");
        assert!(resolve_url(base, "#").is_none());
    }

    #[test]
    fn ranks_resolution_hints() {
        assert!(height_hint("/dl/4k/9281/") > height_hint("/dl/hd/9281/"));
        assert!(height_hint("/media/x.960x540.mp4") < height_hint("/dl/hd/1"));
        assert!(height_hint("/uploads/preview/x-preview.webm") < 600);
    }

    // Hits the network: cargo test -- --ignored
    #[test]
    #[ignore]
    fn live_wallpaper_pages() {
        let mb = resolve_page_video("https://motionbgs.com/yuji-itadori-crimson-strike").unwrap();
        println!("motionbgs -> {} ({}p) \"{}\"", mb.url, mb.height_hint, mb.title);
        assert!(mb.height_hint >= 2160);
        let moe = resolve_page_video("https://moewalls.com/abstract/yin-and-yang-2-live-wallpaper/").unwrap();
        println!("moewalls -> {} ({}p) \"{}\"", moe.url, moe.height_hint, moe.title);
        assert!(moe.url.ends_with(".webm"));
    }
}
