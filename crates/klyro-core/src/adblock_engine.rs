use crate::url_bar::extract_host;
use adblock::Engine;
use adblock::lists::{FilterSet, ParseOptions};
use adblock::request::Request;
use adblock::resources::{PermissionMask, Resource};
use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{Duration, SystemTime};

/// Nome do arquivo de recursos/scriptlets (`adblock-rust` JSON) dentro de `lists_dir`.
pub const DEFAULT_RESOURCES_FILENAME: &str = "resources.json";

/// URL de fallback para download de `resources.json` quando ainda não existe localmente.
pub const DEFAULT_RESOURCES_URL: &str =
    "https://raw.githubusercontent.com/brave/adblock-resources/master/dist/resources.json";

/// Listas públicas padrão (mesmo ecossistema do uBlock Origin / Brave Shields).
/// Os arquivos `ublock-*.txt` usam as builds compiladas (`uAssetsCDN/filters/*.min.txt`),
/// que já expandem todos os `!#include` (ex.: `filters-2020..2027.txt` e regras `+js(...)`).
pub const DEFAULT_FILTER_LISTS: &[(&str, &str)] = &[
    ("easylist.txt", "https://easylist.to/easylist/easylist.txt"),
    (
        "easyprivacy.txt",
        "https://easylist.to/easylist/easyprivacy.txt",
    ),
    (
        "ublock-filters.txt",
        "https://ublockorigin.github.io/uAssetsCDN/filters/filters.min.txt",
    ),
    (
        "ublock-privacy.txt",
        "https://ublockorigin.github.io/uAssetsCDN/filters/privacy.min.txt",
    ),
    (
        "ublock-unbreak.txt",
        "https://ublockorigin.github.io/uAssetsCDN/filters/unbreak.min.txt",
    ),
    (
        "ublock-quick-fixes.txt",
        "https://ublockorigin.github.io/uAssetsCDN/filters/quick-fixes.min.txt",
    ),
    (
        "ublock-badware.txt",
        "https://ublockorigin.github.io/uAssetsCDN/filters/badware.min.txt",
    ),
    (
        "peter-lowe.txt",
        "https://pgl.yoyo.org/adservers/serverlist.php?hostformat=adblockplus&showintro=0&mimetype=plaintext",
    ),
    (
        "urlhaus-malware.txt",
        "https://malware-filter.gitlab.io/malware-filter/urlhaus-filter-online.txt",
    ),
    (
        "phishing-army.txt",
        "https://phishing.army/download/phishing_army_blocklist_extended.txt",
    ),
];

/// Regras essenciais embutidas para cortar anúncios, rastreadores e telemetria
/// desde o primeiro milissegundo, mesmo antes de baixar listas externas.
const BUILTIN_RULES: &str = r#"
! Telemetria, anúncios e trackers comuns (economiza CPU no V8 e RAM)
||doubleclick.net^
||googlesyndication.com^
||googleadservices.com^
||google-analytics.com^
||googletagmanager.com^
||googletagservices.com^
||adservice.google.com^
||pagead2.googlesyndication.com^
||ads.youtube.com^
||youtube.com/api/stats/ads^
||youtube.com/pagead/^
||youtube.com/ptracking^
||youtube.com/get_midroll_info^
||static.doubleclick.net^
||connect.facebook.net/en_US/fbevents.js
||facebook.com/tr^
||analytics.tiktok.com^
||ads-twitter.com^
||static.ads-twitter.com^
||bat.bing.com^
||clarity.ms^
||hotjar.com^
||mixpanel.com^
||segment.io^
||cdn.segment.com^
||amplitude.com^
||sentry.io^
||taboola.com^
||outbrain.com^
||criteo.com^
||criteo.net^
||pubmatic.com^
||rubiconproject.com^
||adnxs.com^
||openx.net^
||casalemedia.com^
||amazon-adsystem.com^
||scorecardresearch.com^
||quantserve.com^
||moatads.com^
||advertising.com^
||popads.net^
||popcash.net^
||propellerads.com^
||zedo.com^
||trafficjunky.com^
||trafficjunky.net^
||etahub.com^
||exoclick.com^
||exosrv.com^
||realsrv.com^
||magsrv.com^
||juicyads.com^
||tsyndicate.com^
||tsnetwork.net^
||adtng.com^
||adtelligent.com^
||adsterra.com^
||highperformanceformat.com^
||effectivegatecpm.com^
||clickadu.com^
||hilltopads.net^
||a-ads.com^
||trafficstars.com^
||adsco.re^
||syndication.realsrv.com^
||a.adtng.com^
||static.trafficjunky.com^
||media.trafficjunky.net^
||flffetre.net^
||dzhjmp.com^
||srv272a.com^
||sffsdvc.com^
/_z/eyJjbGljayI6
/_x/aHR0c
/_xa/ads_batch
/_xa/tabinfo
||pornhub.com/_xa/
||pornhub.com/_xd/
||pornhub.com/front/index_ad^
pornhub.com##a[href*="/_z/"]
pornhub.com##a[href*="/_x/"]
pornhub.com##a[href*="a.adtng.com"]
pornhub.com##a[href*="trafficjunky"]
pornhub.com##iframe[src*="trafficjunky"]
pornhub.com##iframe[src*="adtng.com"]
pornhub.com##ins.adsbytrafficjunky
pornhub.com##.adsbytrafficjunky
pornhub.com##.ad-link
pornhub.com##.ad_box
pornhub.com##.ad_container
pornhub.com##div[class*="adsbytrafficjunky"]
pornhub.com##div:has(> ins.adsbytrafficjunky)
pornhub.com##div:has(> a[href*="/_z/"])
pornhub.com##div:has(> a[href*="a.adtng.com"])
||deployads.com^
||tags-cdn.deployads.com^
||myanimelist.net/ms/img/resources/pda/
||myanimelist.net/ms/u/
myanimelist.net##a[data-ga-click-type="hia"]
myanimelist.net##a[href^="/ms/u/"]
myanimelist.net##img[src^="/ms/img/resources/pda/"]
myanimelist.net##div:has(> a[href^="/ms/u/"])
myanimelist.net##[id^="ad-skin-"]
myanimelist.net##.ad-skin-side
myanimelist.net##.ad-skin-side-outer
myanimelist.net##.left_bottom_ad
myanimelist.net##.right_middle_ad
myanimelist.net##.right_top_ad
myanimelist.net##.mal-ad-unit
"#;

/// Seletores genéricos de baixo falso-positivo para colapsar containers de anúncio.
const GENERIC_AD_SELECTORS: &[&str] = &[
    "ins.adsbygoogle",
    "[id^=\"div-gpt-ad-\"]",
    "[id^=\"google_ads_iframe_\"]",
    "[data-ad-slot]",
    ".ad-skin-side",
    ".ad-skin-side-outer",
    "iframe[src*=\"doubleclick.net\"]",
    "iframe[src*=\"googlesyndication.com\"]",
    "iframe[src*=\"amazon-adsystem.com\"]",
];

/// Bloqueador nativo de rede baseado em `adblock-rust` (mesmo motor do Brave).
#[derive(Clone)]
pub struct AdblockEngine {
    engine: Arc<RwLock<Engine>>,
    enabled: Arc<AtomicBool>,
    allowlist: Arc<RwLock<BTreeSet<String>>>,
    total_blocked: Arc<AtomicU64>,
    rule_count: Arc<AtomicU64>,
}

impl AdblockEngine {
    pub fn new(
        lists_dir: &Path,
        enabled: bool,
        allowlist: BTreeSet<String>,
    ) -> Self {
        let normalized: BTreeSet<String> = allowlist
            .into_iter()
            .map(|h| h.to_ascii_lowercase())
            .collect();
        let (engine, count) = Self::build_engine(lists_dir);
        Self {
            engine: Arc::new(RwLock::new(engine)),
            enabled: Arc::new(AtomicBool::new(enabled)),
            allowlist: Arc::new(RwLock::new(normalized)),
            total_blocked: Arc::new(AtomicU64::new(0)),
            rule_count: Arc::new(AtomicU64::new(count)),
        }
    }

    fn build_engine(lists_dir: &Path) -> (Engine, u64) {
        let mut filter_set = FilterSet::new(false);
        let trusted_opts = ParseOptions {
            permissions: PermissionMask::from_bits(0b1111_1111),
            ..ParseOptions::default()
        };
        let untrusted_opts = ParseOptions::default();
        let mut count = 0u64;

        let builtin_count = BUILTIN_RULES
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('!'))
            .count() as u64;
        count += builtin_count;
        filter_set.add_filter_list(BUILTIN_RULES.to_string(), trusted_opts);

        // Carrega listas em ~/.local/share/klyro/adblock/ — listas padrão recebem permissões
        // confiáveis para scriptlets (`+js(...)`); arquivos `.txt` customizados ficam restritos.
        if let Ok(entries) = fs::read_dir(lists_dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().and_then(|e| e.to_str()) == Some("txt")
                    && let Ok(content) = fs::read_to_string(&path)
                {
                    let is_default = path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|name| DEFAULT_FILTER_LISTS.iter().any(|(f, _)| *f == name));
                    let opts = if is_default {
                        trusted_opts
                    } else {
                        untrusted_opts
                    };
                    count += content
                        .lines()
                        .filter(|l| {
                            let t = l.trim();
                            !t.is_empty() && !t.starts_with('!') && !t.starts_with('[')
                        })
                        .count() as u64;
                    filter_set.add_filter_list(content, opts);
                }
            }
        }

        let mut engine = Engine::new_with_filter_set(filter_set);

        let resources_path = lists_dir.join(DEFAULT_RESOURCES_FILENAME);
        if let Ok(raw) = fs::read_to_string(&resources_path) {
            match serde_json::from_str::<Vec<Resource>>(&raw) {
                Ok(resources) => {
                    tracing::info!(
                        "Adblock: carregados {} recursos/scriptlets de {}",
                        resources.len(),
                        resources_path.display()
                    );
                    engine.use_resources(resources);
                }
                Err(e) => {
                    tracing::warn!(
                        "Adblock: falha ao ler {} ({e})",
                        resources_path.display()
                    );
                }
            }
        }

        (engine, count)
    }

    pub fn reload_from_dir(&self, lists_dir: &Path) {
        let (new_engine, count) = Self::build_engine(lists_dir);
        *self.engine.write().unwrap_or_else(|e| e.into_inner()) = new_engine;
        self.rule_count.store(count, Ordering::Relaxed);
    }

    pub fn set_enabled(&self, enabled: bool) {
        self.enabled.store(enabled, Ordering::Relaxed);
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled.load(Ordering::Relaxed)
    }

    pub fn rule_count(&self) -> u64 {
        self.rule_count.load(Ordering::Relaxed)
    }

    pub fn total_blocked(&self) -> u64 {
        self.total_blocked.load(Ordering::Relaxed)
    }

    pub fn is_host_allowed(&self, host: &str) -> bool {
        let h = host.to_ascii_lowercase();
        let list = self.allowlist.read().unwrap_or_else(|e| e.into_inner());
        list.contains(&h)
    }

    pub fn set_allowlist(&self, list: BTreeSet<String>) {
        let normalized: BTreeSet<String> = list
            .into_iter()
            .map(|h| h.to_ascii_lowercase())
            .collect();
        *self.allowlist.write().unwrap_or_else(|e| e.into_inner()) = normalized;
    }

    pub fn toggle_host(&self, host: &str) -> bool {
        let h = host.to_ascii_lowercase();
        let mut list = self.allowlist.write().unwrap_or_else(|e| e.into_inner());
        if list.contains(&h) {
            list.remove(&h);
            false // voltou a bloquear
        } else {
            list.insert(h);
            true // adicionado à allowlist
        }
    }

    pub fn allowlist_snapshot(&self) -> BTreeSet<String> {
        self.allowlist.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn is_http_url(url: &str) -> bool {
        url.len() >= 8
            && (url[..7].eq_ignore_ascii_case("http://")
                || url[..8].eq_ignore_ascii_case("https://"))
    }

    /// Indica se alguma lista padrão está ausente ou mais velha que `max_age_hours`.
    pub fn needs_list_update(lists_dir: &Path, max_age_hours: u64) -> bool {
        let max_age = Duration::from_secs(max_age_hours.saturating_mul(3600));
        let now = SystemTime::now();
        for (filename, _) in DEFAULT_FILTER_LISTS {
            let path = lists_dir.join(filename);
            let Ok(meta) = fs::metadata(&path) else {
                return true;
            };
            if meta.len() < 256 {
                return true;
            }
            if let Ok(modified) = meta.modified()
                && let Ok(age) = now.duration_since(modified)
                && age > max_age
            {
                return true;
            }
        }
        false
    }

    /// Gera um script JS leve e idempotente que injeta CSS cosmético (`display: none !important`)
    /// com os seletores específicos do site (EasyList + uBlock Origin).
    pub fn cosmetic_js_for_url(&self, url: &str) -> Option<String> {
        if !self.is_enabled() {
            return None;
        }
        if !Self::is_http_url(url) {
            return None;
        }
        if let Some(host) = extract_host(url)
            && self.is_host_allowed(&host)
        {
            return None;
        }

        let resources = self
            .engine
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .url_cosmetic_resources(url);
        let mut selectors: Vec<&str> = resources
            .hide_selectors
            .iter()
            .map(|s| s.trim())
            .filter(|s| {
                !s.is_empty()
                    && s.len() < 512
                    && !s.contains(":-abp-")
                    && !s.contains(":has-text(")
                    && !s.contains(":xpath(")
            })
            .collect();
        if !resources.generichide {
            selectors.extend_from_slice(GENERIC_AD_SELECTORS);
        }
        if selectors.is_empty() {
            return None;
        }
        selectors.sort_unstable();
        selectors.dedup();

        // Agrupa em blocos de 25 seletores para que um seletor inválido não anule os demais.
        let mut css = String::new();
        for chunk in selectors.chunks(25) {
            css.push_str(&chunk.join(","));
            css.push_str("{display:none!important;}\n");
        }
        let css_json = serde_json::to_string(&css).ok()?;
        Some(format!(
            "(()=>{{const root=document.head||document.documentElement;if(!root)return;const id='klyro-cosmetic';let s=document.getElementById(id);if(!s){{s=document.createElement('style');s.id=id;root.appendChild(s);}}if(s.textContent!=={css_json}){{s.textContent={css_json};}}}})();"
        ))
    }

    /// Retorna o JavaScript dos scriptlets (`+js(...)`) do uBlock Origin / Brave para a URL,
    /// pronto para injeção no início do documento (logo após `<head...>`) antes dos scripts inline.
    pub fn scriptlet_js_for_url(&self, url: &str) -> Option<String> {
        if !self.is_enabled() || !Self::is_http_url(url) {
            return None;
        }
        if let Some(host) = extract_host(url)
            && self.is_host_allowed(&host)
        {
            return None;
        }

        let resources = self
            .engine
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .url_cosmetic_resources(url);
        let script = resources.injected_script;
        if script.trim().is_empty() {
            None
        } else {
            Some(script)
        }
    }

    /// Verifica se a requisição deve ser bloqueada *antes* do download e compilação no V8.
    pub fn should_block(&self, request_url: &str, source_url: &str, resource_type: &str) -> bool {
        if !self.is_enabled() {
            return false;
        }
        if !Self::is_http_url(request_url) {
            return false;
        }
        let check_url = if resource_type == "document" {
            request_url
        } else {
            source_url
        };
        if let Some(host) = extract_host(check_url)
            && self.is_host_allowed(&host)
        {
            return false;
        }

        let Ok(req) = Request::new(request_url, source_url, resource_type, "GET") else {
            return false;
        };
        let result = self
            .engine
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .check_network_request(&req);
        let matched = result.filter.is_some() && (result.exception.is_none() || result.important);
        if matched {
            self.total_blocked.fetch_add(1, Ordering::Relaxed);
            true
        } else {
            false
        }
    }

    pub fn record_blocked(&self, count: u64) {
        if count > 0 {
            self.total_blocked.fetch_add(count, Ordering::Relaxed);
        }
    }

    /// Indica se o corpo HTTP de uma resposta first-party do YouTube deve passar pelo
    /// filtro de stream `YoutubeJsonPruneStream` (equivalente ao `filterResponseData` /
    /// `replace=/"adPlacements"/"no_ads"/` do uBlock Origin no Firefox).
    pub fn should_filter_youtube_response(
        &self,
        request_url: &str,
        source_url: &str,
        resource_type: &str,
        mime_type: &str,
    ) -> bool {
        if !self.is_enabled() || !Self::is_http_url(request_url) {
            return false;
        }
        if !matches!(
            resource_type,
            "document" | "subdocument" | "xmlhttprequest" | "other"
        ) {
            return false;
        }
        let Some(req_host) = extract_host(request_url) else {
            return false;
        };
        if !is_youtube_page_host(&req_host) || self.is_host_allowed(&req_host) {
            return false;
        }
        if !source_url.is_empty()
            && let Some(src_host) = extract_host(source_url)
            && self.is_host_allowed(&src_host)
        {
            return false;
        }
        let mime = mime_type.trim().to_ascii_lowercase();
        if !mime.is_empty()
            && !mime.contains("html")
            && !mime.contains("json")
            && !mime.contains("text")
            && !mime.contains("javascript")
        {
            return false;
        }
        if matches!(resource_type, "document" | "subdocument") {
            return true;
        }
        let Ok(parsed) = url::Url::parse(request_url) else {
            return false;
        };
        let path = parsed.path();
        path.starts_with("/youtubei/v1/")
            || path.starts_with("/watch")
            || path.starts_with("/playlist")
            || path.starts_with("/live")
            || path.starts_with("/shorts")
            || path.starts_with("/embed")
    }
}

fn is_youtube_page_host(host: &str) -> bool {
    let h = host.to_ascii_lowercase();
    h == "youtube.com"
        || h.ends_with(".youtube.com")
        || h == "youtube-nocookie.com"
        || h.ends_with(".youtube-nocookie.com")
}

/// Pares `(needle, replacement)` de mesmo comprimento em bytes para neutralizar
/// os slots de anúncio in-stream do YouTube antes do V8 compilar/interpretar o JSON ou HTML,
/// sem alterar `Content-Length` nem tocar em `window.fetch` / `JSON.parse`.
const YT_PRUNE_PATTERNS: &[(&[u8], &[u8])] = &[
    (b"\"adPlacements\"", b"\"noPlacements\""),
    (b"\"playerAds\"", b"\"noPlayAds\""),
    (b"\"adSlots\"", b"\"noSlots\""),
    (
        b"\"adBreakHeartbeatParams\"",
        b"\"noBreakHeartbeatParams\"",
    ),
    (b"\\\"adPlacements\\\"", b"\\\"noPlacements\\\""),
    (b"\\\"playerAds\\\"", b"\\\"noPlayAds\\\""),
    (b"\\\"adSlots\\\"", b"\\\"noSlots\\\""),
    (
        b"\\\"adBreakHeartbeatParams\\\"",
        b"\\\"noBreakHeartbeatParams\\\"",
    ),
];

/// Filtro de stream incremental compatível com o contrato `CefResponseFilter::Filter`.
/// Mantém apenas sufixos parciais que possam cruzar fronteiras de chunks TCP/Mojo.
#[derive(Default)]
pub struct YoutubeJsonPruneStream {
    buf: Vec<u8>,
    overflow: bool,
}

impl YoutubeJsonPruneStream {
    pub fn new() -> Self {
        Self::default()
    }

    /// Processa um chunk de entrada (`Some(inp)`) ou flush de overflow/EOF (`None`),
    /// escrevendo em `data_out` e retornando `(in_read, out_written, need_more_data, replacements)`.
    pub fn process(
        &mut self,
        data_in: Option<&[u8]>,
        data_out: &mut [u8],
    ) -> (usize, usize, bool, u64) {
        let out_cap = data_out.len();
        if out_cap == 0 {
            return (0, 0, true, 0);
        }

        match data_in {
            Some(inp) if !inp.is_empty() => {
                let in_read = inp.len();
                self.buf.extend_from_slice(inp);
                let replaced = replace_yt_ad_keys_in_place(&mut self.buf);
                let keep_tail = trailing_partial_prefix_len(&self.buf);
                let emit_avail = self.buf.len().saturating_sub(keep_tail);
                let write_n = emit_avail.min(out_cap);
                if write_n > 0 {
                    data_out[..write_n].copy_from_slice(&self.buf[..write_n]);
                    self.buf.drain(..write_n);
                }
                self.overflow = write_n == out_cap && !self.buf.is_empty();
                (in_read, write_n, !self.buf.is_empty(), replaced)
            }
            _ => {
                if self.overflow {
                    let keep_tail = trailing_partial_prefix_len(&self.buf);
                    let emit_avail = self.buf.len().saturating_sub(keep_tail);
                    let write_n = emit_avail.min(out_cap);
                    if write_n > 0 {
                        data_out[..write_n].copy_from_slice(&self.buf[..write_n]);
                        self.buf.drain(..write_n);
                    }
                    self.overflow = write_n == out_cap && !self.buf.is_empty();
                    (0, write_n, !self.buf.is_empty(), 0)
                } else {
                    // `Drain(true)` no EOF da resposta HTTP: descarrega qualquer sufixo retido.
                    let write_n = self.buf.len().min(out_cap);
                    if write_n > 0 {
                        data_out[..write_n].copy_from_slice(&self.buf[..write_n]);
                        self.buf.drain(..write_n);
                    }
                    (0, write_n, !self.buf.is_empty(), 0)
                }
            }
        }
    }
}

fn replace_yt_ad_keys_in_place(buf: &mut [u8]) -> u64 {
    let len = buf.len();
    if len < 9 {
        return 0;
    }
    let mut replaced = 0u64;
    let mut i = 0usize;
    while i + 9 <= len {
        let b = buf[i];
        if b == b'"' || b == b'\\' {
            let rem = len - i;
            let mut matched_len = 0usize;
            for &(needle, repl) in YT_PRUNE_PATTERNS {
                debug_assert_eq!(needle.len(), repl.len());
                let nlen = needle.len();
                if rem >= nlen && &buf[i..i + nlen] == needle {
                    buf[i..i + nlen].copy_from_slice(repl);
                    replaced += 1;
                    matched_len = nlen;
                    break;
                }
            }
            if matched_len > 0 {
                i += matched_len;
                continue;
            }
        }
        i += 1;
    }
    replaced
}

fn trailing_partial_prefix_len(buf: &[u8]) -> usize {
    let len = buf.len();
    if len == 0 {
        return 0;
    }
    let max_k = 25.min(len);
    for k in (1..=max_k).rev() {
        let tail = &buf[len - k..];
        if (tail[0] == b'"' || tail[0] == b'\\')
            && YT_PRUNE_PATTERNS
                .iter()
                .any(|(needle, _)| needle.len() > k && &needle[..k] == tail)
        {
            return k;
        }
    }
    0
}

/// Limite máximo de bytes HTML armazenados enquanto procura o primeiro `<head...>`.
const SCRIPTLET_HEAD_SCAN_LIMIT: usize = 64 * 1024;

/// Filtro de stream incremental compatível com `CefResponseFilter::Filter` que
/// injeta `<script>{scriptlet_js}</script>` imediatamente após a primeira tag
/// `<head...>` do HTML, garantindo que `+js(acs, ...)` e `+js(rmnt, ...)` executem
/// antes dos scripts inline da página.
pub struct HtmlScriptletInjectStream {
    scriptlet_js: Option<String>,
    scan_buf: Vec<u8>,
    out_buf: Vec<u8>,
    out_pos: usize,
    done_scanning: bool,
}

impl HtmlScriptletInjectStream {
    pub fn new(scriptlet_js: String) -> Self {
        Self {
            scriptlet_js: if scriptlet_js.trim().is_empty() {
                None
            } else {
                Some(scriptlet_js)
            },
            scan_buf: Vec::new(),
            out_buf: Vec::new(),
            out_pos: 0,
            done_scanning: false,
        }
    }

    fn flush_out(&mut self, data_out: &mut [u8]) -> usize {
        let avail = self.out_buf.len().saturating_sub(self.out_pos);
        if avail == 0 || data_out.is_empty() {
            return 0;
        }
        let n = avail.min(data_out.len());
        data_out[..n].copy_from_slice(&self.out_buf[self.out_pos..self.out_pos + n]);
        self.out_pos += n;
        if self.out_pos >= self.out_buf.len() {
            self.out_buf.clear();
            self.out_pos = 0;
        }
        n
    }

    fn finish_with_injection(&mut self, insert_pos: usize) {
        let js = self.scriptlet_js.take().unwrap_or_default();
        let safe_js = escape_closing_script_tag(&js);
        self.out_buf
            .reserve(self.scan_buf.len() + safe_js.len() + 17);
        self.out_buf.extend_from_slice(&self.scan_buf[..insert_pos]);
        self.out_buf.extend_from_slice(b"<script>");
        self.out_buf.extend_from_slice(safe_js.as_bytes());
        self.out_buf.extend_from_slice(b"</script>");
        self.out_buf.extend_from_slice(&self.scan_buf[insert_pos..]);
        self.scan_buf.clear();
        self.done_scanning = true;
    }

    fn finish_passthrough(&mut self) {
        self.scriptlet_js = None;
        self.out_buf.append(&mut self.scan_buf);
        self.done_scanning = true;
    }

    /// Processa um chunk de entrada (`Some(inp)`) ou flush de overflow/EOF (`None`),
    /// escrevendo em `data_out` e retornando `(in_read, out_written, need_more_data)`.
    pub fn process(
        &mut self,
        data_in: Option<&[u8]>,
        data_out: &mut [u8],
    ) -> (usize, usize, bool) {
        if data_out.is_empty() {
            return (0, 0, true);
        }

        // Se ainda há bytes pendentes em `out_buf` (ex.: scriptlet maior que `data_out`),
        // drena antes de consumir nova entrada para evitar acúmulo ilimitado em memória.
        if self.out_pos < self.out_buf.len() {
            let written = self.flush_out(data_out);
            let pending = self.out_pos < self.out_buf.len();
            return (0, written, pending);
        }

        // Fast-path sem alocação depois que `<head...>` já foi processado (ou descartado).
        if self.done_scanning || self.scriptlet_js.is_none() {
            self.done_scanning = true;
            return match data_in {
                Some(inp) if !inp.is_empty() => {
                    let n = inp.len().min(data_out.len());
                    data_out[..n].copy_from_slice(&inp[..n]);
                    (n, n, n < inp.len())
                }
                _ => (0, 0, false),
            };
        }

        match data_in {
            Some(inp) if !inp.is_empty() => {
                self.scan_buf.extend_from_slice(inp);
                if let Some(insert_pos) = find_head_open_tag_end(&self.scan_buf) {
                    self.finish_with_injection(insert_pos);
                    let written = self.flush_out(data_out);
                    let pending = self.out_pos < self.out_buf.len();
                    (inp.len(), written, pending)
                } else if self.scan_buf.len() >= SCRIPTLET_HEAD_SCAN_LIMIT {
                    self.finish_passthrough();
                    let written = self.flush_out(data_out);
                    let pending = self.out_pos < self.out_buf.len();
                    (inp.len(), written, pending)
                } else {
                    // Continua acumulando até achar `<head...>` ou atingir o limite de 64 KB.
                    (inp.len(), 0, true)
                }
            }
            _ => {
                if let Some(insert_pos) = find_head_open_tag_end(&self.scan_buf) {
                    self.finish_with_injection(insert_pos);
                } else {
                    self.finish_passthrough();
                }
                let written = self.flush_out(data_out);
                let pending = self.out_pos < self.out_buf.len();
                (0, written, pending)
            }
        }
    }
}

/// Encontra o índice logo após o `>` da primeira tag `<head>` ou `<head ...>` (case-insensitive).
/// Não casa com `<header>` nem com tags incompletas sem `>`.
fn find_head_open_tag_end(buf: &[u8]) -> Option<usize> {
    if buf.len() < 6 {
        return None;
    }
    let mut i = 0usize;
    while i + 5 < buf.len() {
        if buf[i] == b'<'
            && buf[i + 1].eq_ignore_ascii_case(&b'h')
            && buf[i + 2].eq_ignore_ascii_case(&b'e')
            && buf[i + 3].eq_ignore_ascii_case(&b'a')
            && buf[i + 4].eq_ignore_ascii_case(&b'd')
        {
            let next = buf[i + 5];
            if next == b'>' {
                return Some(i + 6);
            }
            if next.is_ascii_whitespace() {
                // Avança até o `>` de fechamento respeitando aspas de atributos.
                let mut j = i + 6;
                let mut quote: u8 = 0;
                while j < buf.len() {
                    let b = buf[j];
                    if quote != 0 {
                        if b == quote {
                            quote = 0;
                        }
                    } else if b == b'"' || b == b'\'' {
                        quote = b;
                    } else if b == b'>' {
                        return Some(j + 1);
                    }
                    j += 1;
                }
                // Tag `<head ...` ainda incompleta neste chunk.
                return None;
            }
        }
        i += 1;
    }
    None
}

/// Evita que um literal `</script` (case-insensitive) dentro do scriptlet feche a tag antecipadamente.
fn escape_closing_script_tag(js: &str) -> std::borrow::Cow<'_, str> {
    let bytes = js.as_bytes();
    if bytes.len() < 8 {
        return std::borrow::Cow::Borrowed(js);
    }
    let mut out: Option<String> = None;
    let mut last = 0usize;
    let mut i = 0usize;
    while i + 8 <= bytes.len() {
        if bytes[i] == b'<'
            && bytes[i + 1] == b'/'
            && bytes[i + 2].eq_ignore_ascii_case(&b's')
            && bytes[i + 3].eq_ignore_ascii_case(&b'c')
            && bytes[i + 4].eq_ignore_ascii_case(&b'r')
            && bytes[i + 5].eq_ignore_ascii_case(&b'i')
            && bytes[i + 6].eq_ignore_ascii_case(&b'p')
            && bytes[i + 7].eq_ignore_ascii_case(&b't')
        {
            let buf = out.get_or_insert_with(|| String::with_capacity(js.len() + 8));
            buf.push_str(&js[last..i]);
            buf.push_str("<\\/");
            last = i + 2;
            i += 8;
            continue;
        }
        i += 1;
    }
    match out {
        Some(mut buf) => {
            buf.push_str(&js[last..]);
            std::borrow::Cow::Owned(buf)
        }
        None => std::borrow::Cow::Borrowed(js),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_known_trackers_and_respects_allowlist() {
        let tmp = std::env::temp_dir().join("klyro_adblock_test");
        let _ = fs::create_dir_all(&tmp);
        let engine = AdblockEngine::new(&tmp, true, BTreeSet::new());

        assert!(engine.should_block(
            "https://pagead2.googlesyndication.com/pagead/js/adsbygoogle.js",
            "https://www.youtube.com/watch?v=123",
            "script"
        ));
        assert!(engine.should_block(
            "https://ads.trafficjunky.net/ads?zone_id=1",
            "https://pt.pornhub.com/",
            "subdocument"
        ));
        assert!(!engine.should_block(
            "https://www.youtube.com/watch?v=123",
            "https://www.youtube.com/",
            "document"
        ));
        assert!(engine.total_blocked() >= 2);

        engine.toggle_host("www.youtube.com");
        assert!(!engine.should_block(
            "https://pagead2.googlesyndication.com/pagead/js/adsbygoogle.js",
            "https://www.youtube.com/watch?v=123",
            "script"
        ));
    }

    #[test]
    fn generates_cosmetic_css_and_checks_staleness() {
        let tmp = std::env::temp_dir().join("klyro_adblock_cosmetic_test");
        let _ = fs::remove_dir_all(&tmp);
        let _ = fs::create_dir_all(&tmp);
        fs::write(tmp.join("custom.txt"), "example.com##.ad-banner\nexample.com###top-ad\n").unwrap();

        assert!(AdblockEngine::needs_list_update(&tmp, 72));
        let engine = AdblockEngine::new(&tmp, true, BTreeSet::new());
        let js = engine.cosmetic_js_for_url("https://example.com/page").expect("expected cosmetic JS");
        assert!(js.contains(".ad-banner"));
        assert!(js.contains("#top-ad"));
        assert!(js.contains("display:none!important"));

        engine.toggle_host("example.com");
        assert!(engine.cosmetic_js_for_url("https://example.com/page").is_none());
    }

    #[test]
    fn blocks_pornhub_xa_ads_and_proxy_domains() {
        let tmp = std::env::temp_dir().join("klyro_adblock_ph_xa_test");
        let _ = fs::remove_dir_all(&tmp);
        let _ = fs::create_dir_all(&tmp);
        let engine = AdblockEngine::new(&tmp, true, BTreeSet::new());
        let src = "https://pt.pornhub.com/view_video.php?viewkey=664b61b4aeae9";

        for blocked in [
            "https://pt.pornhub.com/_xa/ads_batch?ads=true&channel[context_category]=Cosplay",
            "https://pt.pornhub.com/_xa/tabinfo?zone_id=2440831&format=directLP&noc=0",
            "https://static.trafficjunky.com/ab/ads_test.js",
            "https://media.trafficjunky.net/delivery/js/abp/js1.js",
            "http://flffetre.net/_x/aHR0cHM6Ly9leGFtcGxlLmNvbQ==",
            "http://flffetre.net/_z/eyJjbGljayI6Imh0dHBzOi8vYS5hZHRuZy5jb20ifQ==",
            "https://creative.dzhjmp.com/ad.js",
            "https://www.sffsdvc.com/track",
            "https://srv272a.com/x",
        ] {
            assert!(
                engine.should_block(blocked, src, "xmlhttprequest"),
                "expected blocked: {blocked}"
            );
        }

        let js = engine
            .cosmetic_js_for_url(src)
            .expect("expected cosmetic JS for pornhub");
        assert!(js.contains(".adsbytrafficjunky"));
        assert!(js.contains("ins.adsbytrafficjunky"));
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn blocks_mal_first_party_ads_and_injects_generic_selectors() {
        let tmp = std::env::temp_dir().join("klyro_adblock_mal_test");
        let _ = fs::remove_dir_all(&tmp);
        let _ = fs::create_dir_all(&tmp);
        let engine = AdblockEngine::new(&tmp, true, BTreeSet::new());

        assert!(engine.should_block(
            "https://myanimelist.net/ms/img/resources/pda/VN_20261218_PDA/PDA_PC_top.png",
            "https://myanimelist.net/",
            "image"
        ));
        let js = engine
            .cosmetic_js_for_url("https://myanimelist.net/")
            .expect("expected cosmetic JS for MAL");
        assert!(js.contains("a[href^=\\\"/ms/u/\\\"]"));
        assert!(js.contains("[id^=\\\"ad-skin-\\\"]"));
        assert!(js.contains("ins.adsbygoogle"));
    }

    #[test]
    fn youtube_stream_pruner_handles_split_chunks_and_small_output_buffers() {
        let payload = br#"<html><script>var ytInitialPlayerResponse = {"videoDetails":{"videoId":"Id3wMx1wqGk"},"adPlacements":[{"adPlacementRenderer":{}}],"playerAds":[{"playerLegacyDesktopWatchAdsRenderer":{}}],"adSlots":[{"adSlotRenderer":{}}],"adBreakHeartbeatParams":"Q0FB"};var escaped = "{\"adPlacements\":[1],\"playerAds\":[2],\"adSlots\":[3]}";</script></html>"#;

        for &(in_step, out_cap) in &[(1usize, 1usize), (3, 7), (5, 64), (13, 4096), (1024, 65536)] {
            let mut filter = YoutubeJsonPruneStream::new();
            let mut out_all = Vec::with_capacity(payload.len());
            let mut total_replaced = 0u64;
            let mut last_need_more = true;

            for chunk in payload.chunks(in_step) {
                let mut pos = 0usize;
                loop {
                    let mut out_buf = vec![0u8; out_cap];
                    let inp = if pos < chunk.len() {
                        Some(&chunk[pos..])
                    } else {
                        None
                    };
                    let (in_read, out_written, need_more, rep) =
                        filter.process(inp, &mut out_buf);
                    if let Some(rem) = inp {
                        assert!(in_read <= rem.len());
                        if out_written == 0 {
                            assert_eq!(in_read, rem.len());
                        }
                        pos += in_read;
                    }
                    out_all.extend_from_slice(&out_buf[..out_written]);
                    total_replaced += rep;
                    last_need_more = need_more;

                    if pos < chunk.len() {
                        continue;
                    }
                    if out_written == out_cap && last_need_more {
                        continue;
                    }
                    break;
                }
            }

            // Simula `ResponseFilterWrapper::Drain(true)` no EOF.
            if last_need_more {
                loop {
                    let mut out_buf = vec![0u8; out_cap];
                    let (_, out_written, need_more, rep) = filter.process(None, &mut out_buf);
                    out_all.extend_from_slice(&out_buf[..out_written]);
                    total_replaced += rep;
                    if !need_more {
                        break;
                    }
                }
            }

            assert_eq!(out_all.len(), payload.len(), "step=({in_step},{out_cap})");
            assert_eq!(total_replaced, 7, "step=({in_step},{out_cap})");
            let text = String::from_utf8(out_all).unwrap();
            assert!(!text.contains("\"adPlacements\""));
            assert!(!text.contains("\"playerAds\""));
            assert!(!text.contains("\"adSlots\""));
            assert!(!text.contains("\"adBreakHeartbeatParams\""));
            assert!(!text.contains("\\\"adPlacements\\\""));
            assert!(text.contains("\"noPlacements\""));
            assert!(text.contains("\"noPlayAds\""));
            assert!(text.contains("\"noSlots\""));
            assert!(text.contains("\"Id3wMx1wqGk\""));
        }
    }

    #[test]
    fn youtube_response_filter_matching_respects_types_and_allowlist() {
        let tmp = std::env::temp_dir().join("klyro_adblock_yt_match_test");
        let _ = fs::create_dir_all(&tmp);
        let engine = AdblockEngine::new(&tmp, true, BTreeSet::new());

        assert!(engine.should_filter_youtube_response(
            "https://www.youtube.com/watch?v=Id3wMx1wqGk",
            "https://www.youtube.com/watch?v=Id3wMx1wqGk",
            "document",
            "text/html"
        ));
        assert!(engine.should_filter_youtube_response(
            "https://www.youtube.com/youtubei/v1/player?prettyPrint=false",
            "https://www.youtube.com/watch?v=Id3wMx1wqGk",
            "xmlhttprequest",
            "application/json"
        ));
        // Nunca filtra bundles JS externos nem streams de vídeo/imagem.
        assert!(!engine.should_filter_youtube_response(
            "https://www.youtube.com/s/player/abc/base.js",
            "https://www.youtube.com/watch?v=Id3wMx1wqGk",
            "script",
            "text/javascript"
        ));
        assert!(!engine.should_filter_youtube_response(
            "https://rr1---sn-abc.googlevideo.com/videoplayback?id=1",
            "https://www.youtube.com/watch?v=Id3wMx1wqGk",
            "xmlhttprequest",
            "video/mp4"
        ));

        engine.toggle_host("www.youtube.com");
        assert!(!engine.should_filter_youtube_response(
            "https://www.youtube.com/youtubei/v1/player?prettyPrint=false",
            "https://www.youtube.com/watch?v=Id3wMx1wqGk",
            "xmlhttprequest",
            "application/json"
        ));
    }

    #[test]
    fn loads_resources_json_and_generates_scriptlet_js() {
        use base64::Engine as _;
        let tmp = std::env::temp_dir().join("klyro_adblock_scriptlet_test");
        let _ = fs::remove_dir_all(&tmp);
        let _ = fs::create_dir_all(&tmp);

        let scriptlet_body = "window.__klyroTestScriptlet = '{{1}}';";
        let resource_json = serde_json::json!([{
            "name": "test-sc.js",
            "aliases": ["tsc.js"],
            "kind": { "mime": "application/javascript" },
            "content": base64::engine::general_purpose::STANDARD.encode(scriptlet_body)
        }]);
        fs::write(
            tmp.join(DEFAULT_RESOURCES_FILENAME),
            serde_json::to_string(&resource_json).unwrap(),
        )
        .unwrap();
        // Usa o nome de uma lista padrão (confiável) para autorizar scriptlets.
        fs::write(
            tmp.join("ublock-filters.txt"),
            "example.org##+js(tsc, ok_value)\n",
        )
        .unwrap();

        let engine = AdblockEngine::new(&tmp, true, BTreeSet::new());
        let js = engine
            .scriptlet_js_for_url("https://sub.example.org/page")
            .expect("expected scriptlet JS for example.org");
        assert!(js.contains("ok_value"));
        assert!(engine.scriptlet_js_for_url("https://unrelated.test/").is_none());

        engine.toggle_host("sub.example.org");
        assert!(engine.scriptlet_js_for_url("https://sub.example.org/page").is_none());
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn html_scriptlet_inject_stream_handles_split_chunks_and_small_buffers() {
        let html = b"<!doctype html><html><header>nope</header><HEAD data-a=\"1>2\"><script>window.x=1;</script></HEAD><body>hi</body></html>";
        let js = "window.__s='</script>';";

        for &(in_step, out_cap) in &[(1usize, 1usize), (3, 7), (5, 32), (17, 128), (1024, 65536)] {
            let mut stream = HtmlScriptletInjectStream::new(js.to_string());
            let mut out_all = Vec::new();

            for chunk in html.chunks(in_step) {
                let mut pos = 0usize;
                loop {
                    let mut out_buf = vec![0u8; out_cap];
                    let (in_read, out_written, need_more) =
                        stream.process(Some(&chunk[pos..]), &mut out_buf);
                    out_all.extend_from_slice(&out_buf[..out_written]);
                    pos += in_read;
                    if pos < chunk.len() || (out_written == out_cap && need_more) {
                        continue;
                    }
                    break;
                }
            }

            loop {
                let mut out_buf = vec![0u8; out_cap];
                let (_, out_written, need_more) = stream.process(None, &mut out_buf);
                out_all.extend_from_slice(&out_buf[..out_written]);
                if !need_more {
                    break;
                }
            }

            let out = String::from_utf8(out_all).unwrap();
            let expected = "<!doctype html><html><header>nope</header><HEAD data-a=\"1>2\"><script>window.__s='<\\/script>';</script><script>window.x=1;</script></HEAD><body>hi</body></html>";
            assert_eq!(out, expected, "step=({in_step},{out_cap})");
        }
    }

    #[test]
    fn html_scriptlet_inject_stream_passes_through_without_head() {
        let html = b"<html><body>no head tag here</body></html>";
        let mut stream = HtmlScriptletInjectStream::new("alert(1);".to_string());
        let mut out_buf = vec![0u8; 4096];
        let (in_read, out_written, _) = stream.process(Some(html), &mut out_buf);
        assert_eq!(in_read, html.len());
        assert_eq!(out_written, 0);
        let (_, out_written2, need_more) = stream.process(None, &mut out_buf);
        assert!(!need_more);
        assert_eq!(&out_buf[..out_written2], html);
    }
}
