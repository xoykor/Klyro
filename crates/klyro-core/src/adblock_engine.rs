use crate::url_bar::extract_host;
use adblock::Engine;
use adblock::lists::{FilterSet, ParseOptions};
use adblock::request::Request;
use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{Duration, SystemTime};

/// Listas públicas padrão (mesmo ecossistema do uBlock Origin / Brave Shields).
pub const DEFAULT_FILTER_LISTS: &[(&str, &str)] = &[
    ("easylist.txt", "https://easylist.to/easylist/easylist.txt"),
    (
        "easyprivacy.txt",
        "https://easylist.to/easylist/easyprivacy.txt",
    ),
    (
        "ublock-filters.txt",
        "https://ublockorigin.github.io/uAssets/filters/filters.txt",
    ),
    (
        "ublock-privacy.txt",
        "https://ublockorigin.github.io/uAssets/filters/privacy.txt",
    ),
    (
        "ublock-unbreak.txt",
        "https://ublockorigin.github.io/uAssets/filters/unbreak.txt",
    ),
    (
        "ublock-quick-fixes.txt",
        "https://ublockorigin.github.io/uAssets/filters/quick-fixes.txt",
    ),
    (
        "ublock-badware.txt",
        "https://ublockorigin.github.io/uAssets/filters/badware.txt",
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
||pornhub.com/front/index_ad^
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
        let opts = ParseOptions::default();
        let mut count = 0u64;

        let builtin_count = BUILTIN_RULES
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('!'))
            .count() as u64;
        count += builtin_count;
        filter_set.add_filter_list(BUILTIN_RULES.to_string(), opts);

        // Carrega quaisquer arquivos `.txt` adicionais colocados pelo usuário ou atualizador em ~/.local/share/klyro/adblock/
        if let Ok(entries) = fs::read_dir(lists_dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().and_then(|e| e.to_str()) == Some("txt")
                    && let Ok(content) = fs::read_to_string(&path)
                {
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

        (Engine::new_with_filter_set(filter_set), count)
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
}
