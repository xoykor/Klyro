use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs;
use std::io::{Cursor, Read, Write};
use std::path::{Path, PathBuf};
use zip::ZipArchive;

const MAX_MANIFEST_BYTES: usize = 512 * 1024;
const MAX_IMAGE_BYTES: usize = 8 * 1024 * 1024;
const MAX_BG_LAYERS: usize = 6;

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

/// Camada individual de imagem de fundo (suporta `additional_backgrounds` do Firefox e `theme_frame` do Chrome).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ThemeBgLayer {
    pub path: PathBuf,
    #[serde(default = "default_bg_position")]
    pub position: String,
    #[serde(default = "default_bg_repeat")]
    pub repeat: String,
}

fn default_bg_position() -> String {
    "right top".to_string()
}

fn default_bg_repeat() -> String {
    "no-repeat".to_string()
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
    #[serde(default)]
    pub url_fg: Option<String>,
    #[serde(default)]
    pub url_border: Option<String>,
    #[serde(default)]
    pub url_border_focus: Option<String>,
    pub card_bg: String,
    pub popover_bg: String,
    #[serde(default)]
    pub popover_fg: Option<String>,
    #[serde(default)]
    pub popover_border: Option<String>,
    pub border_color: String,
    #[serde(default)]
    pub separator_color: Option<String>,
    #[serde(default)]
    pub sidebar_border_color: Option<String>,
    pub fg_color: String,
    #[serde(default)]
    pub sidebar_fg: Option<String>,
    #[serde(default)]
    pub icon_color: Option<String>,
    #[serde(default)]
    pub icon_attention_color: Option<String>,
    #[serde(default)]
    pub button_hover_bg: Option<String>,
    pub accent_color: String,
    #[serde(default)]
    pub frame_image: Option<PathBuf>,
    #[serde(default)]
    pub bg_layers: Vec<ThemeBgLayer>,
    #[serde(default)]
    pub has_theme_frame: bool,
    pub source_url: Option<String>,
}

impl KlyroTheme {
    fn simple_builtin(
        id: &str,
        name: &str,
        frame_bg: &str,
        toolbar_bg: &str,
        sidebar_bg: &str,
        view_bg: &str,
        url_bg: &str,
        card_bg: &str,
        popover_bg: &str,
        border_color: &str,
        fg_color: &str,
        accent_color: &str,
    ) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            source: ThemeSource::Builtin,
            is_dark: true,
            frame_bg: frame_bg.into(),
            toolbar_bg: toolbar_bg.into(),
            sidebar_bg: sidebar_bg.into(),
            view_bg: view_bg.into(),
            url_bg: url_bg.into(),
            url_fg: None,
            url_border: None,
            url_border_focus: None,
            card_bg: card_bg.into(),
            popover_bg: popover_bg.into(),
            popover_fg: None,
            popover_border: None,
            border_color: border_color.into(),
            separator_color: None,
            sidebar_border_color: None,
            fg_color: fg_color.into(),
            sidebar_fg: None,
            icon_color: None,
            icon_attention_color: None,
            button_hover_bg: None,
            accent_color: accent_color.into(),
            frame_image: None,
            bg_layers: Vec::new(),
            has_theme_frame: false,
            source_url: None,
        }
    }

    pub fn builtins() -> Vec<Self> {
        vec![
            Self::simple_builtin(
                "catppuccin-mocha",
                "Catppuccin Mocha",
                "#11111b",
                "#181825",
                "#181825",
                "#1e1e2e",
                "#313244",
                "#262637",
                "#1e1e2e",
                "#45475a",
                "#cdd6f4",
                "#cba6f7",
            ),
            Self::simple_builtin(
                "oled-black",
                "OLED Preto",
                "#000000",
                "#08080a",
                "#050507",
                "#000000",
                "#16161a",
                "#111114",
                "#0e0e11",
                "#27272a",
                "#f4f4f5",
                "#34d399",
            ),
            Self::simple_builtin(
                "nord",
                "Nord",
                "#242933",
                "#2e3440",
                "#2b303b",
                "#2e3440",
                "#3b4252",
                "#353b49",
                "#2e3440",
                "#4c566a",
                "#eceff4",
                "#88c0d0",
            ),
            Self::simple_builtin(
                "dracula",
                "Dracula",
                "#1e1f29",
                "#21222c",
                "#21222c",
                "#282a36",
                "#343746",
                "#303341",
                "#282a36",
                "#44475a",
                "#f8f8f2",
                "#bd93f9",
            ),
            Self::simple_builtin(
                "tokyo-night",
                "Tokyo Night",
                "#16161e",
                "#1a1b26",
                "#16161e",
                "#1a1b26",
                "#24283b",
                "#202333",
                "#1a1b26",
                "#3b4261",
                "#c0caf5",
                "#7aa2f7",
            ),
            Self::simple_builtin(
                "gruvbox-dark",
                "Gruvbox Dark",
                "#1d2021",
                "#282828",
                "#242424",
                "#282828",
                "#3c3836",
                "#32302f",
                "#282828",
                "#504945",
                "#ebdbb2",
                "#fabd2f",
            ),
            Self::simple_builtin(
                "rose-pine",
                "Rosé Pine",
                "#14121f",
                "#191724",
                "#191724",
                "#1f1d2e",
                "#26233a",
                "#232136",
                "#1f1d2e",
                "#403d52",
                "#e0def4",
                "#ebbcba",
            ),
        ]
    }
}

/// Cor RGBA parseada preservando canal alpha (`0.0..=1.0`).
#[derive(Debug, Clone, Copy)]
struct Rgba {
    r: u8,
    g: u8,
    b: u8,
    a: f64,
}

impl Rgba {
    fn to_css(self) -> String {
        if (self.a - 1.0).abs() < 0.005 {
            format!("#{:02x}{:02x}{:02x}", self.r, self.g, self.b)
        } else {
            format!("rgba({}, {}, {}, {:.3})", self.r, self.g, self.b, self.a.clamp(0.0, 1.0))
        }
    }

    fn to_opaque_hex(self) -> String {
        format!("#{:02x}{:02x}{:02x}", self.r, self.g, self.b)
    }
}

fn parse_rgba(raw: &str) -> Option<Rgba> {
    let s = raw.trim();
    if let Some(hex) = s.strip_prefix('#') {
        if hex.len() == 3 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            let mut it = hex.chars();
            let d = |c: char| {
                let v = c.to_digit(16)? as u8;
                Some(v * 16 + v)
            };
            return Some(Rgba {
                r: d(it.next()?)?,
                g: d(it.next()?)?,
                b: d(it.next()?)?,
                a: 1.0,
            });
        }
        if hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Some(Rgba {
                r: u8::from_str_radix(&hex[0..2], 16).ok()?,
                g: u8::from_str_radix(&hex[2..4], 16).ok()?,
                b: u8::from_str_radix(&hex[4..6], 16).ok()?,
                a: 1.0,
            });
        }
        if hex.len() == 8 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            let a = u8::from_str_radix(&hex[6..8], 16).ok()? as f64 / 255.0;
            return Some(Rgba {
                r: u8::from_str_radix(&hex[0..2], 16).ok()?,
                g: u8::from_str_radix(&hex[2..4], 16).ok()?,
                b: u8::from_str_radix(&hex[4..6], 16).ok()?,
                a,
            });
        }
        return None;
    }
    let lower = s.to_ascii_lowercase();
    if lower == "transparent" {
        return Some(Rgba {
            r: 0,
            g: 0,
            b: 0,
            a: 0.0,
        });
    }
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
            let a = if parts.len() >= 4 {
                if let Some(pct) = parts[3].strip_suffix('%') {
                    pct.parse::<f64>().ok()?.clamp(0.0, 100.0) / 100.0
                } else {
                    parts[3].parse::<f64>().ok()?.clamp(0.0, 1.0)
                }
            } else {
                1.0
            };
            return Some(Rgba { r, g, b, a });
        }
    }
    None
}

fn parse_json_rgba(val: &Value) -> Option<Rgba> {
    match val {
        Value::String(s) => parse_rgba(s),
        Value::Array(arr) if arr.len() >= 3 => {
            let r = arr[0].as_f64()?.clamp(0.0, 255.0).round() as u8;
            let g = arr[1].as_f64()?.clamp(0.0, 255.0).round() as u8;
            let b = arr[2].as_f64()?.clamp(0.0, 255.0).round() as u8;
            let a = arr.get(3).and_then(Value::as_f64).unwrap_or(1.0).clamp(0.0, 1.0);
            Some(Rgba { r, g, b, a })
        }
        _ => None,
    }
}

/// Normaliza uma string de cor (`#rgb`, `#rrggbb`, `#rrggbbaa`, `rgb(...)`, `rgba(...)`) para `#rrggbb`.
pub fn parse_hex_color(raw: &str) -> Option<String> {
    parse_rgba(raw).map(Rgba::to_opaque_hex)
}

fn hex_to_rgb(raw: &str) -> (u8, u8, u8) {
    if let Some(c) = parse_rgba(raw) {
        (c.r, c.g, c.b)
    } else {
        (24, 24, 27)
    }
}

fn is_dark_color(raw: &str) -> bool {
    let (r, g, b) = hex_to_rgb(raw);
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

fn sanitize_css_bg_position(raw: &str) -> String {
    let allowed = |t: &str| matches!(t, "left" | "right" | "center" | "top" | "bottom");
    let parts: Vec<&str> = raw
        .split_whitespace()
        .filter(|t| allowed(&t.to_ascii_lowercase()))
        .collect();
    if parts.is_empty() {
        "right top".to_string()
    } else {
        parts.join(" ").to_ascii_lowercase()
    }
}

fn sanitize_css_bg_repeat(raw: &str) -> String {
    let l = raw.trim().to_ascii_lowercase();
    match l.as_str() {
        "repeat" | "repeat-x" | "repeat-y" | "no-repeat" => l,
        _ => "no-repeat".to_string(),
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

struct PendingBgLayer {
    archive_path: String,
    position: String,
    repeat: String,
}

fn manifest_to_theme(
    manifest: &Value,
    source: ThemeSource,
    fallback_name: &str,
    source_url: Option<String>,
) -> Result<(KlyroTheme, Vec<PendingBgLayer>)> {
    let theme_obj = manifest
        .get("theme")
        .ok_or_else(|| anyhow!("manifest.json não contém uma seção \"theme\"."))?;
    let colors = theme_obj.get("colors").and_then(Value::as_object);
    let get_rgba = |keys: &[&str]| -> Option<Rgba> {
        let map = colors?;
        for k in keys {
            if let Some(v) = map.get(*k).and_then(parse_json_rgba) {
                return Some(v);
            }
        }
        None
    };
    let get_visible_rgba = |keys: &[&str]| -> Option<Rgba> {
        let map = colors?;
        for k in keys {
            if let Some(v) = map.get(*k).and_then(parse_json_rgba)
                && v.a >= 0.08
            {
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

    let frame_rgba = get_visible_rgba(&["frame", "accentcolor", "frame_inactive"]).unwrap_or(Rgba {
        r: 28,
        g: 28,
        b: 32,
        a: 1.0,
    });
    let frame_bg = frame_rgba.to_opaque_hex();
    let is_dark = is_dark_color(&frame_bg);
    let mix_target = if is_dark { "#ffffff" } else { "#000000" };

    // Preserva transparência real do Firefox (`rgba(96, 88, 86, 0)` -> `transparent`)!
    let toolbar_bg = match get_rgba(&["toolbar"]) {
        Some(c) if c.a < 0.05 => "transparent".to_string(),
        Some(c) => c.to_css(),
        None => get_rgba(&["ntp_background"])
            .map(Rgba::to_css)
            .unwrap_or_else(|| blend_hex(&frame_bg, mix_target, 0.06)),
    };

    let sidebar_bg = match get_rgba(&["sidebar"]) {
        Some(c) if c.a < 0.05 => "transparent".to_string(),
        Some(c) => c.to_css(),
        None => frame_bg.clone(),
    };

    let view_bg = get_visible_rgba(&["ntp_background", "sidebar", "frame"])
        .map(Rgba::to_opaque_hex)
        .unwrap_or_else(|| frame_bg.clone());

    let url_bg = get_rgba(&["toolbar_field", "omnibox_background"])
        .map(Rgba::to_css)
        .unwrap_or_else(|| blend_hex(&frame_bg, mix_target, 0.12));

    let url_fg = get_visible_rgba(&["toolbar_field_text", "omnibox_text"]).map(Rgba::to_css);
    let url_border = get_rgba(&["toolbar_field_border"]).map(Rgba::to_css);
    let url_border_focus = get_visible_rgba(&["toolbar_field_border_focus"]).map(Rgba::to_css);

    let card_bg = blend_hex(&view_bg, mix_target, if is_dark { 0.08 } else { 0.04 });
    let popover_bg = get_visible_rgba(&["popup"])
        .map(Rgba::to_css)
        .unwrap_or_else(|| blend_hex(&frame_bg, mix_target, 0.05));
    let popover_fg = get_visible_rgba(&["popup_text"]).map(Rgba::to_css);
    let popover_border = get_rgba(&["popup_border"]).map(Rgba::to_css);

    let separator_color = get_rgba(&["toolbar_bottom_separator"]).map(Rgba::to_css);
    let sidebar_border_color = get_rgba(&["sidebar_border"]).map(Rgba::to_css);
    let border_color = get_visible_rgba(&[
        "toolbar_field_border",
        "popup_border",
        "toolbar_bottom_separator",
        "toolbar_vertical_separator",
    ])
    .map(Rgba::to_opaque_hex)
    .unwrap_or_else(|| blend_hex(&frame_bg, mix_target, if is_dark { 0.18 } else { 0.14 }));

    let fg_color = get_visible_rgba(&[
        "toolbar_text",
        "tab_text",
        "tab_background_text",
        "textcolor",
        "ntp_text",
    ])
    .map(Rgba::to_opaque_hex)
    .unwrap_or_else(|| {
        if is_dark {
            "#f4f4f5".into()
        } else {
            "#18181b".into()
        }
    });
    let sidebar_fg = get_visible_rgba(&["sidebar_text"]).map(Rgba::to_css);
    let icon_color = get_visible_rgba(&["icons"]).map(Rgba::to_css);
    let icon_attention_color = get_visible_rgba(&["icons_attention"]).map(Rgba::to_css);
    let button_hover_bg = get_rgba(&["button_background_hover"]).map(Rgba::to_css);

    let accent_color = get_visible_rgba(&[
        "tab_line",
        "tab_loading",
        "icons_attention",
        "toolbar_field_border_focus",
        "ntp_link",
        "tab_selected",
    ])
    .map(Rgba::to_opaque_hex)
    .filter(|c| c != &frame_bg)
    .unwrap_or_else(|| {
        if is_dark {
            "#34d399".into()
        } else {
            "#10b981".into()
        }
    });

    // Extrai TODAS as camadas de fundo (`additional_backgrounds` + `theme_frame`/`headerURL`)
    // preservando alinhamento e tiling exatos do Firefox.
    let mut pending_layers = Vec::new();
    let mut has_theme_frame = false;
    let props = theme_obj.get("properties").and_then(Value::as_object);
    let alignments = props
        .and_then(|p| p.get("additional_backgrounds_alignment"))
        .and_then(Value::as_array);
    let tilings = props
        .and_then(|p| p.get("additional_backgrounds_tiling"))
        .and_then(Value::as_array);

    if let Some(imgs) = theme_obj.get("images").and_then(Value::as_object) {
        if let Some(frame_img) = imgs
            .get("theme_frame")
            .or_else(|| imgs.get("headerURL"))
            .and_then(Value::as_str)
            .map(|s| s.trim_start_matches("./"))
            .filter(|s| !s.is_empty() && !s.contains(".."))
        {
            has_theme_frame = true;
            pending_layers.push(PendingBgLayer {
                archive_path: frame_img.to_string(),
                position: "right top".to_string(),
                repeat: "no-repeat".to_string(),
            });
        }
        if let Some(arr) = imgs.get("additional_backgrounds").and_then(Value::as_array) {
            for (idx, item) in arr.iter().enumerate() {
                if pending_layers.len() >= MAX_BG_LAYERS {
                    break;
                }
                let Some(rel) = item
                    .as_str()
                    .map(|s| s.trim_start_matches("./"))
                    .filter(|s| !s.is_empty() && !s.contains(".."))
                else {
                    continue;
                };
                let pos = alignments
                    .and_then(|a| a.get(idx))
                    .and_then(Value::as_str)
                    .map(sanitize_css_bg_position)
                    .unwrap_or_else(default_bg_position);
                let rep = tilings
                    .and_then(|t| t.get(idx))
                    .and_then(Value::as_str)
                    .map(sanitize_css_bg_repeat)
                    .unwrap_or_else(default_bg_repeat);
                pending_layers.push(PendingBgLayer {
                    archive_path: rel.to_string(),
                    position: pos,
                    repeat: rep,
                });
            }
        }
    }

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
        url_fg,
        url_border,
        url_border_focus,
        card_bg,
        popover_bg,
        popover_fg,
        popover_border,
        border_color,
        separator_color,
        sidebar_border_color,
        fg_color,
        sidebar_fg,
        icon_color,
        icon_attention_color,
        button_hover_bg,
        accent_color,
        frame_image: None,
        bg_layers: Vec::new(),
        has_theme_frame,
        source_url,
    };
    Ok((theme, pending_layers))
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
    let (mut theme, pending_layers) =
        manifest_to_theme(&manifest, source, fallback_name, source_url)?;

    let target_dir = themes_dir.join(&theme.id);
    let _ = fs::remove_dir_all(&target_dir);
    fs::create_dir_all(&target_dir)?;

    for (idx, layer) in pending_layers.into_iter().enumerate() {
        let Ok(img_file) = archive.by_name(&layer.archive_path) else {
            continue;
        };
        let ext = Path::new(&layer.archive_path)
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .filter(|e| matches!(e.as_str(), "png" | "jpg" | "jpeg" | "webp" | "svg" | "gif"));
        let Some(ext) = ext else { continue };
        let mut img_bytes = Vec::new();
        img_file
            .take(MAX_IMAGE_BYTES as u64 + 1)
            .read_to_end(&mut img_bytes)?;
        if !img_bytes.is_empty() && img_bytes.len() <= MAX_IMAGE_BYTES {
            let dst_img = target_dir.join(format!("bg_{idx}.{ext}"));
            fs::write(&dst_img, &img_bytes)?;
            if theme.frame_image.is_none() {
                theme.frame_image = Some(dst_img.clone());
            }
            theme.bg_layers.push(ThemeBgLayer {
                path: dst_img,
                position: layer.position,
                repeat: layer.repeat,
            });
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
/// Remove qualquer caminho de imagem que escape da pasta do próprio tema (proteção contra symlink/path traversal).
pub fn list_installed_themes(themes_dir: &Path) -> Vec<KlyroTheme> {
    let mut out = Vec::new();
    let Ok(entries) = fs::read_dir(themes_dir) else {
        return out;
    };
    for entry in entries.flatten() {
        let dir = entry.path();
        let toml_path = dir.join("theme.toml");
        if toml_path.is_file()
            && let Ok(raw) = fs::read_to_string(&toml_path)
            && let Ok(mut theme) = toml::from_str::<KlyroTheme>(&raw)
        {
            sanitize_theme_paths(&dir, &mut theme);
            out.push(theme);
        }
    }
    out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    out
}

fn sanitize_theme_paths(theme_dir: &Path, theme: &mut KlyroTheme) {
    let Ok(canon_dir) = fs::canonicalize(theme_dir) else {
        theme.frame_image = None;
        theme.bg_layers.clear();
        return;
    };
    let is_inside = |p: &Path| -> bool {
        fs::canonicalize(p)
            .map(|c| c.starts_with(&canon_dir) && c.is_file())
            .unwrap_or(false)
    };
    if theme.frame_image.as_deref().is_some_and(|p| !is_inside(p)) {
        theme.frame_image = None;
    }
    theme.bg_layers.retain(|l| is_inside(&l.path));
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

fn escape_css_uri(path: &Path) -> String {
    format!("file://{}", path.display())
        .replace('\\', "%5C")
        .replace('\'', "%27")
        .replace('"', "%22")
        .replace(')', "%29")
        .replace(' ', "%20")
        .replace(['\n', '\r'], "")
}

/// Gera overrides CSS GTK4/libadwaita fiéis aos temas do Firefox e Chrome
/// (preservando RGBA real, múltiplas camadas `additional_backgrounds`, ícones e bordas).
pub fn generate_theme_css(theme: Option<&KlyroTheme>, accent_override: Option<&str>) -> String {
    let mut css = String::new();
    let accent = accent_override
        .and_then(parse_hex_color)
        .or_else(|| theme.map(|t| t.accent_color.clone()));

    if let Some(t) = theme {
        let header_bg = if t.toolbar_bg == "transparent" {
            "transparent".to_string()
        } else {
            t.toolbar_bg.clone()
        };
        let header_border = match &t.separator_color {
            Some(c) if c.ends_with(", 0.000)") => "transparent".to_string(),
            Some(c) => c.clone(),
            None => format!("alpha({}, 0.55)", t.border_color),
        };
        let sidebar_border = match &t.sidebar_border_color {
            Some(c) if c.ends_with(", 0.000)") => "transparent".to_string(),
            Some(c) => c.clone(),
            None => format!("alpha({}, 0.55)", t.border_color),
        };
        let has_layers = !t.bg_layers.is_empty();
        // Quando há camadas no canvas unificado (header + sidebar), a sidebar fica transparente
        // no topo se não houver cor explícita diferente, deixando a arte aparecer sem corte.
        let sidebar_css_bg = if has_layers && t.sidebar_bg == t.frame_bg {
            "transparent".to_string()
        } else if has_layers {
            "transparent".to_string()
        } else {
            t.sidebar_bg.clone()
        };
        let popover_border = t
            .popover_border
            .as_deref()
            .unwrap_or(&t.border_color);
        let popover_fg = t.popover_fg.as_deref().unwrap_or(&t.fg_color);
        let url_fg = t.url_fg.as_deref().unwrap_or(&t.fg_color);
        let url_border = t.url_border.as_deref().unwrap_or(&t.border_color);
        let url_focus = t
            .url_border_focus
            .as_deref()
            .or(accent.as_deref())
            .unwrap_or(&t.accent_color);
        let sidebar_fg = t.sidebar_fg.as_deref().unwrap_or(&t.fg_color);

        css.push_str(&format!(
            "@define-color window_bg_color {frame};\n\
             @define-color window_fg_color {fg};\n\
             @define-color view_bg_color {view};\n\
             @define-color view_fg_color {fg};\n\
             @define-color headerbar_bg_color {frame};\n\
             @define-color headerbar_fg_color {fg};\n\
             @define-color sidebar_bg_color {sidebar_raw};\n\
             @define-color sidebar_fg_color {sidebar_fg};\n\
             @define-color card_bg_color {card};\n\
             @define-color card_fg_color {fg};\n\
             @define-color popover_bg_color {popover};\n\
             @define-color popover_fg_color {popover_fg};\n\
             @define-color borders {border};\n\
             window.background {{ background-color: {frame}; color: {fg}; }}\n\
             .klyro-chrome-root {{ background-color: {frame}; }}\n\
             .klyro-headerbar {{ background-color: {header_bg}; background-image: none; box-shadow: none; border-bottom-color: {header_border}; color: {fg}; }}\n\
             .klyro-sidebar {{ background-color: {sidebar_css_bg}; background-image: none; border-right-color: {sidebar_border}; color: {sidebar_fg}; }}\n\
             .klyro-tabs-scroll, .klyro-tabs-scroll viewport {{ background: transparent; }}\n\
             .klyro-url-box {{ background-color: {url_bg}; border: 1.5px solid {url_border}; color: {url_fg}; }}\n\
             .klyro-url-box:focus-within {{ border-color: {url_focus}; }}\n\
             .klyro-url-entry {{ color: {url_fg}; caret-color: {url_fg}; }}\n\
             .klyro-ctx-menu > contents, .klyro-autocomplete > contents, .klyro-shield-popover contents {{ background-color: {popover}; color: {popover_fg}; border-color: {popover_border}; }}\n\
             .klyro-tab-title {{ color: {sidebar_fg}; }}\n",
            frame = t.frame_bg,
            fg = t.fg_color,
            view = t.view_bg,
            sidebar_raw = if t.sidebar_bg == "transparent" {
                &t.frame_bg
            } else {
                &t.sidebar_bg
            },
            sidebar_fg = sidebar_fg,
            card = t.card_bg,
            popover = t.popover_bg,
            popover_fg = popover_fg,
            popover_border = popover_border,
            border = t.border_color,
            header_bg = header_bg,
            header_border = header_border,
            sidebar_css_bg = sidebar_css_bg,
            sidebar_border = sidebar_border,
            url_bg = t.url_bg,
            url_fg = url_fg,
            url_border = url_border,
            url_focus = url_focus,
        ));

        if let Some(icon_c) = &t.icon_color {
            css.push_str(&format!(
                ".klyro-nav-btn, .klyro-nav-btn image, .klyro-bottom-bar button, .klyro-bottom-bar button image, .klyro-pinned-newtab button, .klyro-pinned-newtab button image, .klyro-url-box button, .klyro-url-box button image, .klyro-shield-btn.active, .klyro-shield-btn.local {{ color: {icon_c}; }}\n"
            ));
        }
        if let Some(att_c) = &t.icon_attention_color {
            css.push_str(&format!(
                ".klyro-headerbar windowcontrols button {{ color: {fg}; }}\n\
                 .klyro-shield-btn.paused {{ color: {att_c}; }}\n",
                fg = t.fg_color,
            ));
        }
        if let Some(hover_c) = &t.button_hover_bg {
            css.push_str(&format!(
                ".klyro-nav-btn:hover, .klyro-bottom-bar button:hover, .klyro-pinned-newtab button:hover, .klyro-rail-tab:hover {{ background-color: {hover_c}; }}\n"
            ));
        }

        // Camadas de imagem do Firefox/Chrome aplicadas no canvas unificado (header + sidebar),
        // mantendo tamanho nativo (sem esticar com `cover` e sem película cinza!).
        if has_layers {
            let mut imgs = Vec::new();
            let mut pos = Vec::new();
            let mut reps = Vec::new();
            for layer in &t.bg_layers {
                if layer.path.is_file() {
                    imgs.push(format!("url('{}')", escape_css_uri(&layer.path)));
                    pos.push(layer.position.clone());
                    reps.push(layer.repeat.clone());
                }
            }
            if !imgs.is_empty() {
                css.push_str(&format!(
                    ".klyro-chrome-root {{ background-image: {}; background-position: {}; background-repeat: {}; background-size: auto; }}\n",
                    imgs.join(", "),
                    pos.join(", "),
                    reps.join(", "),
                ));
            }
        } else if let Some(img) = &t.frame_image
            && img.is_file()
        {
            css.push_str(&format!(
                ".klyro-chrome-root {{ background-image: url('{}'); background-position: right top; background-repeat: no-repeat; background-size: auto; }}\n",
                escape_css_uri(img),
            ));
        }
    }

    if let Some(acc) = accent {
        css.push_str(&format!(
            "@define-color accent_color {acc};\n\
             @define-color accent_bg_color {acc};\n\
             .klyro-status-pill {{ background-color: alpha({acc}, 0.22); color: {acc}; }}\n\
             .klyro-rail-tab.active {{ background-color: alpha({acc}, 0.22); border: 1.5px solid {acc}; }}\n\
             .klyro-tab-row.active {{ background-color: alpha({acc}, 0.22); box-shadow: inset 2px 0 0 {acc}; }}\n\
             .klyro-tab-overlay-btn.audio {{ border-color: alpha({acc}, 0.72); color: {acc}; }}\n\
             .klyro-tab-audio-btn {{ color: {acc}; }}\n\
             .klyro-conn-secure {{ color: {acc}; }}\n"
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
        assert!(css.contains(".klyro-headerbar { background-color: #1c202c;"));
        assert!(css.contains("@define-color accent_color #78b4ff;"));
    }

    #[test]
    fn preserves_firefox_rgba_icons_and_additional_backgrounds() {
        let mut zip_buf = Vec::new();
        {
            let mut zw = zip::ZipWriter::new(Cursor::new(&mut zip_buf));
            let opts = zip::write::SimpleFileOptions::default();
            zw.start_file("manifest.json", opts).unwrap();
            zw.write_all(
                br##"{"name":"Praise Test","theme":{"images":{"additional_backgrounds":["a.png","b.png"]},"properties":{"additional_backgrounds_alignment":["right top","left top"],"additional_backgrounds_tiling":["no-repeat","no-repeat"]},"colors":{"frame":"rgb(58, 31, 44)","toolbar":"rgba(96, 88, 86, 0)","toolbar_field":"rgba(0, 0, 0, 0.34)","toolbar_field_text":"rgb(249, 171, 103)","toolbar_field_border":"rgba(251, 3, 99, 0.99)","icons":"rgba(30, 185, 27, 0.98)","tab_line":"rgb(255, 65, 116)","toolbar_bottom_separator":"rgba(255, 0, 103, 0)"}}}"##,
            )
            .unwrap();
            zw.start_file("a.png", opts).unwrap();
            zw.write_all(b"\x89PNG\r\n\x1a\nfakea").unwrap();
            zw.start_file("b.png", opts).unwrap();
            zw.write_all(b"\x89PNG\r\n\x1a\nfakeb").unwrap();
            zw.finish().unwrap();
        }
        let dir = tempfile::tempdir().unwrap();
        let installed =
            install_theme_from_archive(dir.path(), &zip_buf, ThemeSource::Firefox, "FF", None)
                .unwrap();
        assert_eq!(installed.toolbar_bg, "transparent");
        assert_eq!(installed.url_bg, "rgba(0, 0, 0, 0.340)");
        assert_eq!(installed.bg_layers.len(), 2);
        assert_eq!(installed.bg_layers[0].position, "right top");
        assert_eq!(installed.bg_layers[1].position, "left top");
        assert_eq!(installed.icon_color.as_deref(), Some("rgba(30, 185, 27, 0.980)"));

        let css = generate_theme_css(Some(&installed), None);
        assert!(css.contains("background-position: right top, left top;"));
        assert!(css.contains("background-repeat: no-repeat, no-repeat;"));
        assert!(css.contains("rgba(30, 185, 27, 0.980)"));
        assert!(css.contains("border-bottom-color: transparent;"));
        assert!(!css.contains("linear-gradient"));
    }

    #[test]
    fn rejects_theme_layer_paths_outside_theme_dir() {
        let base = tempfile::tempdir().unwrap();
        let theme_dir = base.path().join("evil-theme");
        fs::create_dir_all(&theme_dir).unwrap();
        let outside = base.path().join("secret.png");
        fs::write(&outside, b"\x89PNG\r\n\x1a\n").unwrap();
        let inside = theme_dir.join("ok.png");
        fs::write(&inside, b"\x89PNG\r\n\x1a\n").unwrap();

        let mut theme = KlyroTheme {
            frame_image: Some(outside.clone()),
            bg_layers: vec![
                ThemeBgLayer {
                    path: outside,
                    position: "right top".into(),
                    repeat: "no-repeat".into(),
                },
                ThemeBgLayer {
                    path: inside.clone(),
                    position: "left top".into(),
                    repeat: "no-repeat".into(),
                },
            ],
            ..KlyroTheme::builtins().into_iter().next().unwrap()
        };
        sanitize_theme_paths(&theme_dir, &mut theme);
        assert!(theme.frame_image.is_none());
        assert_eq!(theme.bg_layers.len(), 1);
        assert_eq!(theme.bg_layers[0].path, inside);
    }
}
