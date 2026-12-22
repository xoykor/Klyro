use anyhow::{Context, Result, bail};
use klyro_core::{
    KlyroTheme, ThemeSource, chrome_crx_download_url, install_theme_from_archive,
    parse_chrome_id_or_url, parse_firefox_slug_or_url,
};
use std::fs;
use std::io::Read;
use std::path::Path;
use std::time::Duration;

const MAX_ARCHIVE_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct AmoThemeSummary {
    pub slug: String,
    pub name: String,
    pub summary: String,
}

fn agent() -> ureq::Agent {
    let config = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(20)))
        .user_agent("KlyroBrowser/0.1 (+https://github.com/xoykor/Klyro)")
        .build();
    config.into()
}

fn download_limited(url: &str) -> Result<Vec<u8>> {
    let mut resp = agent()
        .get(url)
        .call()
        .with_context(|| format!("Falha ao baixar {url}"))?;
    let mut out = Vec::new();
    resp.body_mut()
        .as_reader()
        .take(MAX_ARCHIVE_BYTES as u64 + 1)
        .read_to_end(&mut out)
        .context("Falha ao ler pacote de tema")?;
    if out.len() > MAX_ARCHIVE_BYTES {
        bail!("Pacote de tema excede o limite de 16 MB.");
    }
    Ok(out)
}

/// Busca temas estáticos públicos na loja do Firefox (AMO API v5).
pub fn search_firefox_themes(query: &str) -> Result<Vec<AmoThemeSummary>> {
    let q: String = query
        .trim()
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            b' ' => "+".to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect();
    let url = format!(
        "https://addons.mozilla.org/api/v5/addons/search/?type=statictheme&sort=users&page_size=8&q={q}"
    );
    let mut resp = agent()
        .get(&url)
        .call()
        .context("Falha ao consultar a loja do Firefox")?;
    let text = resp.body_mut().read_to_string()?;
    let val: serde_json::Value =
        serde_json::from_str(&text).context("Resposta inválida da loja do Firefox")?;
    let mut out = Vec::new();
    if let Some(results) = val.get("results").and_then(serde_json::Value::as_array) {
        for item in results {
            let slug = item
                .get("slug")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("")
                .to_string();
            if slug.is_empty() {
                continue;
            }
            let name = item
                .get("name")
                .and_then(localized_str)
                .unwrap_or_else(|| slug.clone());
            let summary = item
                .get("summary")
                .and_then(localized_str)
                .unwrap_or_default();
            out.push(AmoThemeSummary {
                slug,
                name,
                summary,
            });
        }
    }
    Ok(out)
}

fn localized_str(val: &serde_json::Value) -> Option<String> {
    if let Some(s) = val.as_str() {
        return Some(s.to_string());
    }
    let obj = val.as_object()?;
    for key in ["pt-BR", "pt", "en-US", "en"] {
        if let Some(s) = obj.get(key).and_then(serde_json::Value::as_str) {
            return Some(s.to_string());
        }
    }
    obj.values()
        .find_map(serde_json::Value::as_str)
        .map(ToString::to_string)
}

/// Instala um tema diretamente de uma URL/slug da loja do Firefox (AMO) ou URL/ID da Chrome Web Store.
pub fn install_from_store(themes_dir: &Path, input: &str) -> Result<KlyroTheme> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        bail!("Cole um link da loja do Firefox ou da Chrome Web Store.");
    }
    if let Some(ext_id) = parse_chrome_id_or_url(trimmed) {
        let dl_url = chrome_crx_download_url(&ext_id);
        let bytes = download_limited(&dl_url)?;
        return install_theme_from_archive(
            themes_dir,
            &bytes,
            ThemeSource::Chrome,
            &format!("Chrome Theme {}", &ext_id[..6]),
            Some(trimmed.to_string()),
        );
    }
    if let Some(slug) = parse_firefox_slug_or_url(trimmed) {
        let api_url = format!("https://addons.mozilla.org/api/v5/addons/addon/{slug}/");
        let mut resp = agent()
            .get(&api_url)
            .call()
            .with_context(|| format!("Tema não encontrado na loja do Firefox: {slug}"))?;
        let text = resp.body_mut().read_to_string()?;
        let val: serde_json::Value = serde_json::from_str(&text)?;
        let addon_type = val
            .get("type")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("");
        if addon_type != "statictheme" {
            bail!("O item '{slug}' não é um tema (tipo: {addon_type}).");
        }
        let name = val
            .get("name")
            .and_then(localized_str)
            .unwrap_or_else(|| slug.clone());
        let xpi_url = val
            .get("current_version")
            .and_then(|v| v.get("file"))
            .and_then(|f| f.get("url"))
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| anyhow::anyhow!("Link .xpi não encontrado para '{slug}'."))?;
        let page_url = val
            .get("url")
            .and_then(serde_json::Value::as_str)
            .unwrap_or(trimmed)
            .to_string();
        let bytes = download_limited(xpi_url)?;
        return install_theme_from_archive(
            themes_dir,
            &bytes,
            ThemeSource::Firefox,
            &name,
            Some(page_url),
        );
    }
    bail!("URL não reconhecida. Use um link de addons.mozilla.org ou chromewebstore.google.com.");
}

/// Instala um tema a partir de um arquivo local `.xpi`, `.crx` ou `.zip`.
pub fn install_from_local_file(themes_dir: &Path, path: &Path) -> Result<KlyroTheme> {
    let meta = fs::metadata(path)?;
    if meta.len() > MAX_ARCHIVE_BYTES as u64 {
        bail!("Arquivo de tema excede 16 MB.");
    }
    let bytes = fs::read(path)?;
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_default();
    let source = match ext.as_str() {
        "xpi" => ThemeSource::Firefox,
        "crx" => ThemeSource::Chrome,
        _ => ThemeSource::Local,
    };
    let fallback = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Tema Local");
    install_theme_from_archive(themes_dir, &bytes, source, fallback, None)
}
