use gtk::gdk;
use gtk::glib;
use klyro_core::extract_host;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::Read;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

const MAX_IN_FLIGHT: usize = 4;
const MAX_CACHE_ENTRIES: usize = 256;
const FAIL_TTL: Duration = Duration::from_secs(300);

fn is_public_ip(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(v4) => {
            let o = v4.octets();
            !(v4.is_private()
                || v4.is_loopback()
                || v4.is_link_local()
                || v4.is_broadcast()
                || v4.is_multicast()
                || v4.is_unspecified()
                || v4.is_documentation()
                // CGNAT 100.64.0.0/10
                || (o[0] == 100 && (64..=127).contains(&o[1]))
                // 0.0.0.0/8
                || o[0] == 0)
        }
        std::net::IpAddr::V6(v6) => {
            if let Some(mapped) = v6.to_ipv4_mapped() {
                return is_public_ip(std::net::IpAddr::V4(mapped));
            }
            let seg0 = v6.segments()[0];
            !(v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                // Unique local fc00::/7
                || (seg0 & 0xfe00) == 0xfc00
                // Link-local fe80::/10
                || (seg0 & 0xffc0) == 0xfe80)
        }
    }
}

/// Valida que a URL do favicon aponta apenas para HTTP(S) público (bloqueia SSRF para loopback/LAN/metadata).
fn is_safe_public_favicon_url(raw: &str) -> bool {
    use std::net::ToSocketAddrs;
    let Ok(parsed) = url::Url::parse(raw) else {
        return false;
    };
    let scheme = parsed.scheme();
    if scheme != "http" && scheme != "https" {
        return false;
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return false;
    }
    let Some(host) = parsed.host_str() else {
        return false;
    };
    let host_lower = host.trim_matches(['[', ']']).to_ascii_lowercase();
    if host_lower.is_empty()
        || host_lower == "localhost"
        || host_lower.ends_with(".localhost")
        || host_lower.ends_with(".local")
        || host_lower.ends_with(".internal")
    {
        return false;
    }
    if let Ok(ip) = host_lower.parse::<std::net::IpAddr>() {
        return is_public_ip(ip);
    }
    let port = parsed.port_or_known_default().unwrap_or(80);
    let Ok(addrs) = (host_lower.as_str(), port).to_socket_addrs() else {
        return false;
    };
    let mut saw_any = false;
    for addr in addrs {
        saw_any = true;
        if !is_public_ip(addr.ip()) {
            return false;
        }
    }
    saw_any
}

/// Cache em memória + disco para ícones reais dos sites (favicons) sem travar a UI.
pub struct FaviconCache {
    cache_dir: PathBuf,
    textures: HashMap<String, gdk::Texture>,
    in_flight: HashSet<String>,
    failed: HashMap<String, Instant>,
    tx: Sender<(String, String, Option<Vec<u8>>)>,
    rx: Receiver<(String, String, Option<Vec<u8>>)>,
}

impl FaviconCache {
    pub fn new(cache_root: &std::path::Path) -> Self {
        let cache_dir = cache_root.join("favicons");
        let _ = fs::create_dir_all(&cache_dir);
        let (tx, rx) = mpsc::channel();
        Self {
            cache_dir,
            textures: HashMap::new(),
            in_flight: HashSet::new(),
            failed: HashMap::new(),
            tx,
            rx,
        }
    }

    pub fn clear(&mut self) {
        self.textures.clear();
        self.failed.clear();
    }

    fn key_hash(key: &str) -> String {
        let mut h = DefaultHasher::new();
        key.hash(&mut h);
        format!("{:016x}", h.finish())
    }

    fn decode_texture(bytes: &[u8]) -> Option<gdk::Texture> {
        let glib_bytes = glib::Bytes::from(bytes);
        gdk::Texture::from_bytes(&glib_bytes).ok()
    }

    /// Determina a chave de cache (por host ou URL do ícone) e a URL candidata para download.
    pub fn key_for_tab(page_url: &str, favicon_url: Option<&str>) -> Option<(String, String)> {
        if let Some(ico) = favicon_url
            && (ico.starts_with("https://") || ico.starts_with("http://"))
        {
            let host = extract_host(page_url).unwrap_or_else(|| ico.to_string());
            return Some((host, ico.to_string()));
        }
        let parsed = url::Url::parse(page_url).ok()?;
        let scheme = parsed.scheme();
        if scheme != "http" && scheme != "https" {
            return None;
        }
        let host = parsed.host_str()?.to_ascii_lowercase();
        if host.is_empty() {
            return None;
        }
        let origin = match parsed.port() {
            Some(p) => format!("{scheme}://{host}:{p}"),
            None => format!("{scheme}://{host}"),
        };
        Some((host, format!("{origin}/favicon.ico")))
    }

    /// Retorna o ícone se já estiver pronto em memória/disco; senão dispara busca assíncrona limitada.
    pub fn get_or_fetch(&mut self, page_url: &str, favicon_url: Option<&str>) -> Option<gdk::Texture> {
        let (host_key, download_url) = Self::key_for_tab(page_url, favicon_url)?;
        if let Some(tex) = self.textures.get(&host_key) {
            return Some(tex.clone());
        }
        if self.in_flight.contains(&host_key) {
            return None;
        }
        if let Some(&failed_at) = self.failed.get(&download_url)
            && failed_at.elapsed() < FAIL_TTL
        {
            return None;
        }
        if self.in_flight.len() >= MAX_IN_FLIGHT {
            return None;
        }

        self.in_flight.insert(host_key.clone());
        let tx = self.tx.clone();
        let disk_path = self.cache_dir.join(Self::key_hash(&host_key));
        let host_bg = host_key.clone();
        let dl_bg = download_url.clone();
        std::thread::spawn(move || {
            // Tenta ler do disco fora da thread GTK.
            if let Ok(bytes) = fs::read(&disk_path)
                && bytes.len() >= 16
            {
                let _ = tx.send((host_bg, dl_bg, Some(bytes)));
                return;
            }

            let cfg = ureq::Agent::config_builder()
                .timeout_global(Some(Duration::from_secs(4)))
                .max_redirects(0)
                .build();
            let agent = ureq::Agent::new_with_config(cfg);

            let try_fetch = |start_url: &str| -> Option<Vec<u8>> {
                let mut current_url = start_url.to_string();
                for _hop in 0..4 {
                    if !is_safe_public_favicon_url(&current_url) {
                        return None;
                    }
                    let resp = agent
                        .get(&current_url)
                        .header("User-Agent", "Klyro/0.1")
                        .call()
                        .ok()?;
                    let status = resp.status().as_u16();
                    if matches!(status, 301 | 302 | 303 | 307 | 308) {
                        let loc = resp
                            .headers()
                            .get("location")
                            .and_then(|v| v.to_str().ok())?;
                        let next = url::Url::parse(&current_url)
                            .ok()?
                            .join(loc)
                            .ok()?
                            .to_string();
                        current_url = next;
                        continue;
                    }
                    if !(200..300).contains(&status) {
                        return None;
                    }
                    if let Some(ct) = resp
                        .headers()
                        .get("content-type")
                        .and_then(|v| v.to_str().ok())
                    {
                        let ct_l = ct.to_ascii_lowercase();
                        if ct_l.starts_with("text/")
                            || ct_l.contains("json")
                            || ct_l.contains("xml") && !ct_l.contains("svg")
                        {
                            return None;
                        }
                    }
                    let mut buf = Vec::new();
                    resp.into_body()
                        .into_reader()
                        .take(256 * 1024)
                        .read_to_end(&mut buf)
                        .ok()?;
                    if buf.len() < 16 {
                        return None;
                    }
                    // Evita salvar HTML de soft-404 como favicon.
                    let head = &buf[..buf.len().min(32)];
                    let head_str = String::from_utf8_lossy(head).to_ascii_lowercase();
                    if head_str.contains("<!doctype") || head_str.contains("<html") {
                        return None;
                    }
                    return Some(buf);
                }
                None
            };

            let data = try_fetch(&dl_bg).or_else(|| {
                let host_l = host_bg.to_ascii_lowercase();
                if host_l.ends_with(".local")
                    || host_l == "localhost"
                    || host_l.parse::<std::net::IpAddr>().is_ok()
                {
                    return None;
                }
                let fallback = format!("https://www.google.com/s2/favicons?domain={host_l}&sz=32");
                try_fetch(&fallback)
            });
            if let Some(ref bytes) = data {
                let tmp = disk_path.with_extension("tmp");
                if fs::write(&tmp, bytes).is_ok() {
                    let _ = fs::rename(&tmp, &disk_path);
                }
            }
            let _ = tx.send((host_bg, dl_bg, data));
        });

        None
    }

    /// Processa favicons baixados em background; retorna `true` se algum ícone novo chegou.
    pub fn poll_ready(&mut self) -> bool {
        let mut updated = false;
        while let Ok((host_key, download_url, data_opt)) = self.rx.try_recv() {
            self.in_flight.remove(&host_key);
            match data_opt.and_then(|b| Self::decode_texture(&b)) {
                Some(tex) => {
                    if self.textures.len() >= MAX_CACHE_ENTRIES {
                        self.textures.clear();
                    }
                    self.failed.remove(&download_url);
                    self.textures.insert(host_key, tex);
                    updated = true;
                }
                None => {
                    self.failed.insert(download_url, Instant::now());
                }
            }
        }
        updated
    }
}
