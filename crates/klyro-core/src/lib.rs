//! Núcleo do navegador Klyro.
//!
//! Centraliza configuração, resolução de URL/busca (Bing), gerenciamento e hibernação de abas,
//! armazenamento SQLite (favoritos, histórico, downloads e sessão), bloqueador nativo `adblock-rust`,
//! cofre de senhas criptografado integrado ao KWallet/Secret Service, importador do Firefox
//! (CSV e perfil direto com `libnss3` + `places.sqlite`) e flags otimizadas para CEF/Chromium.

pub mod adblock_engine;
pub mod bitwarden;
pub mod cef_flags;
pub mod config;
pub mod dead_keys;
pub mod firefox_import;
pub mod storage;
pub mod tabs;
pub mod themes;
pub mod url_bar;
pub mod vault;

pub use adblock_engine::{
    AdblockEngine, DEFAULT_FILTER_LISTS, DEFAULT_RESOURCES_FILENAME, DEFAULT_RESOURCES_URL,
    HtmlScriptletInjectStream, YoutubeJsonPruneStream,
};
pub use bitwarden::{
    BitwardenBackend, BitwardenEntry, BitwardenSecret, BitwardenStatus, bitwarden_get_password,
    bitwarden_get_secret, bitwarden_list, bitwarden_list_for_url, bitwarden_list_secrets,
    bitwarden_lock, bitwarden_status, bitwarden_sync, bitwarden_unlock,
    bitwarden_unlock_with_password, filter_query_for_url, import_bitwarden_into_local_vault,
    import_entries_into_bitwarden,
};
pub use cef_flags::{build_cef_switches, detect_system_scale_factor, sync_cef_local_state_dns};
pub use config::{DEFAULT_DOH_TEMPLATES, KlyroConfig, KlyroPaths, SearchEngine, ThemeMode};
pub use dead_keys::{
    DeadKey, compose_dead_key, is_windows_modifier_vk, is_x11_modifier_keysym, x11_keysym_to_char,
};
pub use firefox_import::{
    FirefoxImportSummary, FirefoxProfile, HELPER_FLAG_READ_FF_LOGINS, discover_firefox_profiles,
    import_bookmarks_from_profile, import_history_from_profile, import_passwords_from_csv,
    import_passwords_from_profile, import_passwords_from_profile_isolated,
    read_passwords_from_profile, read_passwords_from_profile_isolated,
    run_firefox_logins_helper_from_stdin,
};
pub use storage::{
    BookmarkEntry, DownloadEntry, DownloadStatus, HistoryClearRange, HistoryEntry, SessionTab,
    Storage, UrlSuggestion,
};
pub use tabs::{TabEntry, TabId, TabManager};
pub use themes::{
    KlyroTheme, ThemeBgLayer, ThemeSource, chrome_crx_download_url, delete_installed_theme,
    extract_zip_from_crx, generate_theme_css, install_theme_from_archive, list_installed_themes,
    load_theme_by_id, parse_chrome_id_or_url, parse_firefox_slug_or_url, parse_hex_color,
};
pub use url_bar::{extract_host, extract_origin, is_external_protocol_url, resolve_input};
pub use vault::{PasswordEntry, PasswordVault, generate_password};
