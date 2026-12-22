use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs;
use std::io::{Cursor, Read, Write};
use std::path::{Path, PathBuf};
use zip::ZipArchive;

const MAX_MANIFEST_BYTES: usize = 512 * 1024;
const MAX_IMAGE_BYTES: usize = 8 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ThemeSource {
    #[default]
    Builtin,
    Firefox,
    Chrome,
    Local,
}

impl ThemeSource {
    pub fn label(self) -> &'static str {
        match self {
            Self::Builtin => "Integrado",
            Self::Firefox => "Firefox",
            Self::Chrome => "Chrome",
            Self::Local => "Local",
        }
    }
}

/// Tema visual unificado do Klyro (integrado, importado da loja do Firefox `.xpi` ou Chrome `.crx`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct KlyroTheme {
    pub id: String,
    pub name: String,
    pub source: ThemeSource,
    pub is_dark: bool,
    pub frame_bg: String,
    pub toolbar_bg: String,
    pub sidebar_bg: String,
    pub view_bg: String,
    pub url_bg: String,
    pub card_bg: String,
    pub popover_bg: String,
    pub border_color: String,
    pub fg_color: String,
    pub accent_color: String,
    pub frame_image: Option<PathBuf>,
    pub source_url: Option<String>,
}

impl KlyroTheme {
    pub fn builtins() -> Vec<Self> {
        vec![
            Self {
                id: "catppuccin-mocha".into(),
                name: "Catppuccin Mocha".into(),
                source: ThemeSource::Builtin,
                is_dark: true,
                frame_bg: "#11111b".into(),
                toolbar_bg: "#181825".into(),
                sidebar_bg: "#181825".into(),
                view_bg: "#1e1e2e".into(),
                url_bg: "#313244".into(),
                card_bg: "#262637".into(),
                popover_bg: "#1e1e2e".into(),
                border_color: "#45475a".into(),
                fg_color: "#cdd6f4".into(),
                accent_color: "#cba6f7".into(),
                frame_image: None,
                source_url: None,
            },
            Self {
                id: "oled-black".into(),
                name: "OLED Preto".into(),
                source: ThemeSource::Builtin,
                is_dark: true,
                frame_bg: "#000000".into(),
                toolbar_bg: "#08080a".into(),
                sidebar_bg: "#050507".into(),
                view_bg: "#000000".into(),
                url_bg: "#16161a".into(),
                card_bg: "#111114".into(),
                popover_bg: "#0e0e11".into(),
                border_color: "#27272a".into(),
                fg_color: "#f4f4f5".into(),
                accent_color: "#34d399".into(),
                frame_image: None,
                source_url: None,
            },
            Self {
                id: "nord".into(),
                name: "Nord".into(),
                source: ThemeSource::Builtin,
                is_dark: true,
                frame_bg: "#242933".into(),
                toolbar_bg: "#2e3440".into(),
                sidebar_bg: "#2b303b".into(),
                view_bg: "#2e3440".into(),
                url_bg: "#3b4252".into(),
                card_bg: "#353b49".into(),
                popover_bg: "#2e3440".into(),
                border_color: "#4c566a".into(),
                fg_color: "#eceff4".into(),
                accent_color: "#88c0d0".into(),
                frame_image: None,
                source_url: None,
            },
            Self {
                id: "dracula".into(),
                name: "Dracula".into(),
                source: ThemeSource::Builtin,
                is_dark: true,
                frame_bg: "#1e1f29".into(),
                toolbar_bg: "#21222c".into(),
                sidebar_bg: "#21222c".into(),
                view_bg: "#282a36".into(),
                url_bg: "#343746".into(),
                card_bg: "#303341".into(),
                popover_bg: "#282a36".into(),
                border_color: "#44475a".into(),
                fg_color: "#f8f8f2".into(),
                accent_color: "#bd93f9".into(),
                frame_image: None,
                source_url: None,
            },
            Self {
                id: "tokyo-night".into(),
                name: "Tokyo Night".into(),
                source: ThemeSource::Builtin,
                is_dark: true,
                frame_bg: "#16161e".into(),
                toolbar_bg: "#1a1b26".into(),
                sidebar_bg: "#16161e".into(),
                view_bg: "#1a1b26".into(),
                url_bg: "#24283b".into(),
                card_bg: "#202333".into(),
                popover_bg: "#1a1b26".into(),
                border_color: "#3b4261".into(),
                fg_color: "#c0caf5".into(),
                accent_color: "#7aa2f7".into(),
                frame_image: None,
                source_url: None,
            },
            Self {
                id: "gruvbox-dark".into(),
                name: "Gruvbox Dark".into(),
                source: ThemeSource::Builtin,
                is_dark: true,
                frame_bg: "#1d2021".into(),
                toolbar_bg: "#282828".into(),
                sidebar_bg: "#242424".into(),
                view_bg: "#282828".into(),
                url_bg: "#3c3836".into(),
                card_bg: "#32302f".into(),
                popover_bg: "#282828".into(),
                border_color: "#504945".into(),
                fg_color: "#ebdbb2".into(),
                accent_color: "#fabd2f".into(),
                frame_image: None,
                source_url: None,
            },
            Self {
                id: "rose-pine".into(),
                name: "Rosé Pine".into(),
                source: ThemeSource::Builtin,
                is_dark: true,
                frame_bg: "#14121f".into(),
                toolbar_bg: "#191724".into(),
                sidebar_bg: "#191724".into(),
                view_bg: "#1f1d2e".into(),
                url_bg: "#26233a".into(),
                card_bg: "#232136".into(),
                popover_bg: "#1f1d2e".into(),
                border_color: "#403d52".into(),
                fg_color: "#e0def4".into(),
                accent_color: "#ebbcba".into(),
                frame_image: None,
                source_url: None,
            },
        ]
    }
}

/// Normaliza uma string de cor (`#rgb`, `#rrggbb`, `#rrggbbaa`, `rgb(...)`, `rgba(...)`) para `#rrggbb`.
pub fn parse_hex_color(raw: &str) -> Option<String> {
    let s = raw.trim();
    if let Some(hex) = s.strip_prefix('#') {
        if hex.len() == 3 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            let mut out = String::from("#");
            for b in hex.chars() {
                out.push(b);
                out.push(b);
            }
            return Some(out.to_ascii_lowercase());
        }
        if (hex.len() == 6 || hex.len() == 8) && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Some(format!("#{}", hex[..6].to_ascii_lowercase()));
        }
        return None;
    }
    let lower = s.to_ascii_lowercase();
    if let Some(inner) = lower
        .strip_prefix("rgba(")
        .or_else(|| lower.strip_prefix("rgb("))
        .and_then(|r| r.strip_suffix(')'))
    {
        let parts: Vec<&str> = inner
            .split([',', ' ', '/'])
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .collect();
        if parts.len() >= 3 {
            let r = parts[0].parse::<f64>().ok()?.clamp(0.0, 255.0).round() as u8;
            let g = parts[1].parse::<f64>().ok()?.clamp(0.0, 255.0).round() as u8;
            let b = parts[2].parse::<f64>().ok()?.clamp(0.0, 255.0).round() as u8;
            return Some(format!("#{r:02x}{g:02x}{b:02x}"));
        }
    }
    None
}

fn parse_json_color(val: &Value) -> Option<String> {
    match val {
        Value::String(s) => parse_hex_color(s),
        Value::Array(arr) if arr.len() >= 3 => {
            let r = arr[0].as_f64()?.clamp(0.0, 255.0).round() as u8;
            let g = arr[1].as_f64()?.clamp(0.0, 255.0).round() as u8;
            let b = arr[2].as_f64()?.clamp(0.0, 255.0).round() as u8;
            Some(format!("#{r:02x}{g:02x}{b:02x}"))
        }
        _ => None,
    }
}

fn hex_to_rgb(hex: &str) -> (u8, u8, u8) {
    let h = hex.trim_start_matches('#');
    if h.len() >= 6 {
        let r = u8::from_str_radix(&h[0..2], 16).unwrap_or(24);
        let g = u8::from_str_radix(&h[2..4], 16).unwrap_or(24);
        let b = u8::from_str_radix(&h[4..6], 16).unwrap_or(27);
        (r, g, b)
    } else {
        (24, 24, 27)
    }
}

fn is_dark_hex(hex: &str) -> bool {
    let (r, g, b) = hex_to_rgb(hex);
    let lum = 0.2126 * (r as f64) + 0.7152 * (g as f64) + 0.0722 * (b as f64);
    lum < 138.0
}

fn blend_hex(base: &str, mix: &str, t: f64) -> String {
    let (r1, g1, b1) = hex_to_rgb(base);
    let (r2, g2, b2) = hex_to_rgb(mix);
    let k = t.clamp(0.0, 1.0);
    let ch = |a: u8, b: u8| ((a as f64) * (1.0 - k) + (b as f64) * k).round() as u8;
    format!("#{:02x}{:02x}{:02x}", ch(r1, r2), ch(g1, g2), ch(b1, b2))
}

fn sanitize_theme_id(raw: &str) -> String {
    let mut out = String::new();
    let mut last_dash = false;
    for c in raw.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
            last_dash = false;
        } else if !last_dash && !out.is_empty() {
            out.push('-');
            last_dash = true;
        }
    }
    let s = out.trim_matches('-').to_string();
    if s.is_empty() {
        "custom-theme".to_string()
    } else {
        s.chars().take(48).collect()
    }
}

/// Extrai o slug de um link da loja do Firefox (`https://addons.mozilla.org/.../addon/<slug>/`).
pub fn parse_firefox_slug_or_url(input: &str) -> Option<String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(parsed) = url::Url::parse(trimmed) {
        let host = parsed.host_str()?.to_ascii_lowercase();
        if host != "addons.mozilla.org" && !host.ends_with(".mozilla.org") {
            return None;
        }
        let segs: Vec<&str> = parsed.path_segments()?.filter(|s| !s.is_empty()).collect();
        for win in segs.windows(2) {
            if win[0] == "addon" && !win[1].is_empty() {
                return Some(win[1].to_string());
            }
        }
        return None;
    }
    if !trimmed.contains('/')
        && !trimmed.contains(' ')
        && trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    {
        return Some(trimmed.to_string());
    }
    None
}

/// Extrai o ID de 32 caracteres de uma URL da Chrome Web Store (`chromewebstore.google.com/detail/.../<id>`).
pub fn parse_chrome_id_or_url(input: &str) -> Option<String> {
    let trimmed = input.trim();
    let is_ext_id = |s: &str| s.len() == 32 && s.bytes().all(|b| (b'a'..=b'p').contains(&b));
    if is_ext_id(&trimmed.to_ascii_lowercase()) {
        return Some(trimmed.to_ascii_lowercase());
    }
    let parsed = url::Url::parse(trimmed).ok()?;
    let host = parsed.host_str()?.to_ascii_lowercase();
    if host != "chromewebstore.google.com" && host != "chrome.google.com" {
        return None;
    }
    for seg in parsed.path_segments()? {
        let lower = seg.to_ascii_lowercase();
        if is_ext_id(&lower) {
            return Some(lower);
        }
    }
    None
}

/// URL oficial de download CRX3 de um tema da Chrome Web Store pelo ID.
pub fn chrome_crx_download_url(extension_id: &str) -> String {
    format!(
        "https://clients2.google.com/service/update2/crx?response=redirect&prodversion=130.0&acceptformat=crx3&x=id%3D{extension_id}%26installsource%3Dondemand%26uc"
    )
}

/// Remove o cabeçalho CRX2 ou CRX3 e devolve apenas o payload ZIP.
/// Se os bytes já forem um ZIP (`PK\x03\x04`), devolve-os intactos.
pub fn extract_zip_from_crx(bytes: &[u8]) -> Result<&[u8]> {
    if bytes.starts_with(b"PK\x03\x04") || bytes.starts_with(b"PK\x05\x06") {
        return Ok(bytes);
    }
    if bytes.len() < 12 || &bytes[0..4] != b"Cr24" {
        bail!("Arquivo inválido: não é um pacote .crx nem .xpi/.zip válido.");
    }
    let version = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
    let offset = match version {
        2 => {
            if bytes.len() < 16 {
                bail!("Cabeçalho CRX2 truncado.");
            }
            let pubkey_len = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]) as usize;
            let sig_len = u32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]) as usize;
            16usize
                .checked_add(pubkey_len)
                .and_then(|v| v.checked_add(sig_len))
                .ok_or_else(|| anyhow!("Tamanho inválido no cabeçalho CRX2."))?
        }
        3 => {
            let header_len = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]) as usize;
            12usize
                .checked_add(header_len)
                .ok_or_else(|| anyhow!("Tamanho inválido no cabeçalho CRX3."))?
        }
        other => bail!("Versão CRX não suportada: {other}"),
    };
    if offset >= bytes.len() {
        bail!("Pacote CRX truncado antes dos dados ZIP.");
    }
    let payload = &bytes[offset..];
    if !payload.starts_with(b"PK") {
        bail!("Payload após cabeçalho CRX não é um arquivo ZIP válido.");
    }
    Ok(payload)
}

fn manifest_to_theme(
    manifest: &Value,
    source: ThemeSource,
    fallback_name: &str,
    source_url: Option<String>,
) -> Result<(KlyroTheme, Option<String>)> {
    let theme_obj = manifest
        .get("theme")
        .ok_or_else(|| anyhow!("manifest.json não contém uma seção \"theme\"."))?;
    let colors = theme_obj.get("colors").and_then(Value::as_object);
    let get_c = |keys: &[&str]| -> Option<String> {
        let map = colors?;
        for k in keys {
            if let Some(v) = map.get(*k).and_then(parse_json_color) {
                return Some(v);
            }
        }
        None
    };

    let raw_name = manifest
        .get("name")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty() && !s.starts_with("__MSG_"))
        .unwrap_or(fallback_name)
        .trim()
        .to_string();

    let frame_bg = get_c(&["frame", "accentcolor", "frame_inactive"])
        .unwrap_or_else(|| "#1c1c20".into());
    let toolbar_bg = get_c(&["toolbar", "ntp_background"])
        .unwrap_or_else(|| blend_hex(&frame_bg, if is_dark_hex(&frame_bg) { "#ffffff" } else { "#000000" }, 0.06));
    let is_dark = is_dark_hex(&toolbar_bg);
    let mix_target = if is_dark { "#ffffff" } else { "#000000" };

    let sidebar_bg = get_c(&["sidebar"])
        .unwrap_or_else(|| blend_hex(&frame_bg, &toolbar_bg, 0.45));
    let view_bg = get_c(&["ntp_background", "sidebar", "toolbar"])
        .unwrap_or_else(|| toolbar_bg.clone());
    let url_bg = get_c(&["toolbar_field", "omnibox_background"])
        .unwrap_or_else(|| blend_hex(&toolbar_bg, mix_target, 0.09));
    let card_bg = blend_hex(&view_bg, mix_target, if is_dark { 0.07 } else { 0.04 });
    let popover_bg = get_c(&["popup"])
        .unwrap_or_else(|| blend_hex(&toolbar_bg, mix_target, 0.04));
    let border_color = get_c(&["toolbar_bottom_separator", "toolbar_field_border", "toolbar_vertical_separator"])
        .unwrap_or_else(|| blend_hex(&toolbar_bg, mix_target, if is_dark { 0.16 } else { 0.14 }));
    let fg_color = get_c(&["toolbar_text", "tab_text", "tab_background_text", "textcolor", "ntp_text"])
        .unwrap_or_else(|| {
            if is_dark {
                "#f4f4f5".into()
            } else {
                "#18181b".into()
            }
        });
    let accent_color = get_c(&[
        "tab_line",
        "toolbar_field_border_focus",
        "ntp_link",
        "tab_selected",
        "icons_attention",
        "button_background_active",
    ])
    .filter(|c| c != &toolbar_bg && c != &frame_bg)
    .unwrap_or_else(|| {
        if is_dark {
            "#34d399".into()
        } else {
            "#10b981".into()
        }
    });

    let image_entry = theme_obj
        .get("images")
        .and_then(Value::as_object)
        .and_then(|imgs| {
            imgs.get("theme_frame")
                .or_else(|| imgs.get("headerURL"))
                .and_then(Value::as_str)
                .or_else(|| {
                    imgs.get("additional_backgrounds")
                        .and_then(Value::as_array)
                        .and_then(|a| a.first())
                        .and_then(Value::as_str)
                })
        })
        .map(|s| s.trim_start_matches("./").to_string())
        .filter(|s| !s.is_empty() && !s.contains(".."));

    let id_prefix = match source {
        ThemeSource::Firefox => "ff",
        ThemeSource::Chrome => "cr",
        ThemeSource::Local => "loc",
        ThemeSource::Builtin => "builtin",
    };
    let id = format!("{id_prefix}-{}", sanitize_theme_id(&raw_name));

    let theme = KlyroTheme {
        id,
        name: raw_name,
        source,
        is_dark,
        frame_bg,
        toolbar_bg,
        sidebar_bg,
        view_bg,
        url_bg,
        card_bg,
        popover_bg,
        border_color,
        fg_color,
        accent_color,
        frame_image: None,
        source_url,
    };
    Ok((theme, image_entry))
}

/// Instala um tema a partir de bytes `.xpi`, `.crx` ou `.zip` em `themes_dir/<id>/`.
pub fn install_theme_from_archive(
    themes_dir: &Path,
    bytes: &[u8],
    source: ThemeSource,
    fallback_name: &str,
    source_url: Option<String>,
) -> Result<KlyroTheme> {
    let zip_bytes = extract_zip_from_crx(bytes)?;
    let mut archive = ZipArchive::new(Cursor::new(zip_bytes))
        .context("Arquivo compactado inválido ou corrompido.")?;

    let mut manifest_raw = Vec::new();
    {
        let mf = archive
            .by_name("manifest.json")
            .context("O pacote não contém manifest.json.")?;
        mf.take(MAX_MANIFEST_BYTES as u64 + 1)
            .read_to_end(&mut manifest_raw)?;
        if manifest_raw.len() > MAX_MANIFEST_BYTES {
            bail!("manifest.json excede o limite de segurança.");
        }
    }
    let manifest: Value =
        serde_json::from_slice(&manifest_raw).context("manifest.json inválido.")?;
    let (mut theme, image_entry) =
        manifest_to_theme(&manifest, source, fallback_name, source_url)?;

    let target_dir = themes_dir.join(&theme.id);
    fs::create_dir_all(&target_dir)?;

    if let Some(rel_img) = image_entry
        && let Ok(img_file) = archive.by_name(&rel_img)
    {
        let ext = Path::new(&rel_img)
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .filter(|e| matches!(e.as_str(), "png" | "jpg" | "jpeg" | "webp" | "svg" | "gif"));
        if let Some(ext) = ext {
            let mut img_bytes = Vec::new();
            img_file
                .take(MAX_IMAGE_BYTES as u64 + 1)
                .read_to_end(&mut img_bytes)?;
            if !img_bytes.is_empty() && img_bytes.len() <= MAX_IMAGE_BYTES {
                let dst_img = target_dir.join(format!("frame.{ext}"));
                fs::write(&dst_img, &img_bytes)?;
                theme.frame_image = Some(dst_img);
            }
        }
    }

    let toml_path = target_dir.join("theme.toml");
    let content = toml::to_string_pretty(&theme)?;
    let mut tmp = tempfile::Builder::new()
        .prefix("theme.")
        .suffix(".tmp")
        .tempfile_in(&target_dir)?;
    tmp.write_all(content.as_bytes())?;
    tmp.as_file().sync_all()?;
    tmp.persist(&toml_path)
        .map_err(|e| anyhow!("Falha ao salvar {}: {}", toml_path.display(), e.error))?;

    Ok(theme)
}

/// Lista todos os temas instalados em `~/.config/klyro/themes/`.
pub fn list_installed_themes(themes_dir: &Path) -> Vec<KlyroTheme> {
    let mut out = Vec::new();
    let Ok(entries) = fs::read_dir(themes_dir) else {
        return out;
    };
    for entry in entries.flatten() {
        let toml_path = entry.path().join("theme.toml");
        if toml_path.is_file()
            && let Ok(raw) = fs::read_to_string(&toml_path)
            && let Ok(theme) = toml::from_str::<KlyroTheme>(&raw)
        {
            out.push(theme);
        }
    }
    out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    out
}

/// Carrega um tema pelo ID (procura nos integrados e nos instalados).
pub fn load_theme_by_id(themes_dir: &Path, id: &str) -> Option<KlyroTheme> {
    if let Some(t) = KlyroTheme::builtins().into_iter().find(|t| t.id == id) {
        return Some(t);
    }
    list_installed_themes(themes_dir)
        .into_iter()
        .find(|t| t.id == id)
}

/// Remove um tema instalado da pasta de temas.
pub fn delete_installed_theme(themes_dir: &Path, id: &str) -> Result<bool> {
    let safe = sanitize_theme_id(id);
    if safe != id {
        bail!("ID de tema inválido.");
    }
    let dir = themes_dir.join(safe);
    if !dir.is_dir() {
        return Ok(false);
    }
    fs::remove_dir_all(&dir)?;
    Ok(true)
}

/// Gera overrides CSS GTK4/libadwaita para o tema escolhido (e cor de destaque opcional).
pub fn generate_theme_css(theme: Option<&KlyroTheme>, accent_override: Option<&str>) -> String {
    let mut css = String::new();
    let accent = accent_override
        .and_then(parse_hex_color)
        .or_else(|| theme.map(|t| t.accent_color.clone()));

    if let Some(t) = theme {
        css.push_str(&format!(
            "@define-color window_bg_color {view};\n\
             @define-color window_fg_color {fg};\n\
             @define-color view_bg_color {view};\n\
             @define-color view_fg_color {fg};\n\
             @define-color headerbar_bg_color {toolbar};\n\
             @define-color headerbar_fg_color {fg};\n\
             @define-color sidebar_bg_color {sidebar};\n\
             @define-color sidebar_fg_color {fg};\n\
             @define-color card_bg_color {card};\n\
             @define-color card_fg_color {fg};\n\
             @define-color popover_bg_color {popover};\n\
             @define-color popover_fg_color {fg};\n\
             @define-color borders {border};\n\
             .klyro-url-box {{ background-color: alpha({url}, 0.94); border-color: alpha({border}, 0.72); }}\n",
            view = t.view_bg,
            fg = t.fg_color,
            toolbar = t.toolbar_bg,
            sidebar = t.sidebar_bg,
            card = t.card_bg,
            popover = t.popover_bg,
            border = t.border_color,
            url = t.url_bg,
        ));
        if let Some(img) = &t.frame_image
            && img.is_file()
        {
            let uri = format!("file://{}", img.display());
            let escaped = uri.replace('\'', "%27").replace(')', "%29");
            css.push_str(&format!(
                ".klyro-headerbar {{ background-image: linear-gradient(alpha({bg}, 0.55), alpha({bg}, 0.55)), url('{escaped}'); background-size: cover; background-position: center top; }}\n",
                bg = t.frame_bg
            ));
        }
    }

    if let Some(acc) = accent {
        css.push_str(&format!(
            "@define-color accent_color {acc};\n\
             @define-color accent_bg_color {acc};\n\
             .klyro-status-pill {{ background-color: alpha({acc}, 0.18); color: {acc}; }}\n\
             .klyro-shield-btn.active {{ color: {acc}; }}\n\
             .klyro-conn-secure {{ color: {acc}; }}\n\
             .klyro-tab-overlay-btn.audio {{ border-color: alpha({acc}, 0.65); color: {acc}; }}\n\
             .klyro-tab-audio-btn {{ color: {acc}; }}\n"
        ));
    }

    css
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_firefox_and_chrome_store_urls() {
        assert_eq!(
            parse_firefox_slug_or_url(
                "https://addons.mozilla.org/pt-BR/firefox/addon/catppuccin-mocha-mauve-git/"
            )
            .as_deref(),
            Some("catppuccin-mocha-mauve-git")
        );
        assert_eq!(
            parse_firefox_slug_or_url("dracula-dark-colorscheme").as_deref(),
            Some("dracula-dark-colorscheme")
        );
        let id = "abcdefghijklmnopabcdefghijklmnop";
        assert_eq!(
            parse_chrome_id_or_url(&format!(
                "https://chromewebstore.google.com/detail/some-theme/{id}"
            ))
            .as_deref(),
            Some(id)
        );
    }

    #[test]
    fn strips_crx3_header_and_installs_chrome_theme() {
        // Cria um ZIP mínimo com manifest.json de tema do Chrome
        let mut zip_buf = Vec::new();
        {
            let mut zw = zip::ZipWriter::new(Cursor::new(&mut zip_buf));
            let opts = zip::write::SimpleFileOptions::default();
            zw.start_file("manifest.json", opts).unwrap();
            zw.write_all(
                br#"{"name":"Test Chrome Theme","theme":{"colors":{"frame":[16,18,24],"toolbar":[28,32,44],"toolbar_text":[240,242,248],"ntp_link":[120,180,255]}}}"#,
            )
            .unwrap();
            zw.finish().unwrap();
        }
        let mut crx = Vec::new();
        crx.extend_from_slice(b"Cr24");
        crx.extend_from_slice(&3u32.to_le_bytes());
        crx.extend_from_slice(&4u32.to_le_bytes());
        crx.extend_from_slice(b"\x00\x01\x02\x03");
        crx.extend_from_slice(&zip_buf);

        let dir = tempfile::tempdir().unwrap();
        let installed =
            install_theme_from_archive(dir.path(), &crx, ThemeSource::Chrome, "Fallback", None)
                .unwrap();
        assert_eq!(installed.name, "Test Chrome Theme");
        assert_eq!(installed.frame_bg, "#101218");
        assert_eq!(installed.toolbar_bg, "#1c202c");
        assert_eq!(installed.accent_color, "#78b4ff");
        assert!(installed.is_dark);

        let css = generate_theme_css(Some(&installed), None);
        assert!(css.contains("@define-color headerbar_bg_color #1c202c;"));
        assert!(css.contains("@define-color accent_color #78b4ff;"));
    }

    #[test]
    fn installs_firefox_theme_manifest() {
        let mut zip_buf = Vec::new();
        {
            let mut zw = zip::ZipWriter::new(Cursor::new(&mut zip_buf));
            let opts = zip::write::SimpleFileOptions::default();
            zw.start_file("manifest.json", opts).unwrap();
            zw.write_all(
                br##"{"name":"FF Emerald","theme":{"colors":{"frame":"#101414","toolbar":"#182020","toolbar_text":"#e5f4f0","tab_line":"#34d399","toolbar_field":"#223030"}}}"##,
            )
            .unwrap();
            zw.finish().unwrap();
        }
        let dir = tempfile::tempdir().unwrap();
        let installed =
            install_theme_from_archive(dir.path(), &zip_buf, ThemeSource::Firefox, "FF", None)
                .unwrap();
        assert_eq!(installed.source, ThemeSource::Firefox);
        assert_eq!(installed.accent_color, "#34d399");
        assert_eq!(list_installed_themes(dir.path()).len(), 1);
        assert!(delete_installed_theme(dir.path(), &installed.id).unwrap());
    }
}
