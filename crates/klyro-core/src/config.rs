use crate::url_bar::extract_origin;
use anyhow::{Context, Result};
use directories::ProjectDirs;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Write;
use std::path::PathBuf;

/// Tema visual da interface nativa do Klyro.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ThemeMode {
    #[default]
    Dark,
    Light,
    System,
}

impl ThemeMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Dark => "Escuro",
            Self::Light => "Claro",
            Self::System => "Seguir sistema",
        }
    }
}

/// Mecanismo de busca padrão na barra de endereço.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SearchEngine {
    #[default]
    Bing,
    Google,
    DuckDuckGo,
    Brave,
}

impl SearchEngine {
    pub fn label(self) -> &'static str {
        match self {
            Self::Bing => "Bing",
            Self::Google => "Google",
            Self::DuckDuckGo => "DuckDuckGo",
            Self::Brave => "Brave Search",
        }
    }

    pub fn search_url(self, encoded_query: &str) -> String {
        match self {
            Self::Bing => format!("https://www.bing.com/search?q={encoded_query}"),
            Self::Google => format!("https://www.google.com/search?q={encoded_query}"),
            Self::DuckDuckGo => format!("https://duckduckgo.com/?q={encoded_query}"),
            Self::Brave => format!("https://search.brave.com/search?q={encoded_query}"),
        }
    }
}

/// Servidores DNS-over-HTTPS (RFC 8484) em ordem de prioridade:
/// 1º Cloudflare (`1.1.1.1`) como principal, 2º Google (`8.8.8.8`) como fallback automático.
/// O uso de IPs literais com certificado TLS SAN dispensa bootstrap pelo DNS da operadora.
pub const DEFAULT_DOH_TEMPLATES: &str =
    "https://1.1.1.1/dns-query{?dns} https://8.8.8.8/dns-query{?dns}";

/// Configurações persistidas em `~/.config/klyro/config.toml`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct KlyroConfig {
    pub theme: ThemeMode,
    /// ID do tema customizado/loja (Firefox AMO ou Chrome Web Store) em `~/.config/klyro/themes/<id>`.
    pub theme_id: Option<String>,
    /// Cor de destaque opcional em hex (ex.: `"#34d399"`).
    pub accent_color: Option<String>,
    /// Força modo escuro seletivo do Chromium (`WebContentsForceDark`) em todos os sites.
    pub force_dark_web: bool,
    pub search_engine: SearchEngine,
    pub home_url: String,
    pub restore_session: bool,
    pub sidebar_collapsed: bool,
    pub sidebar_width: i32,

    /// Bloqueador nativo `adblock-rust` antes do V8 compilar scripts.
    pub adblock_enabled: bool,
    pub adblock_allowlist: BTreeSet<String>,

    /// Permissões concedidas permanentemente por origem (ex.: `"https://web.whatsapp.com"` -> `{"mic"}`).
    pub allowed_site_permissions: BTreeMap<String, BTreeSet<String>>,

    /// Esconde prateleiras, cards, abas e botões do YouTube Shorts (com efeito imediato).
    pub block_youtube_shorts: bool,

    /// Usa DNS-over-HTTPS nativo com Cloudflare (`1.1.1.1`) como primário e Google (`8.8.8.8`) como fallback.
    pub secure_dns_enabled: bool,

    /// Hibernação automática de abas inativas (padrão: 10 minutos).
    pub hibernation_enabled: bool,
    pub hibernation_minutes: u64,

    /// Otimizações de hardware / GPU / rede.
    pub hardware_video_decode: bool,
    pub gpu_rasterization: bool,
    pub enable_quic: bool,
    pub low_ram_mode: bool,

    /// Limpeza automática da área de transferência após copiar senha (segundos).
    pub clipboard_clear_seconds: u64,
    pub download_dir: Option<PathBuf>,
    /// Pergunta se deseja baixar e onde salvar antes de iniciar cada download.
    pub ask_before_download: bool,
}

impl Default for KlyroConfig {
    fn default() -> Self {
        Self {
            theme: ThemeMode::Dark,
            theme_id: None,
            accent_color: None,
            force_dark_web: true,
            search_engine: SearchEngine::Bing,
            home_url: "about:blank".to_string(),
            restore_session: true,
            sidebar_collapsed: false,
            sidebar_width: 248,
            adblock_enabled: true,
            adblock_allowlist: BTreeSet::new(),
            allowed_site_permissions: BTreeMap::new(),
            block_youtube_shorts: true,
            secure_dns_enabled: true,
            hibernation_enabled: true,
            hibernation_minutes: 10,
            hardware_video_decode: true,
            gpu_rasterization: true,
            enable_quic: true,
            low_ram_mode: true,
            clipboard_clear_seconds: 30,
            download_dir: None,
            ask_before_download: true,
        }
    }
}

impl KlyroConfig {
    pub fn load(paths: &KlyroPaths) -> Result<Self> {
        if !paths.config_file.exists() {
            let cfg = Self::default();
            cfg.save(paths)?;
            return Ok(cfg);
        }
        let raw = fs::read_to_string(&paths.config_file)
            .with_context(|| format!("Falha ao ler {}", paths.config_file.display()))?;
        let mut cfg: Self = toml::from_str(&raw).unwrap_or_else(|err| {
            tracing::warn!("Configuração inválida ({err}), salvando backup e restaurando padrões.");
            let backup = paths.config_file.with_extension("toml.bak");
            let _ = fs::copy(&paths.config_file, backup);
            Self::default()
        });
        cfg.sidebar_width = cfg.sidebar_width.clamp(160, 520);
        cfg.hibernation_minutes = cfg.hibernation_minutes.clamp(1, 24 * 60);
        cfg.clipboard_clear_seconds = cfg.clipboard_clear_seconds.clamp(5, 600);
        if cfg
            .download_dir
            .as_ref()
            .is_some_and(|p| p.as_os_str().is_empty())
        {
            cfg.download_dir = None;
        }
        Ok(cfg)
    }

    pub fn save(&self, paths: &KlyroPaths) -> Result<()> {
        let parent = paths
            .config_file
            .parent()
            .context("config.toml sem diretório pai")?;
        fs::create_dir_all(parent)?;
        let content = toml::to_string_pretty(self).context("Falha ao serializar config.toml")?;
        let mut tmp = tempfile::Builder::new()
            .prefix("config.")
            .suffix(".tmp")
            .tempfile_in(parent)
            .context("Falha ao criar arquivo temporário para config.toml")?;
        tmp.write_all(content.as_bytes())?;
        tmp.as_file().sync_all()?;
        tmp.persist(&paths.config_file)
            .map_err(|e| anyhow::anyhow!("Falha ao gravar {}: {}", paths.config_file.display(), e.error))?;
        Ok(())
    }

    fn normalize_perm_origin(origin: &str) -> String {
        extract_origin(origin).unwrap_or_else(|| origin.trim().trim_end_matches('/').to_ascii_lowercase())
    }

    pub fn is_site_permission_allowed(&self, origin: &str, perm: &str) -> bool {
        let key = Self::normalize_perm_origin(origin);
        if key.is_empty() {
            return false;
        }
        self.allowed_site_permissions
            .get(&key)
            .or_else(|| self.allowed_site_permissions.get(origin))
            .is_some_and(|set| set.contains(perm))
    }

    pub fn set_site_permission(&mut self, origin: &str, perm: &str, allowed: bool) {
        let key = Self::normalize_perm_origin(origin);
        if key.is_empty() {
            return;
        }
        if allowed {
            self.allowed_site_permissions
                .entry(key)
                .or_default()
                .insert(perm.to_string());
        } else if let Some(set) = self.allowed_site_permissions.get_mut(&key) {
            set.remove(perm);
            if set.is_empty() {
                self.allowed_site_permissions.remove(&key);
            }
        }
    }

    pub fn resolved_download_dir(&self) -> PathBuf {
        if let Some(dir) = &self.download_dir
            && !dir.as_os_str().is_empty()
        {
            return dir.clone();
        }
        if let Some(user_dirs) = directories::UserDirs::new()
            && let Some(dl) = user_dirs.download_dir()
        {
            return dl.to_path_buf();
        }
        std::env::var_os("HOME")
            .map(|h| PathBuf::from(h).join("Downloads"))
            .unwrap_or_else(|| PathBuf::from("."))
    }
}

/// Diretórios XDG do Klyro no Linux.
#[derive(Debug, Clone)]
pub struct KlyroPaths {
    pub config_dir: PathBuf,
    pub config_file: PathBuf,
    pub themes_dir: PathBuf,
    pub data_dir: PathBuf,
    pub cache_dir: PathBuf,
    pub db_file: PathBuf,
    pub vault_file: PathBuf,
    pub adblock_dir: PathBuf,
    pub cef_profile_dir: PathBuf,
    pub cef_cache_dir: PathBuf,
}

impl KlyroPaths {
    pub fn discover() -> Result<Self> {
        let proj = ProjectDirs::from("br", "klyro", "klyro")
            .context("Não foi possível determinar os diretórios XDG do usuário")?;
        let config_dir = proj.config_dir().to_path_buf();
        let data_dir = proj.data_local_dir().to_path_buf();
        let cache_dir = proj.cache_dir().to_path_buf();
        let paths = Self {
            config_file: config_dir.join("config.toml"),
            themes_dir: config_dir.join("themes"),
            db_file: data_dir.join("klyro.sqlite3"),
            vault_file: data_dir.join("vault.bin"),
            adblock_dir: data_dir.join("adblock"),
            cef_profile_dir: data_dir.join("cef-profile"),
            cef_cache_dir: cache_dir.join("cef-cache"),
            config_dir,
            data_dir,
            cache_dir,
        };
        paths.ensure_dirs()?;
        Ok(paths)
    }

    pub fn ensure_dirs(&self) -> Result<()> {
        for dir in [
            &self.config_dir,
            &self.themes_dir,
            &self.data_dir,
            &self.cache_dir,
            &self.adblock_dir,
            &self.cef_profile_dir,
            &self.cef_cache_dir,
        ] {
            fs::create_dir_all(dir)
                .with_context(|| format!("Falha ao criar diretório {}", dir.display()))?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o700));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_without_ask_before_download_defaults_to_true() {
        let cfg: KlyroConfig = toml::from_str("theme = \"dark\"\n").unwrap();
        assert!(cfg.ask_before_download);
    }
}
