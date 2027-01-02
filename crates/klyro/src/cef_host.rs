use klyro_core::{AdblockEngine, KlyroConfig, KlyroPaths, TabId, ThemeMode, build_cef_switches};
use std::collections::HashMap;
use std::sync::mpsc::{self, Receiver, Sender};

/// Atalhos de navegação encaminhados do CEF para a interface GTK4 quando o viewport tem foco X11.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrowserShortcut {
    NextTab,
    PrevTab,
    SwitchToTab(usize),
    SwitchToLastTab,
    CloseTab,
    NewTab,
    NewIncognitoTab,
    ReopenClosedTab,
    FocusUrlBar,
    Reload,
    HardReload,
    GoBack,
    GoForward,
    GoHome,
    FindInPage,
    Print,
    SavePage,
    ViewSource,
    ToggleBookmark,
    ToggleSidebar,
    ToggleFullscreen,
    OpenHistory,
    OpenBookmarks,
    OpenDownloads,
    OpenSettings,
    OpenDevTools,
    OpenPasswords,
    VideoSpeedDown,
    VideoSpeedUp,
}

/// Modo do seletor de arquivos solicitado por páginas web (`<input type="file">`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileDialogKind {
    Open,
    OpenMultiple,
    OpenFolder,
    Save,
}

/// Eventos emitidos pelo motor CEF (Chromium) para a interface nativa GTK4.
#[derive(Debug, Clone)]
#[allow(dead_code)]
pub enum BrowserEvent {
    TitleChanged { tab_id: TabId, title: String },
    UrlChanged { tab_id: TabId, url: String },
    FaviconChanged { tab_id: TabId, icon_url: String },
    AudioStateChanged { tab_id: TabId, is_audible: bool },
    ZoomChanged { tab_id: TabId, percent: u32 },
    FullscreenChanged { tab_id: TabId, fullscreen: bool },
    ShortcutRequested(BrowserShortcut),
    LoadingChanged { tab_id: TabId, is_loading: bool, can_back: bool, can_forward: bool },
    BlockedCountChanged { tab_id: TabId, count: u64 },
    NewTabRequested { url: String, incognito: bool, activate: bool },
    CopyToClipboard { text: String },
    DownloadPromptRequested {
        download_key: u32,
        url: String,
        suggested_name: String,
        default_dir: String,
        mime_type: String,
        total_bytes: i64,
        is_dangerous: bool,
    },
    DownloadStarted { download_key: u32, url: String, suggested_name: String, file_path: String, mime_type: String, total_bytes: i64 },
    DownloadUpdated { download_key: u32, received_bytes: i64, total_bytes: i64, completed: bool, cancelled: bool, failed: bool },
    CredentialsSubmitted { origin: String, username: String, password: String },
    PermissionRequested { request_id: u64, origin: String, permissions: Vec<String> },
    FileDialogRequested {
        request_id: u64,
        kind: FileDialogKind,
        title: String,
        default_path: String,
        accept_filters: Vec<String>,
    },
    BrowserClosed { tab_id: TabId },
    BrowserFocused,
}

/// Estado resumido do motor de renderização para exibição na UI.
#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct EngineStatus {
    pub cef_active: bool,
    pub cef_dir_present: bool,
    pub cef_dir_path: String,
    pub switches_summary: Vec<String>,
}

/// Geometria do viewport de conteúdo em pixels relativos à janela principal.
#[derive(Debug, Clone, Copy)]
pub struct ViewportRect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl Default for ViewportRect {
    fn default() -> Self {
        Self {
            x: 260,
            y: 0,
            width: 1100,
            height: 840,
        }
    }
}

    pub fn is_dangerous_download_name(name: &str) -> bool {
        let lower = name.to_ascii_lowercase();
        let Some(ext) = std::path::Path::new(&lower)
            .extension()
            .and_then(|e| e.to_str())
        else {
            return false;
        };
        matches!(
            ext,
            "sh" | "bash"
                | "zsh"
                | "run"
                | "appimage"
                | "bin"
                | "elf"
                | "desktop"
                | "py"
                | "pl"
                | "rb"
                | "js"
                | "mjs"
                | "cjs"
                | "exe"
                | "msi"
                | "bat"
                | "cmd"
                | "ps1"
                | "vbs"
                | "jar"
                | "scr"
                | "pif"
                | "hta"
                | "com"
                | "dll"
                | "so"
        )
    }

    pub fn sanitize_download_path(
        download_dir: &std::path::Path,
        suggested: &str,
    ) -> (String, std::path::PathBuf) {
        let raw_name = std::path::Path::new(suggested)
            .file_name()
            .and_then(|s| s.to_str())
            .map(|s| s.trim())
            .filter(|s| !s.is_empty() && *s != "." && *s != "..")
            .unwrap_or("download");
        let clean: String = raw_name
            .chars()
            .map(|c| {
                if matches!(c, '/' | '\\' | '\0') {
                    '_'
                } else {
                    c
                }
            })
            .collect();
        let clean = if clean.is_empty() || clean == "." || clean == ".." {
            "download".to_string()
        } else {
            clean
        };
        let mut candidate = download_dir.join(&clean);
        if !candidate.exists() {
            return (clean, candidate);
        }
        let p = std::path::Path::new(&clean);
        let stem = p
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("download");
        let ext = p.extension().and_then(|s| s.to_str());
        for i in 1..1000u32 {
            let numbered = match ext {
                Some(e) if !e.is_empty() => format!("{stem} ({i}).{e}"),
                _ => format!("{stem} ({i})"),
            };
            candidate = download_dir.join(&numbered);
            if !candidate.exists() {
                return (numbered, candidate);
            }
        }
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let suffix = format!("{:x}-{:x}", std::process::id(), stamp);
        let unique = match ext {
            Some(e) if !e.is_empty() => format!("{stem}-{suffix}.{e}"),
            _ => format!("{stem}-{suffix}"),
        };
        let final_path = download_dir.join(&unique);
        (unique, final_path)
    }

#[cfg(feature = "cef-backend")]
mod backend {
    use super::*;
    use crate::platform::x11;
    use cef::args::Args;
    use cef::*;
    use std::collections::{BTreeMap, BTreeSet};
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::sync::{Arc, Mutex};

    pub enum PendingPermission {
        Media {
            callback: MediaAccessCallback,
            requested: u32,
        },
        Prompt {
            callback: PermissionPromptCallback,
        },
    }

    fn normalize_origin_str(raw: &str) -> String {
        klyro_core::url_bar::extract_origin(raw)
            .unwrap_or_else(|| raw.trim_end_matches('/').to_string())
    }

    fn media_perm_names(mask: u32) -> Vec<String> {
        let mut out = Vec::new();
        if (mask & sys::cef_media_access_permission_types_t::CEF_MEDIA_PERMISSION_DEVICE_AUDIO_CAPTURE as u32) != 0 {
            out.push("mic".to_string());
        }
        if (mask & sys::cef_media_access_permission_types_t::CEF_MEDIA_PERMISSION_DEVICE_VIDEO_CAPTURE as u32) != 0 {
            out.push("camera".to_string());
        }
        if (mask & sys::cef_media_access_permission_types_t::CEF_MEDIA_PERMISSION_DESKTOP_VIDEO_CAPTURE as u32) != 0
            || (mask & sys::cef_media_access_permission_types_t::CEF_MEDIA_PERMISSION_DESKTOP_AUDIO_CAPTURE as u32) != 0
        {
            out.push("screen".to_string());
        }
        out
    }

    pub fn open_external_protocol_url(url: &str) -> bool {
        let trimmed = url.trim();
        if !klyro_core::is_external_protocol_url(trimmed) {
            return false;
        }
        let scheme = trimmed
            .split_once(':')
            .map(|(s, _)| s.to_ascii_lowercase())
            .unwrap_or_default();
        match std::process::Command::new("xdg-open")
            .arg(trimmed)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
        {
            Ok(_) => {
                tracing::info!("Protocolo externo aberto via xdg-open: {scheme}:...");
                true
            }
            Err(err) => {
                tracing::warn!("Falha ao abrir protocolo externo {scheme}: via xdg-open: {err}");
                false
            }
        }
    }

    fn is_safe_popup_url(url: &str) -> bool {
        let lower = url.trim().to_ascii_lowercase();
        lower.starts_with("http://")
            || lower.starts_with("https://")
            || lower == "about:blank"
            || lower.starts_with("blob:http://")
            || lower.starts_with("blob:https://")
    }

    fn generate_audio_token() -> String {
        use std::io::Read;
        let mut bytes = [0u8; 16];
        if let Ok(mut f) = std::fs::File::open("/dev/urandom")
            && f.read_exact(&mut bytes).is_ok()
        {
            return bytes.iter().map(|b| format!("{b:02x}")).collect();
        }
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        std::process::id().hash(&mut h);
        std::time::SystemTime::now().hash(&mut h);
        format!("{:016x}", h.finish())
    }

    fn is_youtube_host(host: &str) -> bool {
        let h = host.to_ascii_lowercase();
        h == "youtube.com"
            || h.ends_with(".youtube.com")
            || h == "youtube-nocookie.com"
            || h.ends_with(".youtube-nocookie.com")
            || h == "youtu.be"
            || h.ends_with(".youtu.be")
    }

    fn prompt_perm_names(mask: u32) -> Vec<String> {
        let mut out = Vec::new();
        if (mask & sys::cef_permission_request_types_t::CEF_PERMISSION_TYPE_MIC_STREAM as u32) != 0 {
            out.push("mic".to_string());
        }
        if (mask & sys::cef_permission_request_types_t::CEF_PERMISSION_TYPE_CAMERA_STREAM as u32) != 0
            || (mask & sys::cef_permission_request_types_t::CEF_PERMISSION_TYPE_CAMERA_PAN_TILT_ZOOM as u32) != 0
        {
            out.push("camera".to_string());
        }
        if (mask & sys::cef_permission_request_types_t::CEF_PERMISSION_TYPE_NOTIFICATIONS as u32) != 0 {
            out.push("notifications".to_string());
        }
        if (mask & sys::cef_permission_request_types_t::CEF_PERMISSION_TYPE_GEOLOCATION as u32) != 0 {
            out.push("geolocation".to_string());
        }
        out
    }

    pub fn apply_dns_preferences_on_ui_thread(secure_dns_enabled: bool) {
        let Some(pref_mgr) = preference_manager_get_global() else {
            return;
        };

        if let Some(mut v_async) = value_create() {
            v_async.set_bool(1);
            let k = CefString::from("async_dns.enabled");
            let mut err = CefString::default();
            pref_mgr.set_preference(Some(&k), Some(&mut v_async), Some(&mut err));
        }

        let (mode_str, templates_str) = if secure_dns_enabled {
            ("secure", klyro_core::DEFAULT_DOH_TEMPLATES)
        } else {
            ("off", "")
        };

        // Define `templates` antes de `mode = "secure"` para que o `StubResolverConfigReader`
        // já receba 1.1.1.1 (primário) + 8.8.8.8 (fallback) imediatamente.
        if let Some(mut v_tpl) = value_create() {
            let tpl = CefString::from(templates_str);
            v_tpl.set_string(Some(&tpl));
            let k = CefString::from("dns_over_https.templates");
            let mut err = CefString::default();
            if pref_mgr.set_preference(Some(&k), Some(&mut v_tpl), Some(&mut err)) == 0 {
                tracing::warn!("Falha ao definir dns_over_https.templates: {err}");
            }
        }

        if let Some(mut v_mode) = value_create() {
            let mode = CefString::from(mode_str);
            v_mode.set_string(Some(&mode));
            let k = CefString::from("dns_over_https.mode");
            let mut err = CefString::default();
            if pref_mgr.set_preference(Some(&k), Some(&mut v_mode), Some(&mut err)) == 0 {
                tracing::warn!("Falha ao definir dns_over_https.mode: {err}");
            } else {
                tracing::info!(
                    "DNS CEF configurado: mode={mode_str} templates=\"{templates_str}\""
                );
            }
        }
    }

    wrap_task! {
        pub struct ApplyDnsTask {
            enabled: bool,
        }

        impl Task {
            fn execute(&self) {
                apply_dns_preferences_on_ui_thread(self.enabled);
            }
        }
    }

    wrap_browser_process_handler! {
        pub struct KlyroBrowserProcess {
            secure_dns_enabled: bool,
        }

        impl BrowserProcessHandler {
            fn on_context_initialized(&self) {
                apply_dns_preferences_on_ui_thread(self.secure_dns_enabled);
            }
        }
    }

    wrap_app! {
        pub struct KlyroCefApp {
            switches: Arc<Vec<(String, Option<String>)>>,
            secure_dns_enabled: bool,
        }

        impl App {
            fn on_before_command_line_processing(
                &self,
                _process_type: Option<&CefString>,
                command_line: Option<&mut CommandLine>,
            ) {
                let Some(cmd) = command_line else { return };
                for (key, val) in self.switches.iter() {
                    let k = CefString::from(key.as_str());
                    match val {
                        Some(v) => {
                            let vs = CefString::from(v.as_str());
                            cmd.append_switch_with_value(Some(&k), Some(&vs));
                        }
                        None => cmd.append_switch(Some(&k)),
                    }
                }
            }

            fn browser_process_handler(&self) -> Option<BrowserProcessHandler> {
                Some(KlyroBrowserProcess::new(self.secure_dns_enabled))
            }
        }
    }

    #[allow(dead_code)]
    pub struct CefRuntime {
        pub args: Args,
        pub app: App,
    }

    fn resolve_cef_runtime_dir() -> PathBuf {
        if let Ok(cef_path) = std::env::var("CEF_PATH") {
            let p = PathBuf::from(&cef_path);
            if p.join("libcef.so").is_file() {
                return p;
            }
        }
        // Prioriza o pacote oficial `extra/cef` do sistema (atualiza pelo `pacman -Syu`,
        // já com codecs H.264/AAC e CFI ativado).
        let system_cef = PathBuf::from("/usr/lib/cef");
        if system_cef.join("libcef.so").is_file() {
            return system_cef;
        }
        if let Ok(exe) = std::env::current_exe()
            && let Some(dir) = exe.parent()
            && dir.join("libcef.so").is_file()
        {
            return dir.to_path_buf();
        }
        std::env::var_os("HOME")
            .map(|h| PathBuf::from(h).join(".local/share/cef"))
            .unwrap_or_else(|| PathBuf::from("/opt/cef"))
    }

    /// Executa subprocessos do Chromium (renderer/gpu/utility/zygote).
    /// Se retornar `Some(exit_code)`, o processo atual deve encerrar imediatamente com esse código.
    pub fn execute_subprocess_or_prepare(config: &KlyroConfig) -> Result<Option<i32>, String> {
        // CEF 135+ exige negociar a versão da API antes de qualquer chamada CToCpp/execute_process.
        let _ = api_hash(sys::CEF_API_VERSION_LAST, 0);
        let switches = Arc::new(build_cef_switches(config));
        let args = Args::new();
        let mut app = KlyroCefApp::new(switches, config.secure_dns_enabled);
        let code = execute_process(Some(args.as_main_args()), Some(&mut app), std::ptr::null_mut());
        if code >= 0 {
            return Ok(Some(code));
        }
        Ok(None)
    }

    /// Inicializa o processo principal do CEF (Chromium).
    pub fn initialize_cef(config: &KlyroConfig, paths: &KlyroPaths) -> Result<CefRuntime, String> {
        klyro_core::sync_cef_local_state_dns(&paths.cef_cache_dir, config.secure_dns_enabled);
        let switches = Arc::new(build_cef_switches(config));
        let args = Args::new();
        let mut app = KlyroCefApp::new(switches, config.secure_dns_enabled);

        let runtime_dir = resolve_cef_runtime_dir();
        let locales_dir = runtime_dir.join("locales");
        let exe_path = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("klyro"));
        let no_sandbox = i32::from(std::env::var("KLYRO_NO_SANDBOX").as_deref() == Ok("1"));

        let settings = Settings {
            size: std::mem::size_of::<Settings>(),
            no_sandbox,
            browser_subprocess_path: CefString::from(exe_path.to_string_lossy().as_ref()),
            multi_threaded_message_loop: 1,
            external_message_pump: 0,
            windowless_rendering_enabled: 0,
            root_cache_path: CefString::from(paths.cef_cache_dir.to_string_lossy().as_ref()),
            cache_path: CefString::from(paths.cef_cache_dir.to_string_lossy().as_ref()),
            persist_session_cookies: 1,
            locale: CefString::from("pt-BR"),
            accept_language_list: CefString::from("pt-BR,pt;q=0.9,en-US;q=0.8,en;q=0.7"),
            resources_dir_path: CefString::from(runtime_dir.to_string_lossy().as_ref()),
            locales_dir_path: CefString::from(locales_dir.to_string_lossy().as_ref()),
            log_severity: LogSeverity::WARNING,
            background_color: 0xFF18_181B,
            ..Default::default()
        };

        let ok = initialize(
            Some(args.as_main_args()),
            Some(&settings),
            Some(&mut app),
            std::ptr::null_mut(),
        );
        if ok != 1 {
            return Err("Falha ao inicializar CEF (Chromium). Verifique libcef.so e recursos em ~/.local/share/cef.".into());
        }

        Ok(CefRuntime { args, app })
    }

    pub fn shutdown_cef() {
        shutdown();
    }

    fn resource_type_str(rt: ResourceType) -> &'static str {
        if rt == ResourceType::MAIN_FRAME {
            "document"
        } else if rt == ResourceType::SUB_FRAME {
            "subdocument"
        } else if rt == ResourceType::STYLESHEET {
            "stylesheet"
        } else if rt == ResourceType::SCRIPT {
            "script"
        } else if rt == ResourceType::IMAGE {
            "image"
        } else if rt == ResourceType::FONT_RESOURCE {
            "font"
        } else if rt == ResourceType::MEDIA {
            "media"
        } else if rt == ResourceType::XHR {
            "xmlhttprequest"
        } else if rt == ResourceType::PING {
            "ping"
        } else {
            "other"
        }
    }

    #[allow(dead_code)]
    #[derive(Clone)]
    struct TabShared {
        tab_id: TabId,
        incognito: bool,
        audio_token: String,
        blocked: Arc<AtomicU64>,
        adblock: AdblockEngine,
        tx: Sender<BrowserEvent>,
        browsers: Arc<Mutex<HashMap<TabId, Browser>>>,
        creating_tabs: Arc<Mutex<std::collections::HashSet<TabId>>>,
        pending_close_tabs: Arc<Mutex<std::collections::HashSet<TabId>>>,
        host_win: u64,
        host_windows: Arc<Mutex<HashMap<TabId, u64>>>,
        pending_destroy_windows: Arc<Mutex<std::collections::HashSet<u64>>>,
        deferred_destroy_windows: Arc<Mutex<Vec<(u64, std::time::Instant)>>>,
        last_visible: Arc<Mutex<HashMap<TabId, bool>>>,
        active_tab: Arc<Mutex<Option<TabId>>>,
        viewport: Arc<Mutex<ViewportRect>>,
        audible_sources: Arc<Mutex<std::collections::HashSet<String>>>,
        force_dark_web: bool,
        block_youtube_shorts: Arc<AtomicBool>,
        gtk_holds_focus: Arc<AtomicBool>,
        download_dir: Arc<Mutex<PathBuf>>,
        ask_before_download: Arc<AtomicBool>,
        site_permissions: Arc<Mutex<BTreeMap<String, BTreeSet<String>>>>,
        pending_permissions: Arc<Mutex<HashMap<u64, PendingPermission>>>,
        next_perm_id: Arc<AtomicU64>,
        pending_file_dialogs: Arc<Mutex<HashMap<u64, FileDialogCallback>>>,
        next_dialog_id: Arc<AtomicU64>,
        video_speeds: Arc<Mutex<HashMap<TabId, f64>>>,
        pending_dead_key: Arc<Mutex<Option<klyro_core::DeadKey>>>,
    }

    wrap_life_span_handler! {
        struct KlyroPopupLifeSpan {}

        impl LifeSpanHandler {
            fn on_after_created(&self, browser: Option<&mut Browser>) {
                let xid = browser
                    .and_then(|b| b.host())
                    .map(|h| h.window_handle())
                    .unwrap_or(0);
                if xid != 0 {
                    x11::set_window_branding(x11::klyro_display(), xid);
                }
                tracing::info!("CEF popup created cef_xid=0x{xid:x}");
            }

            fn on_before_close(&self, _browser: Option<&mut Browser>) {
                tracing::info!("CEF popup closed");
            }
        }
    }

    wrap_client! {
        struct KlyroPopupClient {
            life_span: LifeSpanHandler,
        }

        impl Client {
            fn life_span_handler(&self) -> Option<LifeSpanHandler> {
                Some(self.life_span.clone())
            }
        }
    }

    wrap_life_span_handler! {
        struct KlyroLifeSpan {
            shared: TabShared,
        }

        impl LifeSpanHandler {
            fn on_after_created(&self, browser: Option<&mut Browser>) {
                let Some(browser) = browser else { return };
                if browser.is_popup() != 0 {
                    return;
                }
                let cloned = browser.clone();
                if let Ok(mut creating) = self.shared.creating_tabs.lock() {
                    creating.remove(&self.shared.tab_id);
                }
                let should_close = self
                    .shared
                    .pending_close_tabs
                    .lock()
                    .ok()
                    .map(|mut s| s.remove(&self.shared.tab_id))
                    .unwrap_or(false);
                if should_close {
                    if self.shared.host_win != 0 {
                        x11::set_window_visible(get_xdisplay().cast(), self.shared.host_win, false);
                    }
                    if let Some(host) = cloned.host() {
                        host.was_hidden(1);
                        host.close_browser(1);
                    }
                    return;
                }
                if let Ok(mut map) = self.shared.browsers.lock() {
                    map.insert(self.shared.tab_id, cloned.clone());
                }
                if let Some(host) = cloned.host() {
                    let xid = host.window_handle();
                    let display = get_xdisplay().cast();
                    let is_active = self
                        .shared
                        .active_tab
                        .lock()
                        .ok()
                        .and_then(|g| *g)
                        == Some(self.shared.tab_id);
                    if let Ok(rect) = self.shared.viewport.lock() {
                        let dpy_ptr = display as usize;
                        tracing::info!(
                            "CEF on_after_created tab={} cef_xid=0x{xid:x} dpy=0x{dpy_ptr:x} rect=({}, {}, {}x{}) active={is_active}",
                            self.shared.tab_id,
                            rect.x,
                            rect.y,
                            rect.width,
                            rect.height,
                        );
                        if self.shared.host_win != 0 {
                            x11::move_resize_window(
                                display,
                                self.shared.host_win,
                                rect.x,
                                rect.y,
                                rect.width,
                                rect.height,
                            );
                            x11::set_window_visible(display, self.shared.host_win, is_active);
                        }
                        x11::move_resize_window(display, xid, 0, 0, rect.width, rect.height);
                    }
                    x11::set_window_visible(display, xid, is_active);
                    if let Ok(mut vis) = self.shared.last_visible.lock() {
                        vis.insert(self.shared.tab_id, is_active);
                    }
                    host.was_hidden(i32::from(!is_active));
                    if is_active {
                        host.was_resized();
                    }
                    if self.shared.gtk_holds_focus.load(Ordering::Relaxed) {
                        host.set_focus(0);
                    }
                }
            }

            fn on_before_close(&self, browser: Option<&mut Browser>) {
                if browser.as_ref().is_some_and(|b| b.is_popup() != 0) {
                    return;
                }
                let mut removed_ours = true;
                if let Ok(mut map) = self.shared.browsers.lock() {
                    if let (Some(existing), Some(closing)) = (map.get(&self.shared.tab_id), browser) {
                        if existing.is_same(Some(closing)) == 0 {
                            removed_ours = false;
                        } else {
                            map.remove(&self.shared.tab_id);
                        }
                    } else {
                        map.remove(&self.shared.tab_id);
                    }
                }
                if removed_ours
                    && let Ok(mut vis) = self.shared.last_visible.lock()
                {
                    vis.remove(&self.shared.tab_id);
                }
                if removed_ours
                    && let Ok(mut sp) = self.shared.video_speeds.lock()
                {
                    sp.remove(&self.shared.tab_id);
                }
                // Destrói o container X11 de 24 bits pertencente a ESTE browser SOMENTE após o Chromium
                // encerrar a superfície EGL/GPU (evita colisão de XIDs ao hibernar/acordar a mesma aba).
                let my_host = self.shared.host_win;
                if my_host != 0 {
                    let was_pending = self
                        .shared
                        .pending_destroy_windows
                        .lock()
                        .ok()
                        .map(|mut s| s.remove(&my_host))
                        .unwrap_or(false);
                    let removed_from_active = self
                        .shared
                        .host_windows
                        .lock()
                        .ok()
                        .map(|mut m| {
                            if m.get(&self.shared.tab_id) == Some(&my_host) {
                                m.remove(&self.shared.tab_id);
                                true
                            } else {
                                false
                            }
                        })
                        .unwrap_or(false);
                    // Apenas desmapeia imediatamente; a destruição real do container X11 é adiada em 1,5 s
                    // para que o `DesktopWindowTreeHostLinux` e o processo GPU/EGL destruam `cef_xid` antes
                    // do pai (evita `BadWindow` em `DestroyWindowRequest` e freeze de 20s / `exit_code=512`).
                    x11::set_window_visible(get_xdisplay().cast(), my_host, false);
                    if let Ok(mut deferred) = self.shared.deferred_destroy_windows.lock() {
                        deferred.push((my_host, std::time::Instant::now()));
                    }
                    if !was_pending && removed_from_active && removed_ours {
                        // Página fechou a si mesma via `window.close()`
                        let _ = self.shared.tx.send(BrowserEvent::BrowserClosed {
                            tab_id: self.shared.tab_id,
                        });
                    }
                }
            }

            fn on_before_popup(
                &self,
                _browser: Option<&mut Browser>,
                _frame: Option<&mut Frame>,
                _popup_id: ::std::os::raw::c_int,
                target_url: Option<&CefString>,
                _target_frame_name: Option<&CefString>,
                target_disposition: WindowOpenDisposition,
                user_gesture: ::std::os::raw::c_int,
                _popup_features: Option<&PopupFeatures>,
                _window_info: Option<&mut WindowInfo>,
                client: Option<&mut Option<Client>>,
                _settings: Option<&mut BrowserSettings>,
                _extra_info: Option<&mut Option<DictionaryValue>>,
                _no_javascript_access: Option<&mut ::std::os::raw::c_int>,
            ) -> ::std::os::raw::c_int {
                if let Some(url) = target_url {
                    let url_str = url.to_string();
                    if klyro_core::is_external_protocol_url(&url_str) {
                        if user_gesture != 0 {
                            open_external_protocol_url(&url_str);
                        } else {
                            tracing::warn!(
                                "Bloqueado popup para protocolo externo sem gesto do usuário"
                            );
                        }
                        return 1;
                    }
                    if is_safe_popup_url(&url_str)
                        && (target_disposition == WindowOpenDisposition::NEW_BACKGROUND_TAB
                            || target_disposition == WindowOpenDisposition::NEW_FOREGROUND_TAB)
                    {
                        let activate =
                            target_disposition != WindowOpenDisposition::NEW_BACKGROUND_TAB;
                        let _ = self.shared.tx.send(BrowserEvent::NewTabRequested {
                            url: url_str,
                            incognito: self.shared.incognito,
                            activate,
                        });
                        return 1; // Abre links target=_blank como nova aba vertical
                    }
                }
                // Preserva popups nativos (NEW_POPUP / NEW_WINDOW / window.open) para OAuth
                // mantendo window.opener, BrowsingInstance, postMessage e window.close().
                if let Some(c) = client {
                    *c = Some(KlyroPopupClient::new(KlyroPopupLifeSpan::new()));
                }
                tracing::info!(
                    "CEF on_before_popup allowing native popup (user_gesture={user_gesture})"
                );
                0
            }
        }
    }

    wrap_display_handler! {
        struct KlyroDisplay {
            shared: TabShared,
        }

        impl DisplayHandler {
            fn on_title_change(&self, _browser: Option<&mut Browser>, title: Option<&CefString>) {
                if let Some(t) = title {
                    let _ = self.shared.tx.send(BrowserEvent::TitleChanged {
                        tab_id: self.shared.tab_id,
                        title: t.to_string(),
                    });
                }
            }

            fn on_fullscreen_mode_change(
                &self,
                _browser: Option<&mut Browser>,
                fullscreen: ::std::os::raw::c_int,
            ) {
                let _ = self.shared.tx.send(BrowserEvent::FullscreenChanged {
                    tab_id: self.shared.tab_id,
                    fullscreen: fullscreen != 0,
                });
            }

            fn on_address_change(
                &self,
                _browser: Option<&mut Browser>,
                frame: Option<&mut Frame>,
                url: Option<&CefString>,
            ) {
                if let Some(f) = frame
                    && f.is_main() == 0
                {
                    return;
                }
                if let Some(u) = url {
                    let _ = self.shared.tx.send(BrowserEvent::UrlChanged {
                        tab_id: self.shared.tab_id,
                        url: u.to_string(),
                    });
                }
            }

            fn on_favicon_urlchange(
                &self,
                _browser: Option<&mut Browser>,
                icon_urls: Option<&mut CefStringList>,
            ) {
                let Some(list) = icon_urls else { return };
                let raw: *mut sys::_cef_string_list_t = list.into();
                if raw.is_null() {
                    return;
                }
                unsafe {
                    let count = sys::cef_string_list_size(raw);
                    if count > 0 {
                        let mut val: sys::cef_string_t = std::mem::zeroed();
                        if sys::cef_string_list_value(raw, 0, &mut val) > 0 {
                            let url = CefString::from(val).to_string();
                            if !url.is_empty() {
                                let _ = self.shared.tx.send(BrowserEvent::FaviconChanged {
                                    tab_id: self.shared.tab_id,
                                    icon_url: url,
                                });
                            }
                        }
                    }
                }
            }
            fn on_console_message(
                &self,
                _browser: Option<&mut Browser>,
                _level: LogSeverity,
                message: Option<&CefString>,
                _source: Option<&CefString>,
                _line: ::std::os::raw::c_int,
            ) -> ::std::os::raw::c_int {
                let Some(msg) = message else { return 0 };
                let s = msg.to_string();
                let prefix = format!("__klyro_audio_{}:", self.shared.audio_token);
                if let Some(rest) = s.strip_prefix(&prefix) {
                    let mut parts = rest.splitn(2, '|');
                    let state = parts.next().unwrap_or("");
                    let frame_key = parts.next().unwrap_or("main").to_string();
                    if let Ok(mut set) = self.shared.audible_sources.lock() {
                        let was_audible = !set.is_empty();
                        if state == "1" {
                            if set.len() < 64 {
                                set.insert(frame_key);
                            }
                        } else {
                            set.remove(&frame_key);
                        }
                        let is_audible = !set.is_empty();
                        if is_audible != was_audible {
                            let _ = self.shared.tx.send(BrowserEvent::AudioStateChanged {
                                tab_id: self.shared.tab_id,
                                is_audible,
                            });
                        }
                    }
                    return 1; // Oculta marcador interno do console da página
                }
                0
            }
        }
    }

    wrap_load_handler! {
        struct KlyroLoad {
            shared: TabShared,
        }

        impl LoadHandler {
            fn on_loading_state_change(
                &self,
                _browser: Option<&mut Browser>,
                is_loading: ::std::os::raw::c_int,
                can_go_back: ::std::os::raw::c_int,
                can_go_forward: ::std::os::raw::c_int,
            ) {
                let _ = self.shared.tx.send(BrowserEvent::LoadingChanged {
                    tab_id: self.shared.tab_id,
                    is_loading: is_loading != 0,
                    can_back: can_go_back != 0,
                    can_forward: can_go_forward != 0,
                });
            }

            fn on_load_start(
                &self,
                _browser: Option<&mut Browser>,
                frame: Option<&mut Frame>,
                _transition_type: TransitionType,
            ) {
                let mut frame = frame;
                if let Some(ref f) = frame
                    && f.is_main() != 0
                    && let Ok(mut set) = self.shared.audible_sources.lock()
                    && !set.is_empty()
                {
                    set.clear();
                    let _ = self.shared.tx.send(BrowserEvent::AudioStateChanged {
                        tab_id: self.shared.tab_id,
                        is_audible: false,
                    });
                }
                inject_cosmetic_css(&self.shared.adblock, frame.as_deref_mut());
                inject_youtube_ad_skip(&self.shared.adblock, frame.as_deref_mut());
                inject_shadow_ad_block(&self.shared.adblock, frame.as_deref_mut());
                if self.shared.block_youtube_shorts.load(Ordering::Relaxed) {
                    inject_youtube_shorts_blocker(frame.as_deref_mut(), true);
                }
                inject_youtube_pause_on_open(frame.as_deref_mut());
                if self.shared.force_dark_web {
                    inject_qr_dark_fix(frame.as_deref_mut());
                    inject_force_dark_bg_fix(frame);
                }
            }

            fn on_load_end(
                &self,
                _browser: Option<&mut Browser>,
                frame: Option<&mut Frame>,
                _http_status_code: ::std::os::raw::c_int,
            ) {
                let mut frame = frame;
                inject_cosmetic_css(&self.shared.adblock, frame.as_deref_mut());
                if self.shared.force_dark_web {
                    inject_qr_dark_fix(frame.as_deref_mut());
                    inject_force_dark_bg_fix(frame.as_deref_mut());
                }
                inject_youtube_shorts_blocker(
                    frame.as_deref_mut(),
                    self.shared.block_youtube_shorts.load(Ordering::Relaxed),
                );
                inject_youtube_pause_on_open(frame.as_deref_mut());
                inject_youtube_ad_skip(&self.shared.adblock, frame.as_deref_mut());
                inject_shadow_ad_block(&self.shared.adblock, frame.as_deref_mut());
                let cur_speed = self
                    .shared
                    .video_speeds
                    .lock()
                    .ok()
                    .and_then(|m| m.get(&self.shared.tab_id).copied())
                    .unwrap_or(1.0);
                if (cur_speed - 1.0).abs() > 0.001 {
                    inject_video_speed(frame.as_deref_mut(), cur_speed);
                }
                inject_audio_observer(frame, &self.shared.audio_token);
            }
        }
    }

    /// Esconde (ou restaura, ao desligar o toggle) prateleiras, cards, aba do canal,
    /// chips de busca e atalhos do YouTube Shorts via CSS puro (zero overhead em SPA).
    pub(super) fn inject_youtube_shorts_blocker(frame: Option<&mut Frame>, enabled: bool) {
        let Some(frame) = frame else { return };
        if frame.is_main() == 0 {
            return;
        }
        let url = CefString::from(&frame.url()).to_string();
        let Some(host) = klyro_core::extract_host(&url) else {
            return;
        };
        if !is_youtube_host(&host) {
            return;
        }
        const YT_SHORTS_CSS: &str = r#"
ytd-reel-shelf-renderer,
ytd-rich-shelf-renderer[is-shorts],
ytd-rich-section-renderer:has(ytd-rich-shelf-renderer[is-shorts]),
ytd-rich-section-renderer:has(ytd-reel-shelf-renderer),
grid-shelf-view-model:has(ytm-shorts-lockup-view-model),
grid-shelf-view-model:has(ytm-shorts-lockup-view-model-v2),
ytd-rich-item-renderer:has(a[href^="/shorts/"]),
ytd-video-renderer:has(a[href^="/shorts/"]),
ytd-grid-video-renderer:has(a[href^="/shorts/"]),
ytd-compact-video-renderer:has(a[href^="/shorts/"]),
yt-lockup-view-model:has(a[href^="/shorts/"]),
ytd-reel-item-renderer,
ytm-shorts-lockup-view-model,
ytm-shorts-lockup-view-model-v2,
ytm-reel-shelf-renderer,
ytm-pivot-bar-item-renderer:has(.pivot-shorts),
ytd-guide-entry-renderer:has(a[title="Shorts"]),
ytd-guide-entry-renderer:has(a[href^="/shorts"]),
ytd-mini-guide-entry-renderer[aria-label="Shorts"],
ytd-mini-guide-entry-renderer:has(a[title="Shorts"]),
ytd-mini-guide-entry-renderer:has(a[href^="/shorts"]),
yt-tab-shape[tab-title="Shorts"],
tp-yt-paper-tab:has(a[href$="/shorts"]),
yt-chip-cloud-chip-renderer:has(yt-formatted-string[title="Shorts"]){
  display:none!important;
}
"#;
        let script = if enabled {
            format!(
                "(()=>{{const root=document.head||document.documentElement;if(!root)return;const id='klyro-block-shorts';if(document.getElementById(id))return;const s=document.createElement('style');s.id=id;s.textContent=`{YT_SHORTS_CSS}`;root.appendChild(s);}})();"
            )
        } else {
            "(()=>{const s=document.getElementById('klyro-block-shorts');if(s)s.remove();})();"
                .to_string()
        };
        let code = CefString::from(script.as_str());
        let script_url = CefString::from("klyro://yt-shorts-block");
        frame.execute_java_script(Some(&code), Some(&script_url), 0);
    }

    /// Garante que abas do YouTube abertas diretamente em `/watch`, `/live` ou `/shorts`
    /// (novas abas, segundo plano, sessão restaurada ou aba acordada da hibernação)
    /// comecem pausadas até uma interação explícita do usuário (clique esquerdo no
    /// player/link ou tecla Espaço/K). Navegar dentro de uma aba já aberta e interagida
    /// continua reproduzindo normalmente.
    fn inject_youtube_pause_on_open(frame: Option<&mut Frame>) {
        let Some(frame) = frame else { return };
        if frame.is_main() == 0 {
            return;
        }
        let url = CefString::from(&frame.url()).to_string();
        let Some(host) = klyro_core::extract_host(&url) else {
            return;
        };
        if !is_youtube_host(&host) {
            return;
        }
        const YT_PAUSE_JS: &str = r#"(()=>{
if(window.__klyroYtAutoPause)return;
window.__klyroYtAutoPause=true;
let unlocked=false;
const isWatch=()=>{
  const p=location.pathname||'';
  return p.startsWith('/watch')||p.startsWith('/live')||p.startsWith('/shorts');
};
const pauseAll=()=>{
  if(unlocked||!isWatch())return;
  for(const v of document.querySelectorAll('video')){
    if(!v.paused){try{v.pause();}catch(_){}}
  }
};
const origPlay=HTMLMediaElement.prototype.play;
HTMLMediaElement.prototype.play=function(){
  if(!unlocked&&this instanceof HTMLVideoElement&&isWatch()){
    try{this.pause();}catch(_){}
    return Promise.resolve();
  }
  return origPlay.apply(this,arguments);
};
const unlockSelector='#movie_player,video,a[href],ytd-thumbnail,ytd-rich-item-renderer,yt-lockup-view-model,.ytp-play-button,.ytp-large-play-button,yt-confirm-dialog-renderer,tp-yt-paper-dialog,#confirm-button';
const onPointer=(e)=>{
  if(!e.isTrusted)return;
  if(e.type!=='touchstart'&&e.button!==0)return;
  const t=e.target;
  if(t&&typeof t.closest==='function'&&t.closest(unlockSelector)){
    unlocked=true;
  }
};
const onKey=(e)=>{
  if(!e.isTrusted)return;
  const shortsNav=(location.pathname||'').startsWith('/shorts')&&(e.code==='ArrowDown'||e.code==='ArrowUp');
  if(e.code!=='Space'&&e.code!=='KeyK'&&!shortsNav)return;
  const t=e.target;
  if(t&&(t.tagName==='INPUT'||t.tagName==='TEXTAREA'||t.isContentEditable))return;
  unlocked=true;
};
document.addEventListener('pointerdown',onPointer,true);
document.addEventListener('touchstart',onPointer,true);
document.addEventListener('click',onPointer,true);
document.addEventListener('keydown',onKey,true);
for(const ev of ['play','playing','loadeddata','canplay']){
  document.addEventListener(ev,(e)=>{
    if(!unlocked&&isWatch()&&e.target instanceof HTMLVideoElement&&!e.target.paused){
      try{e.target.pause();}catch(_){}
    }
  },true);
}
pauseAll();
const t=setInterval(()=>{if(unlocked){clearInterval(t);return;}pauseAll();},250);
setTimeout(()=>clearInterval(t),15000);
})();"#;
        let code = CefString::from(YT_PAUSE_JS);
        let script_url = CefString::from("klyro://yt-pause-on-open");
        frame.execute_java_script(Some(&code), Some(&script_url), 0);
    }

    /// Camada complementar de proteção no player e feed do YouTube (além do `YoutubeJsonPruneFilter`
    /// na camada HTTP do CEF): oculta slots patrocinados (sem tocar em `#player-ads`, respeitando
    /// `youtube.com#@##player-ads`) e descarta instantaneamente qualquer fallback/SSAP de anúncio
    /// preservando mudo e velocidade customizada (`window.__klyroSpeedRate`).
    fn inject_youtube_ad_skip(adblock: &AdblockEngine, frame: Option<&mut Frame>) {
        let Some(frame) = frame else { return };
        if !adblock.is_enabled() {
            return;
        }
        let url = CefString::from(&frame.url()).to_string();
        let Some(host) = klyro_core::extract_host(&url) else {
            return;
        };
        if !is_youtube_host(&host) || adblock.is_host_allowed(&host) {
            return;
        }
        const YT_SKIP_JS: &str = r#"(()=>{
const root=document.head||document.documentElement;
if(root&&!document.getElementById('klyro-yt-ad-css')){
  const st=document.createElement('style');
  st.id='klyro-yt-ad-css';
  st.textContent=`
ytd-ad-slot-renderer,
ytd-in-feed-ad-layout-renderer,
ytd-banner-promo-renderer,
ytd-statement-banner-renderer,
ytd-display-ad-renderer,
ytd-promoted-sparkles-web-renderer,
ytd-promoted-sparkles-text-search-renderer,
ytd-promoted-video-renderer,
ytd-compact-promoted-video-renderer,
ytd-video-masthead-ad-v3-renderer,
ytd-primetime-promo-renderer,
ytd-player-legacy-desktop-watch-ads-renderer,
ytd-action-companion-ad-renderer,
ytd-companion-slot-renderer,
ytm-promoted-sparkles-web-renderer,
yt-mealbar-promo-renderer,
#masthead-ad,
.ytp-ad-overlay-container,
.ytp-ad-image-overlay,
.ytp-featured-product,
ytd-rich-item-renderer:has(> #content > ytd-ad-slot-renderer),
.html5-video-player.ad-showing .ytp-ad-player-overlay-layout,
.html5-video-player.ad-showing .ytp-ad-action-interstitial{
  display:none!important;
}
`;
  root.appendChild(st);
}
if(window.__klyroYtSkip)return;
window.__klyroYtSkip=true;
let mutedByKlyro=false;
let observedPlayer=null;
const tick=()=>{
  const player=document.getElementById('movie_player');
  if(!player)return;
  if(player!==observedPlayer){
    observedPlayer=player;
    try{
      new MutationObserver(tick).observe(player,{attributes:true,attributeFilter:['class']});
    }catch(_){}
  }
  const adActive=player.classList.contains('ad-showing')||player.classList.contains('ad-interrupting');
  const v=player.querySelector('video');
  if(!adActive){
    if(v&&mutedByKlyro){v.muted=false;mutedByKlyro=false;}
    if(v&&typeof window.__klyroApplySpeed==='function')window.__klyroApplySpeed(v);
    return;
  }
  if(v&&!v.muted){v.muted=true;mutedByKlyro=true;}
  try{if(typeof player.skipAd==='function')player.skipAd();}catch(_){}
  try{if(typeof player.finishAd==='function')player.finishAd();}catch(_){}
  if(v){
    try{
      if(Number.isFinite(v.duration)&&v.duration>0&&v.duration<600&&v.currentTime<v.duration-0.05){
        v.currentTime=v.duration;
      }
    }catch(_){}
  }
  for(const btn of player.querySelectorAll('.ytp-skip-ad-button,.ytp-ad-skip-button,.ytp-ad-skip-button-modern,.ytp-ad-skip-button-slot button,.ytp-ad-action-interstitial-slot button,.ytp-ad-overlay-close-button')){
    try{btn.click();}catch(_){}
  }
};
tick();
document.addEventListener('yt-navigate-finish',tick,true);
setInterval(tick,200);
})();"#;
        let code = CefString::from(YT_SKIP_JS);
        let script_url = CefString::from("klyro://yt-ad-skip");
        frame.execute_java_script(Some(&code), Some(&script_url), 0);
    }

    /// Impede que o `WebContentsForceDark` inverta QR codes (WhatsApp Web, Pix, 2FA, Discord etc.)
    /// e garante borda branca (*quiet zone*) para leitura imediata pela câmera do celular.
    fn inject_qr_dark_fix(frame: Option<&mut Frame>) {
        let Some(frame) = frame else { return };
        let url = CefString::from(&frame.url()).to_string();
        if !url.starts_with("http://") && !url.starts_with("https://") {
            return;
        }
        const QR_FIX_JS: &str = r#"(()=>{
const root=document.head||document.documentElement;
if(!root)return;
const id='klyro-qr-dark-fix';
if(document.getElementById(id))return;
const isWa=/(^|\.)whatsapp\.com$/i.test(location.hostname);
const s=document.createElement('style');
s.id=id;
s.textContent=`
[data-testid="qrcode"],[data-testid="qrcode"] canvas,
canvas[aria-label*="QR" i],canvas[aria-label*="qr" i],
img[alt*="QR" i],img[alt*="qr" i],
canvas[aria-label*="Scan" i],canvas[aria-label*="Escane" i]{
  color-scheme:only light!important;
  forced-color-adjust:none!important;
  background-color:#ffffff!important;
}
`+(isWa?`[data-ref],[data-ref] canvas{color-scheme:only light!important;forced-color-adjust:none!important;background-color:#ffffff!important;}[data-ref]{padding:14px!important;border-radius:12px!important;}`:'');
root.appendChild(s);
})();"#;
        let code = CefString::from(QR_FIX_JS);
        let script_url = CefString::from("klyro://qr-dark-fix");
        frame.execute_java_script(Some(&code), Some(&script_url), 0);
    }

    /// Remove texturas/imagens de fundo claras em portais legados (SIGAA, SIPAC, SIGRH etc.)
    /// que o `WebContentsForceDark` preserva como imagem, eliminando as bordas brancas laterais.
    fn inject_force_dark_bg_fix(frame: Option<&mut Frame>) {
        let Some(frame) = frame else { return };
        let url = CefString::from(&frame.url()).to_string();
        if !url.starts_with("http://") && !url.starts_with("https://") {
            return;
        }
        const DARK_BG_FIX_JS: &str = r#"(()=>{
const root=document.head||document.documentElement;
if(!root)return;
const id='klyro-dark-bg-fix';
if(document.getElementById(id))return;
const isSig=/(^|\.)(sigaa|sipac|sigrh|sigadmin|sigpp)\./i.test(location.hostname);
if(!isSig)return;
const s=document.createElement('style');
s.id=id;
s.textContent=`
html,body{
  background-image:none!important;
  background-color:#ffffff!important;
}
#container,#container-popup,#baseLayout,#corpo{
  background-image:none!important;
}
`;
root.appendChild(s);
})();"#;
        let code = CefString::from(DARK_BG_FIX_JS);
        let script_url = CefString::from("klyro://dark-bg-fix");
        frame.execute_java_script(Some(&code), Some(&script_url), 0);
    }

    fn inject_audio_observer(frame: Option<&mut Frame>, token: &str) {
        let Some(frame) = frame else { return };
        let url = CefString::from(&frame.url()).to_string();
        if !url.starts_with("http://") && !url.starts_with("https://") {
            return;
        }
        let script = format!(
            r#"(()=>{{
if(window.__klyroAudioWatch){{if(window.__klyroAudioCheck)window.__klyroAudioCheck();return;}}
window.__klyroAudioWatch=true;
const id=(window.__klyroFrameId=Math.random().toString(36).slice(2));
const prefix='__klyro_audio_{token}:';
let last=null;
const check=()=>{{
  const els=document.querySelectorAll('video,audio');
  let audible=false;
  for(const el of els){{
    if(!el.paused&&!el.ended&&!el.muted&&el.volume>0&&el.readyState>=2){{audible=true;break;}}
  }}
  if(audible!==last){{last=audible;console.debug(prefix+(audible?'1':'0')+'|'+id);}}
}};
window.__klyroAudioCheck=check;
for(const ev of ['play','playing','pause','ended','volumechange','emptied','loadeddata']){{
  document.addEventListener(ev,check,true);
}}
window.addEventListener('pagehide',()=>{{if(last){{last=false;console.debug(prefix+'0|'+id);}}}});
setTimeout(check,500);
}})();"#
        );
        let code = CefString::from(script.as_str());
        let script_url = CefString::from("klyro://audio-observer");
        frame.execute_java_script(Some(&code), Some(&script_url), 0);
    }

    pub(super) fn inject_video_speed(frame: Option<&mut Frame>, rate: f64) {
        let Some(frame) = frame else { return };
        let url = CefString::from(&frame.url()).to_string();
        if !url.starts_with("http://") && !url.starts_with("https://") {
            return;
        }
        let r = (rate.clamp(0.1, 6.0) * 100.0).round() / 100.0;
        let script = format!(
            r#"(()=>{{
window.__klyroSpeedRate={r:.2};
window.__klyroApplySpeed=(el)=>{{
  const target=window.__klyroSpeedRate;
  if(typeof target!=='number'||!(el instanceof HTMLMediaElement))return;
  try{{
    if(Math.abs(el.playbackRate-target)>0.001)el.playbackRate=target;
    if('preservesPitch' in el)el.preservesPitch=true;
  }}catch(_){{}}
}};
for(const el of document.querySelectorAll('video,audio'))window.__klyroApplySpeed(el);
if(!window.__klyroSpeedHooked){{
  window.__klyroSpeedHooked=true;
  for(const ev of ['play','playing','loadeddata','ratechange']){{
    document.addEventListener(ev,(e)=>{{
      const cur=window.__klyroSpeedRate;
      if(cur&&Math.abs(cur-1.0)>0.001&&e.target instanceof HTMLMediaElement){{
        window.__klyroApplySpeed(e.target);
      }}
    }},true);
  }}
}}
}})();"#
        );
        let code = CefString::from(script.as_str());
        let script_url = CefString::from("klyro://video-speed");
        frame.execute_java_script(Some(&code), Some(&script_url), 0);
    }

    fn inject_cosmetic_css(adblock: &AdblockEngine, frame: Option<&mut Frame>) {
        let Some(frame) = frame else { return };
        let url = CefString::from(&frame.url()).to_string();
        if let Some(js) = adblock.cosmetic_js_for_url(&url) {
            let code = CefString::from(js.as_str());
            let script_url = CefString::from("klyro://cosmetic-filter");
            frame.execute_java_script(Some(&code), Some(&script_url), 0);
        }
    }

    fn inject_shadow_ad_block(adblock: &AdblockEngine, frame: Option<&mut Frame>) {
        let Some(frame) = frame else { return };
        if !adblock.is_enabled() {
            return;
        }
        let url = CefString::from(&frame.url()).to_string();
        if !(url.starts_with("http://") || url.starts_with("https://")) {
            return;
        }
        if let Some(host) = klyro_core::extract_host(&url)
            && adblock.is_host_allowed(&host)
        {
            return;
        }
        const SCRIPT: &str = r#"(()=>{
  if (window.__klyroShadowAdBlock) return;
  window.__klyroShadowAdBlock = true;

  const AD_URL_RE = /(\/_[xz]\/|\/_xa\/|\/_xd\/|adtng\.com|trafficjunky|etahub\.com|flffetre\.net|dzhjmp\.com|srv272a\.com|sffsdvc\.com)/i;
  const hideEl = (el) => {
    if (!el || !el.style) return;
    el.style.setProperty('display', 'none', 'important');
    el.style.setProperty('visibility', 'hidden', 'important');
    el.style.setProperty('height', '0px', 'important');
    el.style.setProperty('overflow', 'hidden', 'important');
  };

  // Corta fetches de payload de anúncios antes de virarem blob:/data:
  const origFetch = window.fetch;
  if (typeof origFetch === 'function') {
    window.fetch = function(input, init) {
      try {
        const u = typeof input === 'string' ? input : (input && input.url) || '';
        if (AD_URL_RE.test(u)) {
          return Promise.reject(new TypeError('Failed to fetch'));
        }
      } catch (_) {}
      return origFetch.apply(this, arguments);
    };
  }

  // Corta XMLHttpRequest de payload de anúncios
  const origXhrOpen = XMLHttpRequest.prototype.open;
  const origXhrSend = XMLHttpRequest.prototype.send;
  if (typeof origXhrOpen === 'function' && typeof origXhrSend === 'function') {
    XMLHttpRequest.prototype.open = function(method, url) {
      try {
        this.__klyroBlockedAd = typeof url === 'string' && AD_URL_RE.test(url);
      } catch (_) {}
      return origXhrOpen.apply(this, arguments);
    };
    XMLHttpRequest.prototype.send = function() {
      if (this.__klyroBlockedAd) {
        try { Object.defineProperty(this, 'status', { value: 0 }); } catch (_) {}
        try { this.abort(); } catch (_) {}
        return;
      }
      return origXhrSend.apply(this, arguments);
    };
  }

  const scanRoot = (root) => {
    if (!root || !root.querySelectorAll) return;
    try {
      for (const a of root.querySelectorAll('a[href*="/_z/"], a[href*="adtng.com"], a[href*="trafficjunky"]')) {
        hideEl(a);
        if (a.parentElement && a.parentElement !== document.body && a.parentElement !== document.documentElement) {
          const r = a.parentElement.getBoundingClientRect();
          if (r.height > 0 && r.height < 420 && r.width < 1100) hideEl(a.parentElement);
        }
      }
      for (const el of root.querySelectorAll('.adsbytrafficjunky, [class*="adsbytrafficjunky"], iframe[src*="trafficjunky"], iframe[src*="adtng.com"]')) {
        hideEl(el);
      }
    } catch (_) {}
  };

  // Intercepta Shadow DOM aberto E fechado (closed)
  const origAttachShadow = Element.prototype.attachShadow;
  if (typeof origAttachShadow === 'function') {
    Element.prototype.attachShadow = function(init) {
      const sr = origAttachShadow.call(this, init);
      const check = () => {
        scanRoot(sr);
        try {
          if (sr.innerHTML && AD_URL_RE.test(sr.innerHTML)) {
            hideEl(this);
          } else if (sr.querySelector && sr.querySelector('a[href*="/_z/"], a[href*="adtng"], a[href*="trafficjunky"], img[src^="blob:"]')) {
            hideEl(this);
          }
        } catch (_) {}
      };
      try {
        check();
        new MutationObserver(check).observe(sr, { childList: true, subtree: true });
      } catch (_) {}
      return sr;
    };
  }

  scanRoot(document);
  try {
    new MutationObserver(() => scanRoot(document)).observe(document.documentElement, { childList: true, subtree: true });
  } catch (_) {}
})();"#;
        let code = CefString::from(SCRIPT);
        let script_url = CefString::from("klyro://shadow-adblock");
        frame.execute_java_script(Some(&code), Some(&script_url), 0);
    }

    wrap_response_filter! {
        struct YoutubeJsonResponseFilter {
            stream: Arc<Mutex<klyro_core::YoutubeJsonPruneStream>>,
            shared: TabShared,
        }

        impl ResponseFilter {
            fn init_filter(&self) -> ::std::os::raw::c_int {
                1
            }

            fn filter(
                &self,
                data_in: Option<&mut Vec<u8>>,
                data_in_read: Option<&mut usize>,
                data_out: Option<&mut Vec<u8>>,
                data_out_written: Option<&mut usize>,
            ) -> ResponseFilterStatus {
                let Some(out_buf) = data_out else {
                    return ResponseFilterStatus::ERROR;
                };
                let Ok(mut guard) = self.stream.lock() else {
                    return ResponseFilterStatus::ERROR;
                };
                let inp_slice = data_in.as_deref().map(|v| v.as_slice());
                let (in_read, out_written, need_more, replaced) =
                    guard.process(inp_slice, out_buf.as_mut_slice());
                if let Some(r) = data_in_read {
                    *r = in_read;
                }
                if let Some(w) = data_out_written {
                    *w = out_written;
                }
                if replaced > 0 {
                    self.shared.adblock.record_blocked(replaced);
                    let count = self.shared.blocked.fetch_add(replaced, Ordering::Relaxed) + replaced;
                    let _ = self.shared.tx.send(BrowserEvent::BlockedCountChanged {
                        tab_id: self.shared.tab_id,
                        count,
                    });
                }
                if need_more {
                    ResponseFilterStatus::NEED_MORE_DATA
                } else {
                    ResponseFilterStatus::DONE
                }
            }
        }
    }

    wrap_response_filter! {
        struct DocumentScriptletResponseFilter {
            stream: Arc<Mutex<klyro_core::HtmlScriptletInjectStream>>,
        }

        impl ResponseFilter {
            fn init_filter(&self) -> ::std::os::raw::c_int {
                1
            }

            fn filter(
                &self,
                data_in: Option<&mut Vec<u8>>,
                data_in_read: Option<&mut usize>,
                data_out: Option<&mut Vec<u8>>,
                data_out_written: Option<&mut usize>,
            ) -> ResponseFilterStatus {
                let Some(out_buf) = data_out else {
                    return ResponseFilterStatus::ERROR;
                };
                let Ok(mut guard) = self.stream.lock() else {
                    return ResponseFilterStatus::ERROR;
                };
                let inp_slice = data_in.as_deref().map(|v| v.as_slice());
                let (in_read, out_written, need_more) =
                    guard.process(inp_slice, out_buf.as_mut_slice());
                if let Some(r) = data_in_read {
                    *r = in_read;
                }
                if let Some(w) = data_out_written {
                    *w = out_written;
                }
                let has_more_in = inp_slice.is_some_and(|s| in_read < s.len());
                if need_more || has_more_in {
                    ResponseFilterStatus::NEED_MORE_DATA
                } else {
                    ResponseFilterStatus::DONE
                }
            }
        }
    }

    static PENDING_MEDIA_REFERRERS: std::sync::OnceLock<
        Mutex<HashMap<String, (String, std::time::Instant)>>,
    > = std::sync::OnceLock::new();

    fn record_pending_media_referrer(target_url: &str, referrer_url: &str) {
        let target = target_url.trim();
        let referer = referrer_url.trim();
        if target.is_empty() || referer.is_empty() {
            return;
        }
        // Nunca faz downgrade de Referer HTTPS para requisição HTTP em texto plano.
        if referer.starts_with("https://") && !target.starts_with("https://") {
            return;
        }
        if !referer.starts_with("https://") && !referer.starts_with("http://") {
            return;
        }
        let map_lock = PENDING_MEDIA_REFERRERS.get_or_init(|| Mutex::new(HashMap::new()));
        if let Ok(mut map) = map_lock.lock() {
            let now = std::time::Instant::now();
            map.retain(|_, (_, ts)| now.duration_since(*ts).as_secs() < 30);
            map.insert(target.to_string(), (referer.to_string(), now));
        }
    }

    fn lookup_pending_media_referrer(target_url: &str) -> Option<String> {
        let map_lock = PENDING_MEDIA_REFERRERS.get_or_init(|| Mutex::new(HashMap::new()));
        let mut map = map_lock.lock().ok()?;
        let now = std::time::Instant::now();
        map.retain(|_, (_, ts)| now.duration_since(*ts).as_secs() < 30);
        map.get(target_url).map(|(r, _)| r.clone())
    }

    static PENDING_BEFORE_DOWNLOADS: std::sync::OnceLock<
        Mutex<HashMap<u32, BeforeDownloadCallback>>,
    > = std::sync::OnceLock::new();

    pub fn pending_before_downloads() -> &'static Mutex<HashMap<u32, BeforeDownloadCallback>> {
        PENDING_BEFORE_DOWNLOADS.get_or_init(|| Mutex::new(HashMap::new()))
    }

    pub fn confirm_pending_download(download_key: u32, target_path: &str) -> bool {
        let cb = pending_before_downloads()
            .lock()
            .ok()
            .and_then(|mut map| map.remove(&download_key));
        if let Some(cb) = cb {
            let path_str = CefString::from(target_path);
            cb.cont(Some(&path_str), 0);
            true
        } else {
            false
        }
    }

    pub fn cancel_pending_download(download_key: u32) {
        if let Ok(mut map) = pending_before_downloads().lock() {
            // Destruir `BeforeDownloadCallback` sem chamar `cont()` cancela o download no CEF.
            let _ = map.remove(&download_key);
        }
        cancel_active_download(download_key);
    }

    static ACTIVE_DOWNLOAD_CALLBACKS: std::sync::OnceLock<
        Mutex<HashMap<u32, DownloadItemCallback>>,
    > = std::sync::OnceLock::new();

    pub fn active_download_callbacks() -> &'static Mutex<HashMap<u32, DownloadItemCallback>> {
        ACTIVE_DOWNLOAD_CALLBACKS.get_or_init(|| Mutex::new(HashMap::new()))
    }

    pub fn cancel_active_download(download_key: u32) {
        let cb = active_download_callbacks()
            .lock()
            .ok()
            .and_then(|mut map| map.remove(&download_key));
        if let Some(cb) = cb {
            cb.cancel();
        }
    }

    wrap_resource_request_handler! {
        struct KlyroResourceRequest {
            shared: TabShared,
        }

        impl ResourceRequestHandler {
            fn on_before_resource_load(
                &self,
                browser: Option<&mut Browser>,
                frame: Option<&mut Frame>,
                request: Option<&mut Request>,
                _callback: Option<&mut Callback>,
            ) -> ReturnValue {
                let Some(req) = request else {
                    return ReturnValue::CONTINUE;
                };
                let req_url = CefString::from(&req.url()).to_string();
                if CefString::from(&req.referrer_url()).to_string().is_empty()
                    && let Some(saved_ref) = lookup_pending_media_referrer(&req_url)
                {
                    let ref_cef = CefString::from(saved_ref.as_str());
                    req.set_referrer(Some(&ref_cef), ReferrerPolicy::default());
                    let hdr_name = CefString::from("Referer");
                    req.set_header_by_name(Some(&hdr_name), Some(&ref_cef), 1);
                }
                let rtype = resource_type_str(req.resource_type());
                let mut source_url = if rtype == "document" {
                    req_url.clone()
                } else {
                    frame
                        .and_then(|f| {
                            let u = CefString::from(&f.url()).to_string();
                            if u.is_empty() || u == "about:blank" {
                                None
                            } else {
                                Some(u)
                            }
                        })
                        .or_else(|| {
                            browser
                                .and_then(|b| b.main_frame())
                                .map(|f| CefString::from(&f.url()).to_string())
                        })
                        .unwrap_or_default()
                };
                if source_url.is_empty() {
                    source_url = CefString::from(&req.referrer_url()).to_string();
                }

                if self.shared.adblock.should_block(&req_url, &source_url, rtype) {
                    let count = self.shared.blocked.fetch_add(1, Ordering::Relaxed) + 1;
                    let _ = self.shared.tx.send(BrowserEvent::BlockedCountChanged {
                        tab_id: self.shared.tab_id,
                        count,
                    });
                    return ReturnValue::CANCEL;
                }
                ReturnValue::CONTINUE
            }

            fn resource_response_filter(
                &self,
                browser: Option<&mut Browser>,
                frame: Option<&mut Frame>,
                request: Option<&mut Request>,
                response: Option<&mut Response>,
            ) -> Option<ResponseFilter> {
                let req = request?;
                let req_url = CefString::from(&req.url()).to_string();
                let rtype = resource_type_str(req.resource_type());
                let mime_type = response
                    .as_ref()
                    .map(|r| CefString::from(&r.mime_type()).to_string())
                    .unwrap_or_default();
                let status = response.as_ref().map(|r| r.status()).unwrap_or(200);
                let mut source_url = if rtype == "document" {
                    req_url.clone()
                } else {
                    frame
                        .and_then(|f| {
                            let u = CefString::from(&f.url()).to_string();
                            if u.is_empty() || u == "about:blank" {
                                None
                            } else {
                                Some(u)
                            }
                        })
                        .or_else(|| {
                            browser
                                .and_then(|b| b.main_frame())
                                .map(|f| CefString::from(&f.url()).to_string())
                        })
                        .unwrap_or_default()
                };
                if source_url.is_empty() {
                    source_url = CefString::from(&req.referrer_url()).to_string();
                }

                if rtype == "document"
                    && (req_url.starts_with("http://") || req_url.starts_with("https://"))
                {
                    let mime_lower = mime_type.to_ascii_lowercase();
                    let is_html = mime_lower.is_empty()
                        || mime_lower.starts_with("text/html")
                        || mime_lower.starts_with("application/xhtml");
                    let body_ok = status != 204 && status != 304 && !(300..400).contains(&status);
                    if is_html
                        && body_ok
                        && let Some(js) = self.shared.adblock.scriptlet_js_for_url(&req_url)
                    {
                        return Some(DocumentScriptletResponseFilter::new(Arc::new(Mutex::new(
                            klyro_core::HtmlScriptletInjectStream::new(js),
                        ))));
                    }
                }

                if self.shared.adblock.should_filter_youtube_response(
                    &req_url,
                    &source_url,
                    rtype,
                    &mime_type,
                ) {
                    return Some(YoutubeJsonResponseFilter::new(
                        Arc::new(Mutex::new(klyro_core::YoutubeJsonPruneStream::new())),
                        self.shared.clone(),
                    ));
                }
                None
            }
        }
    }

    wrap_request_handler! {
        struct KlyroRequest {
            shared: TabShared,
        }

        impl RequestHandler {
            fn on_before_browse(
                &self,
                _browser: Option<&mut Browser>,
                frame: Option<&mut Frame>,
                request: Option<&mut Request>,
                user_gesture: ::std::os::raw::c_int,
                _is_redirect: ::std::os::raw::c_int,
            ) -> ::std::os::raw::c_int {
                let Some(req) = request else { return 0 };
                let raw_target = CefString::from(&req.url()).to_string();
                let target = raw_target.trim().to_ascii_lowercase();
                let current = frame
                    .map(|f| CefString::from(&f.url()).to_string().trim().to_ascii_lowercase())
                    .unwrap_or_default();
                let from_web = current.starts_with("http://") || current.starts_with("https://");
                if klyro_core::is_external_protocol_url(&raw_target) {
                    if user_gesture != 0 || !from_web {
                        open_external_protocol_url(&raw_target);
                    } else {
                        tracing::warn!(
                            "Bloqueada navegação web para protocolo externo sem gesto do usuário"
                        );
                    }
                    return 1;
                }
                if from_web
                    && (target.starts_with("file://")
                        || target.starts_with("klyro://")
                        || target.starts_with("chrome://")
                        || target.starts_with("devtools://"))
                {
                    tracing::warn!("Bloqueada navegação web -> esquema privilegiado: {target}");
                    return 1;
                }
                0
            }

            fn on_open_urlfrom_tab(
                &self,
                _browser: Option<&mut Browser>,
                _frame: Option<&mut Frame>,
                target_url: Option<&CefString>,
                target_disposition: WindowOpenDisposition,
                user_gesture: ::std::os::raw::c_int,
            ) -> ::std::os::raw::c_int {
                if let Some(url) = target_url {
                    let url_str = url.to_string();
                    if klyro_core::is_external_protocol_url(&url_str) {
                        if user_gesture != 0 {
                            open_external_protocol_url(&url_str);
                        } else {
                            tracing::warn!(
                                "Bloqueada aba externa para protocolo externo sem gesto do usuário"
                            );
                        }
                        return 1;
                    }
                }
                if target_disposition == WindowOpenDisposition::NEW_BACKGROUND_TAB
                    || target_disposition == WindowOpenDisposition::NEW_FOREGROUND_TAB
                {
                    if let Some(url) = target_url {
                        let url_str = url.to_string();
                        if is_safe_popup_url(&url_str) {
                            let activate =
                                target_disposition != WindowOpenDisposition::NEW_BACKGROUND_TAB;
                            let _ = self.shared.tx.send(BrowserEvent::NewTabRequested {
                                url: url_str,
                                incognito: self.shared.incognito,
                                activate,
                            });
                            return 1;
                        }
                    }
                }
                0
            }

            fn resource_request_handler(
                &self,
                _browser: Option<&mut Browser>,
                _frame: Option<&mut Frame>,
                _request: Option<&mut Request>,
                _is_navigation: ::std::os::raw::c_int,
                _is_download: ::std::os::raw::c_int,
                _request_initiator: Option<&CefString>,
                _disable_default_handling: Option<&mut ::std::os::raw::c_int>,
            ) -> Option<ResourceRequestHandler> {
                Some(KlyroResourceRequest::new(self.shared.clone()))
            }
        }
    }

    wrap_request_context_handler! {
        struct KlyroContextRequestHandler {
            shared: TabShared,
        }

        impl RequestContextHandler {
            fn resource_request_handler(
                &self,
                _browser: Option<&mut Browser>,
                _frame: Option<&mut Frame>,
                _request: Option<&mut Request>,
                _is_navigation: ::std::os::raw::c_int,
                _is_download: ::std::os::raw::c_int,
                _request_initiator: Option<&CefString>,
                _disable_default_handling: Option<&mut ::std::os::raw::c_int>,
            ) -> Option<ResourceRequestHandler> {
                Some(KlyroResourceRequest::new(self.shared.clone()))
            }
        }
    }

    wrap_download_handler! {
        struct KlyroDownload {
            shared: TabShared,
        }

        impl DownloadHandler {
            fn can_download(
                &self,
                _browser: Option<&mut Browser>,
                _url: Option<&CefString>,
                _request_method: Option<&CefString>,
            ) -> ::std::os::raw::c_int {
                1
            }

            fn on_before_download(
                &self,
                _browser: Option<&mut Browser>,
                download_item: Option<&mut DownloadItem>,
                suggested_name: Option<&CefString>,
                callback: Option<&mut BeforeDownloadCallback>,
            ) -> ::std::os::raw::c_int {
                let (Some(item), Some(cb)) = (download_item, callback) else {
                    return 0;
                };
                let raw_name = suggested_name
                    .map(|s| s.to_string())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "download".to_string());
                let base_dir = self
                    .shared
                    .download_dir
                    .lock()
                    .map(|g| g.clone())
                    .unwrap_or_else(|_| PathBuf::from("."));
                let (name, full_path) = super::sanitize_download_path(&base_dir, &raw_name);
                let url = CefString::from(&item.url()).to_string();
                let mime_type = CefString::from(&item.mime_type()).to_string();
                let total_bytes = item.total_bytes();
                let dangerous = super::is_dangerous_download_name(&name);
                let key = item.id();

                if self.shared.ask_before_download.load(Ordering::Relaxed) || dangerous {
                    if let Ok(mut map) = pending_before_downloads().lock() {
                        map.insert(key, cb.clone());
                    }
                    let _ = self.shared.tx.send(BrowserEvent::DownloadPromptRequested {
                        download_key: key,
                        url,
                        suggested_name: name,
                        default_dir: base_dir.display().to_string(),
                        mime_type,
                        total_bytes,
                        is_dangerous: dangerous,
                    });
                    return 1;
                }

                let file_path = full_path.display().to_string();
                let _ = self.shared.tx.send(BrowserEvent::DownloadStarted {
                    download_key: key,
                    url,
                    suggested_name: name,
                    file_path: file_path.clone(),
                    mime_type,
                    total_bytes,
                });

                let path_str = CefString::from(file_path.as_str());
                cb.cont(Some(&path_str), 0);
                1
            }

            fn on_download_updated(
                &self,
                _browser: Option<&mut Browser>,
                download_item: Option<&mut DownloadItem>,
                callback: Option<&mut DownloadItemCallback>,
            ) {
                let Some(item) = download_item else { return };
                let key = item.id();
                let completed = item.is_complete() != 0;
                let cancelled = item.is_canceled() != 0;
                let failed = !completed
                    && !cancelled
                    && (item.is_interrupted() != 0
                        || (item.is_valid() != 0 && item.is_in_progress() == 0));
                if let Some(cb) = callback
                    && let Ok(mut map) = active_download_callbacks().lock()
                {
                    if completed || cancelled || failed {
                        map.remove(&key);
                    } else {
                        map.insert(key, cb.clone());
                    }
                }
                let _ = self.shared.tx.send(BrowserEvent::DownloadUpdated {
                    download_key: key,
                    received_bytes: item.received_bytes(),
                    total_bytes: item.total_bytes(),
                    completed,
                    cancelled,
                    failed,
                });
            }
        }
    }

    const CMD_OPEN_LINK_NEW_TAB: i32 = 26_501;
    const CMD_OPEN_LINK_NEW_TAB_ACTIVE: i32 = 26_502;
    const CMD_OPEN_LINK_INCOGNITO: i32 = 26_503;
    const CMD_COPY_LINK: i32 = 26_504;
    const CMD_OPEN_IMAGE_NEW_TAB: i32 = 26_505;
    const CMD_SAVE_IMAGE: i32 = 26_506;
    const CMD_COPY_IMAGE_URL: i32 = 26_507;
    const CMD_INSPECT: i32 = 26_508;

    fn extract_link_url(params: &ContextMenuParams) -> String {
        let link = CefString::from(&params.link_url()).to_string();
        if !link.is_empty() {
            link
        } else {
            CefString::from(&params.unfiltered_link_url()).to_string()
        }
    }

    wrap_context_menu_handler! {
        struct KlyroContextMenu {
            shared: TabShared,
        }

        impl ContextMenuHandler {
            fn on_before_context_menu(
                &self,
                browser: Option<&mut Browser>,
                _frame: Option<&mut Frame>,
                params: Option<&mut ContextMenuParams>,
                model: Option<&mut MenuModel>,
            ) {
                let (Some(params), Some(model)) = (params, model) else {
                    return;
                };
                // Garante que o foco X11 esteja no Chromium antes do CEF abrir o menu de contexto
                // (evita que o menu falhe silenciosamente quando a barra de URL/GTK ainda segurava foco).
                self.shared.gtk_holds_focus.store(false, Ordering::Relaxed);
                let _ = self.shared.tx.send(BrowserEvent::BrowserFocused);
                if let Some(host) = browser.and_then(|b| b.host()) {
                    let xid = host.window_handle();
                    if xid != 0 {
                        x11::set_input_focus(get_xdisplay().cast(), xid);
                    }
                    host.set_focus(1);
                }
                let mut idx = 0usize;
                let link_url = extract_link_url(params);
                if !link_url.is_empty() {
                    let lbl1 = CefString::from("Abrir link em nova aba");
                    let lbl2 = CefString::from("Abrir link em nova aba (ir para aba)");
                    let lbl3 = CefString::from("Abrir link em aba anônima");
                    let lbl4 = CefString::from("Copiar endereço do link");
                    model.insert_item_at(idx, CMD_OPEN_LINK_NEW_TAB, Some(&lbl1));
                    idx += 1;
                    model.insert_item_at(idx, CMD_OPEN_LINK_NEW_TAB_ACTIVE, Some(&lbl2));
                    idx += 1;
                    model.insert_item_at(idx, CMD_OPEN_LINK_INCOGNITO, Some(&lbl3));
                    idx += 1;
                    model.insert_item_at(idx, CMD_COPY_LINK, Some(&lbl4));
                    idx += 1;
                    model.insert_separator_at(idx);
                    idx += 1;
                }

                let src_url = CefString::from(&params.source_url()).to_string();
                if params.has_image_contents() != 0 && !src_url.is_empty() {
                    let lbl_open = CefString::from("Abrir imagem em nova aba");
                    let lbl_save = CefString::from("Salvar imagem como...");
                    let lbl_copy = CefString::from("Copiar endereço da imagem");
                    model.insert_item_at(idx, CMD_OPEN_IMAGE_NEW_TAB, Some(&lbl_open));
                    idx += 1;
                    model.insert_item_at(idx, CMD_SAVE_IMAGE, Some(&lbl_save));
                    idx += 1;
                    model.insert_item_at(idx, CMD_COPY_IMAGE_URL, Some(&lbl_copy));
                    idx += 1;
                    model.insert_separator_at(idx);
                }

                model.add_separator();
                let lbl_inspect = CefString::from("Inspecionar elemento (F12)");
                model.add_item(CMD_INSPECT, Some(&lbl_inspect));
            }

            fn on_context_menu_command(
                &self,
                browser: Option<&mut Browser>,
                _frame: Option<&mut Frame>,
                params: Option<&mut ContextMenuParams>,
                command_id: ::std::os::raw::c_int,
                _event_flags: EventFlags,
            ) -> ::std::os::raw::c_int {
                let Some(params) = params else { return 0 };
                match command_id {
                    CMD_OPEN_LINK_NEW_TAB => {
                        let url = extract_link_url(params);
                        if is_safe_popup_url(&url) {
                            let _ = self.shared.tx.send(BrowserEvent::NewTabRequested {
                                url,
                                incognito: self.shared.incognito,
                                activate: false,
                            });
                            return 1;
                        }
                    }
                    CMD_OPEN_LINK_NEW_TAB_ACTIVE => {
                        let url = extract_link_url(params);
                        if is_safe_popup_url(&url) {
                            let _ = self.shared.tx.send(BrowserEvent::NewTabRequested {
                                url,
                                incognito: self.shared.incognito,
                                activate: true,
                            });
                            return 1;
                        }
                    }
                    CMD_OPEN_LINK_INCOGNITO => {
                        let url = extract_link_url(params);
                        if is_safe_popup_url(&url) {
                            let _ = self.shared.tx.send(BrowserEvent::NewTabRequested {
                                url,
                                incognito: true,
                                activate: true,
                            });
                            return 1;
                        }
                    }
                    CMD_COPY_LINK => {
                        let url = extract_link_url(params);
                        if !url.is_empty() {
                            let _ = self.shared.tx.send(BrowserEvent::CopyToClipboard { text: url });
                            return 1;
                        }
                    }
                    CMD_OPEN_IMAGE_NEW_TAB => {
                        let url = CefString::from(&params.source_url()).to_string();
                        if is_safe_popup_url(&url) {
                            let page_ref = {
                                let f = CefString::from(&params.frame_url()).to_string();
                                if !f.is_empty() && f != "about:blank" {
                                    f
                                } else {
                                    CefString::from(&params.page_url()).to_string()
                                }
                            };
                            record_pending_media_referrer(&url, &page_ref);
                            let _ = self.shared.tx.send(BrowserEvent::NewTabRequested {
                                url,
                                incognito: self.shared.incognito,
                                activate: true,
                            });
                            return 1;
                        }
                    }
                    CMD_SAVE_IMAGE => {
                        let url = CefString::from(&params.source_url()).to_string();
                        if !url.is_empty()
                            && let Some(host) = browser.and_then(|b| b.host())
                        {
                            let page_ref = {
                                let f = CefString::from(&params.frame_url()).to_string();
                                if !f.is_empty() && f != "about:blank" {
                                    f
                                } else {
                                    CefString::from(&params.page_url()).to_string()
                                }
                            };
                            record_pending_media_referrer(&url, &page_ref);
                            let cef_url = CefString::from(url.as_str());
                            host.start_download(Some(&cef_url));
                            return 1;
                        }
                    }
                    CMD_COPY_IMAGE_URL => {
                        let url = CefString::from(&params.source_url()).to_string();
                        if !url.is_empty() {
                            let _ = self.shared.tx.send(BrowserEvent::CopyToClipboard { text: url });
                            return 1;
                        }
                    }
                    CMD_INSPECT => {
                        if let Some(host) = browser.and_then(|b| b.host()) {
                            let win_info = WindowInfo::default();
                            let settings = BrowserSettings::default();
                            host.show_dev_tools(Some(&win_info), None, Some(&settings), None);
                            return 1;
                        }
                    }
                    _ => {}
                }
                0
            }
        }
    }

    const ZOOM_STEPS: &[f64] = &[
        0.5, 0.67, 0.75, 0.8, 0.9, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0,
    ];

    pub fn apply_zoom_delta(browser: &Browser, delta: i32) -> Option<u32> {
        let host = browser.host()?;
        let cur_factor = 1.2_f64.powf(host.zoom_level());
        // Encontra o índice mais próximo do zoom atual.
        let mut closest_idx = 5usize; // 1.0
        let mut best_diff = f64::MAX;
        for (i, &f) in ZOOM_STEPS.iter().enumerate() {
            let diff = (f - cur_factor).abs();
            if diff < best_diff {
                best_diff = diff;
                closest_idx = i;
            }
        }
        let target_idx = if delta > 0 {
            (closest_idx + 1).min(ZOOM_STEPS.len() - 1)
        } else {
            closest_idx.saturating_sub(1)
        };
        let target_factor = ZOOM_STEPS[target_idx];
        let level = if (target_factor - 1.0).abs() < 0.001 {
            0.0
        } else {
            target_factor.log(1.2)
        };
        host.set_zoom_level(level);
        Some((target_factor * 100.0).round() as u32)
    }

    pub fn apply_zoom_reset(browser: &Browser) -> Option<u32> {
        let host = browser.host()?;
        host.set_zoom_level(0.0);
        Some(100)
    }

    fn insert_composed_text(browser: &Browser, text: &str, focus_on_editable_field: i32) {
        if focus_on_editable_field != 0
            && let Some(frame) = browser.focused_frame().or_else(|| browser.main_frame())
            && let Ok(text_json) = serde_json::to_string(text)
        {
            let script = format!("(()=>{{document.execCommand('insertText',false,{text_json});}})();");
            let code = CefString::from(script.as_str());
            let script_url = CefString::from("klyro://dead-keys");
            frame.execute_java_script(Some(&code), Some(&script_url), 0);
            return;
        }
        let Some(host) = browser.host() else { return };
        for ch in text.chars() {
            let key_ev = KeyEvent {
                size: std::mem::size_of::<KeyEvent>(),
                type_: KeyEventType::CHAR,
                modifiers: 0,
                windows_key_code: ch as i32,
                native_key_code: 0,
                is_system_key: 0,
                character: ch as u16,
                unmodified_character: ch as u16,
                focus_on_editable_field,
            };
            host.send_key_event(Some(&key_ev));
        }
    }

    wrap_keyboard_handler! {
        struct KlyroKeyboard {
            shared: TabShared,
        }

        impl KeyboardHandler {
            fn on_pre_key_event(
                &self,
                browser: Option<&mut Browser>,
                event: Option<&KeyEvent>,
                _os_event: Option<&mut sys::XEvent>,
                _is_keyboard_shortcut: Option<&mut ::std::os::raw::c_int>,
            ) -> ::std::os::raw::c_int {
                let (Some(browser), Some(ev)) = (browser, event) else {
                    return 0;
                };
                if ev.type_ != KeyEventType::RAWKEYDOWN && ev.type_ != KeyEventType::KEYDOWN {
                    return 0;
                }
                const CAPS_ON: u32 = 1; // CEF_EVENTFLAG_CAPS_LOCK_ON
                const SHIFT_DOWN: u32 = 2; // CEF_EVENTFLAG_SHIFT_DOWN
                const CTRL_DOWN: u32 = 4; // CEF_EVENTFLAG_CONTROL_DOWN
                const ALT_DOWN: u32 = 8; // CEF_EVENTFLAG_ALT_DOWN
                const ALTGR_DOWN: u32 = 2048; // CEF_EVENTFLAG_ALTGR_DOWN

                let ctrl = (ev.modifiers & CTRL_DOWN) != 0;
                let alt = (ev.modifiers & ALT_DOWN) != 0;
                let shift = (ev.modifiers & SHIFT_DOWN) != 0;

                if ctrl || alt {
                    if let Ok(mut pending) = self.shared.pending_dead_key.lock() {
                        *pending = None;
                    }
                    if ev.type_ != KeyEventType::RAWKEYDOWN || (ctrl && alt) {
                        return 0;
                    }
                    if alt {
                        let shortcut = if !shift {
                            match ev.windows_key_code {
                                0x25 => Some(BrowserShortcut::GoBack),      // Alt+Left
                                0x27 => Some(BrowserShortcut::GoForward),   // Alt+Right
                                0x24 => Some(BrowserShortcut::GoHome),      // Alt+Home
                                0x44 => Some(BrowserShortcut::FocusUrlBar), // Alt+D
                                _ => None,
                            }
                        } else {
                            None
                        };
                        if let Some(sc) = shortcut {
                            let _ = self.shared.tx.send(BrowserEvent::ShortcutRequested(sc));
                            return 1;
                        }
                        return 0;
                    }
                    let shortcut = match (shift, ev.windows_key_code) {
                        (false, 0x09) | (false, 0x22) => Some(BrowserShortcut::NextTab), // Ctrl+Tab / Ctrl+PageDown
                        (true, 0x09) | (false, 0x21) => Some(BrowserShortcut::PrevTab),  // Ctrl+Shift+Tab / Ctrl+PageUp
                        (false, 0x31..=0x38) => {
                            Some(BrowserShortcut::SwitchToTab((ev.windows_key_code - 0x31) as usize))
                        }
                        (false, 0x39) => Some(BrowserShortcut::SwitchToLastTab), // Ctrl+9
                        (false, 0x57) | (false, 0x73) => Some(BrowserShortcut::CloseTab), // Ctrl+W / Ctrl+F4
                        (false, 0x54) => Some(BrowserShortcut::NewTab),          // Ctrl+T
                        (true, 0x54) => Some(BrowserShortcut::ReopenClosedTab),  // Ctrl+Shift+T
                        (true, 0x4E) => Some(BrowserShortcut::NewIncognitoTab),  // Ctrl+Shift+N
                        (false, 0x4C) | (false, 0x4B) | (false, 0x45) => {
                            Some(BrowserShortcut::FocusUrlBar) // Ctrl+L / Ctrl+K / Ctrl+E
                        }
                        (false, 0x52) => Some(BrowserShortcut::Reload), // Ctrl+R
                        (true, 0x52) | (false, 0x74) => Some(BrowserShortcut::HardReload), // Ctrl+Shift+R / Ctrl+F5
                        (false, 0x44) => Some(BrowserShortcut::ToggleBookmark), // Ctrl+D
                        (false, 0x42) => Some(BrowserShortcut::ToggleSidebar),  // Ctrl+B
                        (false, 0x48) | (true, 0x2E) => Some(BrowserShortcut::OpenHistory), // Ctrl+H / Ctrl+Shift+Delete
                        (false, 0x4A) => Some(BrowserShortcut::OpenDownloads),  // Ctrl+J
                        (false, 0x46) => Some(BrowserShortcut::FindInPage),     // Ctrl+F
                        (false, 0x50) => Some(BrowserShortcut::Print),          // Ctrl+P
                        (true, 0x50) => Some(BrowserShortcut::OpenPasswords),   // Ctrl+Shift+P
                        (false, 0x53) => Some(BrowserShortcut::SavePage),       // Ctrl+S
                        (false, 0x55) => Some(BrowserShortcut::ViewSource),     // Ctrl+U
                        (true, 0x49) => Some(BrowserShortcut::OpenDevTools),    // Ctrl+Shift+I
                        (true, 0x4F) => Some(BrowserShortcut::OpenBookmarks),   // Ctrl+Shift+O
                        (false, 0xBC) => Some(BrowserShortcut::OpenSettings),   // Ctrl+,
                        (false, 0xDB) => Some(BrowserShortcut::VideoSpeedDown), // Ctrl+[
                        (false, 0xDD) => Some(BrowserShortcut::VideoSpeedUp),   // Ctrl+]
                        _ => None,
                    };
                    if let Some(sc) = shortcut {
                        let _ = self.shared.tx.send(BrowserEvent::ShortcutRequested(sc));
                        return 1;
                    }
                    let percent = match ev.windows_key_code {
                        0xBB | 0x6B => apply_zoom_delta(browser, 1),  // Ctrl + / = / Numpad +
                        0xBD | 0x6D => apply_zoom_delta(browser, -1), // Ctrl - / Numpad -
                        0x30 | 0x60 => apply_zoom_reset(browser),     // Ctrl 0 / Numpad 0
                        _ => return 0,
                    };
                    if let Some(p) = percent {
                        let _ = self.shared.tx.send(BrowserEvent::ZoomChanged {
                            tab_id: self.shared.tab_id,
                            percent: p,
                        });
                    }
                    return 1;
                }

                if ev.type_ == KeyEventType::RAWKEYDOWN && !shift {
                    let shortcut = match ev.windows_key_code {
                        0x74 => Some(BrowserShortcut::Reload),           // F5
                        0x75 => Some(BrowserShortcut::FocusUrlBar),      // F6
                        0x7A => Some(BrowserShortcut::ToggleFullscreen), // F11
                        0x7B => Some(BrowserShortcut::OpenDevTools),     // F12
                        _ => None,
                    };
                    if let Some(sc) = shortcut {
                        if let Ok(mut pending) = self.shared.pending_dead_key.lock() {
                            *pending = None;
                        }
                        let _ = self.shared.tx.send(BrowserEvent::ShortcutRequested(sc));
                        return 1;
                    }
                }

                // Composição manual de teclas mortas (dead keys) para acentos PT-BR sob CEF sem GTK.
                let level = (i32::from((ev.modifiers & ALTGR_DOWN) != 0) << 1)
                    | i32::from((ev.modifiers & SHIFT_DOWN) != 0);
                let keysym = if ev.native_key_code > 255 {
                    ev.native_key_code as u64
                } else {
                    x11::keycode_to_keysym(get_xdisplay().cast(), ev.native_key_code, level)
                };
                let detected_dead = klyro_core::DeadKey::from_x11_keysym(keysym)
                    .or_else(|| klyro_core::DeadKey::from_combining_char(ev.character))
                    .or_else(|| klyro_core::DeadKey::from_combining_char(ev.unmodified_character));

                let maybe_pending = self
                    .shared
                    .pending_dead_key
                    .lock()
                    .ok()
                    .and_then(|g| *g);

                if let Some(pending) = maybe_pending {
                    if klyro_core::is_x11_modifier_keysym(keysym)
                        || klyro_core::is_windows_modifier_vk(ev.windows_key_code)
                    {
                        return 0;
                    }
                    if let Ok(mut guard) = self.shared.pending_dead_key.lock() {
                        *guard = None;
                    }
                    if let Some(second) = detected_dead {
                        tracing::info!(
                            "DeadKey double/chain: type={:?} native={} vk={} mods={} keysym=0x{keysym:x} pending={pending:?} second={second:?}",
                            ev.type_,
                            ev.native_key_code,
                            ev.windows_key_code,
                            ev.modifiers
                        );
                        insert_composed_text(
                            browser,
                            &pending.standalone().to_string(),
                            ev.focus_on_editable_field,
                        );
                        if second != pending
                            && let Ok(mut guard) = self.shared.pending_dead_key.lock()
                        {
                            *guard = Some(second);
                        }
                        return 1;
                    }

                    let base_ch = char::from_u32(ev.character as u32)
                        .filter(|c| !c.is_control())
                        .or_else(|| {
                            let ch = klyro_core::x11_keysym_to_char(keysym)?;
                            if (ev.modifiers & CAPS_ON) != 0
                                && (ev.modifiers & SHIFT_DOWN) == 0
                                && ch.is_ascii_lowercase()
                            {
                                Some(ch.to_ascii_uppercase())
                            } else if (ev.modifiers & CAPS_ON) != 0
                                && (ev.modifiers & SHIFT_DOWN) != 0
                                && ch.is_ascii_uppercase()
                            {
                                Some(ch.to_ascii_lowercase())
                            } else {
                                Some(ch)
                            }
                        });

                    if let Some(ch) = base_ch {
                        if let Some(composed) = klyro_core::compose_dead_key(pending, ch) {
                            tracing::info!(
                                "DeadKey composed: type={:?} native={} vk={} mods={} keysym=0x{keysym:x} dead={pending:?} editable={}",
                                ev.type_,
                                ev.native_key_code,
                                ev.windows_key_code,
                                ev.modifiers,
                                ev.focus_on_editable_field
                            );
                            insert_composed_text(
                                browser,
                                &composed.to_string(),
                                ev.focus_on_editable_field,
                            );
                        } else {
                            let mut out = String::with_capacity(2);
                            out.push(pending.standalone());
                            out.push(ch);
                            insert_composed_text(browser, &out, ev.focus_on_editable_field);
                        }
                        return 1;
                    }
                    return 0;
                }

                if let Some(dead) = detected_dead {
                    tracing::info!(
                        "DeadKey detected: type={:?} native={} vk={} mods={} keysym=0x{keysym:x} dead={dead:?}",
                        ev.type_,
                        ev.native_key_code,
                        ev.windows_key_code,
                        ev.modifiers
                    );
                    if let Ok(mut guard) = self.shared.pending_dead_key.lock() {
                        *guard = Some(dead);
                    }
                    return 1;
                }

                0
            }
        }
    }

    wrap_focus_handler! {
        struct KlyroFocus {
            shared: TabShared,
        }

        impl FocusHandler {
            fn on_set_focus(
                &self,
                browser: Option<&mut Browser>,
                source: FocusSource,
            ) -> ::std::os::raw::c_int {
                if source == FocusSource::NAVIGATION
                    && self.shared.gtk_holds_focus.load(Ordering::Relaxed)
                {
                    // Impede que o Chromium recém-criado/navegado roube foco X11 enquanto a barra de endereço ou um diálogo GTK está ativo.
                    return 1;
                }
                if source == FocusSource::SYSTEM {
                    let is_active = self
                        .shared
                        .active_tab
                        .lock()
                        .ok()
                        .and_then(|g| *g)
                        == Some(self.shared.tab_id);
                    if !is_active {
                        return 1;
                    }
                    self.shared.gtk_holds_focus.store(false, Ordering::Relaxed);
                    if let Some(host) = browser.and_then(|b| b.host()) {
                        let xid = host.window_handle();
                        if xid != 0 {
                            x11::set_input_focus(get_xdisplay().cast(), xid);
                        }
                    }
                    let _ = self.shared.tx.send(BrowserEvent::BrowserFocused);
                }
                0
            }

            fn on_got_focus(&self, _browser: Option<&mut Browser>) {
                let is_active = self
                    .shared
                    .active_tab
                    .lock()
                    .ok()
                    .and_then(|g| *g)
                    == Some(self.shared.tab_id);
                if !is_active {
                    return;
                }
                self.shared.gtk_holds_focus.store(false, Ordering::Relaxed);
                let _ = self.shared.tx.send(BrowserEvent::BrowserFocused);
            }
        }
    }

    wrap_permission_handler! {
        struct KlyroPermission {
            shared: TabShared,
        }

        impl PermissionHandler {
            fn on_request_media_access_permission(
                &self,
                _browser: Option<&mut Browser>,
                _frame: Option<&mut Frame>,
                requesting_origin: Option<&CefString>,
                requested_permissions: u32,
                callback: Option<&mut MediaAccessCallback>,
            ) -> ::std::os::raw::c_int {
                let Some(cb) = callback else { return 0 };
                let origin = requesting_origin
                    .map(|s| normalize_origin_str(&s.to_string()))
                    .unwrap_or_default();
                let perms = media_perm_names(requested_permissions);
                if perms.is_empty() {
                    cb.cont(0);
                    return 1;
                }
                let all_allowed = self
                    .shared
                    .site_permissions
                    .lock()
                    .ok()
                    .and_then(|m| m.get(&origin).map(|s| perms.iter().all(|p| s.contains(p))))
                    .unwrap_or(false);
                if all_allowed {
                    cb.cont(requested_permissions);
                    return 1;
                }
                let request_id = self.shared.next_perm_id.fetch_add(1, Ordering::Relaxed);
                if let Ok(mut pending) = self.shared.pending_permissions.lock() {
                    pending.insert(
                        request_id,
                        PendingPermission::Media {
                            callback: cb.clone(),
                            requested: requested_permissions,
                        },
                    );
                }
                let _ = self.shared.tx.send(BrowserEvent::PermissionRequested {
                    request_id,
                    origin,
                    permissions: perms,
                });
                1
            }

            fn on_show_permission_prompt(
                &self,
                _browser: Option<&mut Browser>,
                _prompt_id: u64,
                requesting_origin: Option<&CefString>,
                requested_permissions: u32,
                callback: Option<&mut PermissionPromptCallback>,
            ) -> ::std::os::raw::c_int {
                let Some(cb) = callback else { return 0 };
                let origin = requesting_origin
                    .map(|s| normalize_origin_str(&s.to_string()))
                    .unwrap_or_default();
                let perms = prompt_perm_names(requested_permissions);
                if perms.is_empty() {
                    cb.cont(PermissionRequestResult::from(
                        sys::cef_permission_request_result_t::CEF_PERMISSION_RESULT_DENY,
                    ));
                    return 1;
                }
                let all_allowed = self
                    .shared
                    .site_permissions
                    .lock()
                    .ok()
                    .and_then(|m| m.get(&origin).map(|s| perms.iter().all(|p| s.contains(p))))
                    .unwrap_or(false);
                if all_allowed {
                    cb.cont(PermissionRequestResult::from(
                        sys::cef_permission_request_result_t::CEF_PERMISSION_RESULT_ACCEPT,
                    ));
                    return 1;
                }
                let request_id = self.shared.next_perm_id.fetch_add(1, Ordering::Relaxed);
                if let Ok(mut pending) = self.shared.pending_permissions.lock() {
                    pending.insert(
                        request_id,
                        PendingPermission::Prompt {
                            callback: cb.clone(),
                        },
                    );
                }
                let _ = self.shared.tx.send(BrowserEvent::PermissionRequested {
                    request_id,
                    origin,
                    permissions: perms,
                });
                1
            }
        }
    }

    wrap_dialog_handler! {
        struct KlyroDialog {
            shared: TabShared,
        }

        impl DialogHandler {
            fn on_file_dialog(
                &self,
                _browser: Option<&mut Browser>,
                mode: FileDialogMode,
                title: Option<&CefString>,
                default_file_path: Option<&CefString>,
                accept_filters: Option<&mut CefStringList>,
                _accept_extensions: Option<&mut CefStringList>,
                _accept_descriptions: Option<&mut CefStringList>,
                callback: Option<&mut FileDialogCallback>,
            ) -> ::std::os::raw::c_int {
                let Some(callback) = callback else { return 0 };
                let kind = if mode == FileDialogMode::OPEN_MULTIPLE {
                    FileDialogKind::OpenMultiple
                } else if mode == FileDialogMode::OPEN_FOLDER {
                    FileDialogKind::OpenFolder
                } else if mode == FileDialogMode::SAVE {
                    FileDialogKind::Save
                } else {
                    FileDialogKind::Open
                };
                let title = title.map(|t| t.to_string()).unwrap_or_default();
                let default_path = default_file_path.map(|p| p.to_string()).unwrap_or_default();
                let accept_filters: Vec<String> = accept_filters
                    .map(|l| l.clone().into_iter().collect())
                    .unwrap_or_default();
                let request_id = self.shared.next_dialog_id.fetch_add(1, Ordering::Relaxed);
                if let Ok(mut pending) = self.shared.pending_file_dialogs.lock() {
                    pending.insert(request_id, callback.clone());
                }
                let _ = self.shared.tx.send(BrowserEvent::FileDialogRequested {
                    request_id,
                    kind,
                    title,
                    default_path,
                    accept_filters,
                });
                1
            }
        }
    }

    wrap_client! {
        struct KlyroClient {
            life_span: LifeSpanHandler,
            display: DisplayHandler,
            load: LoadHandler,
            request: RequestHandler,
            download: DownloadHandler,
            context_menu: ContextMenuHandler,
            keyboard: KeyboardHandler,
            focus: FocusHandler,
            permission: PermissionHandler,
            dialog: DialogHandler,
        }

        impl Client {
            fn life_span_handler(&self) -> Option<LifeSpanHandler> {
                Some(self.life_span.clone())
            }
            fn display_handler(&self) -> Option<DisplayHandler> {
                Some(self.display.clone())
            }
            fn load_handler(&self) -> Option<LoadHandler> {
                Some(self.load.clone())
            }
            fn request_handler(&self) -> Option<RequestHandler> {
                Some(self.request.clone())
            }
            fn download_handler(&self) -> Option<DownloadHandler> {
                Some(self.download.clone())
            }
            fn context_menu_handler(&self) -> Option<ContextMenuHandler> {
                Some(self.context_menu.clone())
            }
            fn keyboard_handler(&self) -> Option<KeyboardHandler> {
                Some(self.keyboard.clone())
            }
            fn focus_handler(&self) -> Option<FocusHandler> {
                Some(self.focus.clone())
            }
            fn permission_handler(&self) -> Option<PermissionHandler> {
                Some(self.permission.clone())
            }
            fn dialog_handler(&self) -> Option<DialogHandler> {
                Some(self.dialog.clone())
            }
        }
    }

    pub struct RealCefState {
        pub browsers: Arc<Mutex<HashMap<TabId, Browser>>>,
        pub creating_tabs: Arc<Mutex<std::collections::HashSet<TabId>>>,
        pub pending_close_tabs: Arc<Mutex<std::collections::HashSet<TabId>>>,
        pub host_windows: Arc<Mutex<HashMap<TabId, u64>>>,
        pub pending_destroy_windows: Arc<Mutex<std::collections::HashSet<u64>>>,
        pub deferred_destroy_windows: Arc<Mutex<Vec<(u64, std::time::Instant)>>>,
        pub last_visible: Arc<Mutex<HashMap<TabId, bool>>>,
        pub active_tab: Arc<Mutex<Option<TabId>>>,
        pub viewport: Arc<Mutex<ViewportRect>>,
        pub force_dark_web: bool,
        pub block_youtube_shorts: Arc<AtomicBool>,
        pub gtk_holds_focus: Arc<AtomicBool>,
        pub download_dir: Arc<Mutex<PathBuf>>,
        pub ask_before_download: Arc<AtomicBool>,
        pub site_permissions: Arc<Mutex<BTreeMap<String, BTreeSet<String>>>>,
        pub pending_permissions: Arc<Mutex<HashMap<u64, PendingPermission>>>,
        pub next_perm_id: Arc<AtomicU64>,
        pub pending_file_dialogs: Arc<Mutex<HashMap<u64, FileDialogCallback>>>,
        pub next_dialog_id: Arc<AtomicU64>,
        pub video_speeds: Arc<Mutex<HashMap<TabId, f64>>>,
        pub incognito_ctx: Option<RequestContext>,
    }

    impl RealCefState {
        pub fn new(config: &KlyroConfig) -> Self {
            let incog_settings = RequestContextSettings {
                size: std::mem::size_of::<RequestContextSettings>(),
                cache_path: CefString::default(), // Efêmero em memória — nada gravado em disco
                persist_session_cookies: 0,
                ..Default::default()
            };
            let incognito_ctx = request_context_create_context(Some(&incog_settings), None);

            let state = Self {
                browsers: Arc::new(Mutex::new(HashMap::new())),
                creating_tabs: Arc::new(Mutex::new(std::collections::HashSet::new())),
                pending_close_tabs: Arc::new(Mutex::new(std::collections::HashSet::new())),
                host_windows: Arc::new(Mutex::new(HashMap::new())),
                pending_destroy_windows: Arc::new(Mutex::new(std::collections::HashSet::new())),
                deferred_destroy_windows: Arc::new(Mutex::new(Vec::new())),
                last_visible: Arc::new(Mutex::new(HashMap::new())),
                active_tab: Arc::new(Mutex::new(None)),
                viewport: Arc::new(Mutex::new(ViewportRect::default())),
                force_dark_web: config.force_dark_web,
                block_youtube_shorts: Arc::new(AtomicBool::new(config.block_youtube_shorts)),
                gtk_holds_focus: Arc::new(AtomicBool::new(false)),
                download_dir: Arc::new(Mutex::new(config.resolved_download_dir())),
                ask_before_download: Arc::new(AtomicBool::new(config.ask_before_download)),
                site_permissions: Arc::new(Mutex::new(config.allowed_site_permissions.clone())),
                pending_permissions: Arc::new(Mutex::new(HashMap::new())),
                next_perm_id: Arc::new(AtomicU64::new(1)),
                pending_file_dialogs: Arc::new(Mutex::new(HashMap::new())),
                next_dialog_id: Arc::new(AtomicU64::new(1)),
                video_speeds: Arc::new(Mutex::new(HashMap::new())),
                incognito_ctx,
            };
            state.apply_color_scheme(config.theme);
            state
        }

        pub fn set_block_youtube_shorts(&self, enabled: bool) {
            self.block_youtube_shorts.store(enabled, Ordering::Relaxed);
            let browsers: Vec<Browser> = self
                .browsers
                .lock()
                .ok()
                .map(|m| m.values().cloned().collect())
                .unwrap_or_default();
            for browser in browsers {
                if let Some(mut frame) = browser.main_frame() {
                    inject_youtube_shorts_blocker(Some(&mut frame), enabled);
                }
            }
        }

        pub fn apply_color_scheme(&self, mode: ThemeMode) {
            let variant = match mode {
                ThemeMode::Dark => ColorVariant::DARK,
                ThemeMode::Light => ColorVariant::LIGHT,
                ThemeMode::System => ColorVariant::SYSTEM,
            };
            if let Some(ctx) = request_context_get_global_context() {
                ctx.set_chrome_color_scheme(variant, 0);
            }
            if let Some(ctx) = &self.incognito_ctx {
                ctx.set_chrome_color_scheme(variant, 0);
            }
        }

        pub fn create_browser(
            &self,
            tab_id: TabId,
            url: &str,
            incognito: bool,
            parent_xid: u64,
            adblock: AdblockEngine,
            tx: Sender<BrowserEvent>,
            start_visible: bool,
        ) {
            let rect = self
                .viewport
                .lock()
                .map(|g| *g)
                .unwrap_or_default();
            let mut base_ctx = if incognito {
                let Some(ic) = self.incognito_ctx.clone() else {
                    tracing::error!(
                        "Contexto anônimo indisponível; recusando criar aba anônima no contexto persistente."
                    );
                    return;
                };
                Some(ic)
            } else {
                request_context_get_global_context()
            };

            if let Ok(mut pending_close) = self.pending_close_tabs.lock() {
                pending_close.remove(&tab_id);
            }
            if let Ok(mut creating) = self.creating_tabs.lock() {
                creating.insert(tab_id);
            }

            let display = x11::klyro_display();
            // Container filho de 24 bits dentro da janela GTK4 de 32 bits (resolve BadMatch/visual mismatch no X11).
            // Abas criadas em segundo plano nascem desmapeadas (evita piscar a janela inteira).
            let host_xid = x11::create_host_window_24bit(
                display,
                parent_xid,
                rect.x,
                rect.y,
                rect.width,
                rect.height,
                start_visible,
            );
            if host_xid != 0 {
                let prev_host = self
                    .host_windows
                    .lock()
                    .ok()
                    .and_then(|mut hw| hw.insert(tab_id, host_xid));
                if let Some(old_win) = prev_host
                    && old_win != host_xid
                {
                    x11::set_window_visible(display, old_win, false);
                    if let Ok(mut pending) = self.pending_destroy_windows.lock() {
                        pending.insert(old_win);
                    }
                }
            }
            let effective_parent = if host_xid != 0 { host_xid } else { parent_xid };
            let scale = klyro_core::detect_system_scale_factor().max(1.0);
            let cef_rect = Rect {
                x: 0,
                y: 0,
                width: ((rect.width as f64 / scale).round() as i32).max(100),
                height: ((rect.height as f64 / scale).round() as i32).max(100),
            };
            let mut window_info = WindowInfo::default().set_as_child(effective_parent, &cef_rect);
            // Alloy é obrigatório (e muito mais leve em RAM) para embutir em janela filha X11/GTK4.
            window_info.runtime_style = RuntimeStyle::ALLOY;
            let browser_settings = BrowserSettings {
                size: std::mem::size_of::<BrowserSettings>(),
                background_color: 0xFF18_181B,
                ..Default::default()
            };

            let audio_token = generate_audio_token();

            let shared = TabShared {
                tab_id,
                incognito,
                audio_token,
                blocked: Arc::new(AtomicU64::new(0)),
                adblock,
                tx,
                browsers: Arc::clone(&self.browsers),
                creating_tabs: Arc::clone(&self.creating_tabs),
                pending_close_tabs: Arc::clone(&self.pending_close_tabs),
                host_win: host_xid,
                host_windows: Arc::clone(&self.host_windows),
                pending_destroy_windows: Arc::clone(&self.pending_destroy_windows),
                deferred_destroy_windows: Arc::clone(&self.deferred_destroy_windows),
                last_visible: Arc::clone(&self.last_visible),
                active_tab: Arc::clone(&self.active_tab),
                viewport: Arc::clone(&self.viewport),
                audible_sources: Arc::new(Mutex::new(std::collections::HashSet::new())),
                force_dark_web: self.force_dark_web,
                block_youtube_shorts: Arc::clone(&self.block_youtube_shorts),
                gtk_holds_focus: Arc::clone(&self.gtk_holds_focus),
                download_dir: Arc::clone(&self.download_dir),
                ask_before_download: Arc::clone(&self.ask_before_download),
                site_permissions: Arc::clone(&self.site_permissions),
                pending_permissions: Arc::clone(&self.pending_permissions),
                next_perm_id: Arc::clone(&self.next_perm_id),
                pending_file_dialogs: Arc::clone(&self.pending_file_dialogs),
                next_dialog_id: Arc::clone(&self.next_dialog_id),
                video_speeds: Arc::clone(&self.video_speeds),
                pending_dead_key: Arc::new(Mutex::new(None)),
            };

            let mut ctx_handler = KlyroContextRequestHandler::new(shared.clone());
            let mut ctx = request_context_cef_create_context_shared(
                base_ctx.as_mut(),
                Some(&mut ctx_handler),
            )
            .or(base_ctx);

            let mut client = KlyroClient::new(
                KlyroLifeSpan::new(shared.clone()),
                KlyroDisplay::new(shared.clone()),
                KlyroLoad::new(shared.clone()),
                KlyroRequest::new(shared.clone()),
                KlyroDownload::new(shared.clone()),
                KlyroContextMenu::new(shared.clone()),
                KlyroKeyboard::new(shared.clone()),
                KlyroFocus::new(shared.clone()),
                KlyroPermission::new(shared.clone()),
                KlyroDialog::new(shared),
            );
            let url_cef = CefString::from(url);

            tracing::info!(
                "CEF create_browser tab={tab_id} url={url} gtk_xid=0x{parent_xid:x} host24_xid=0x{host_xid:x} rect=({}, {}, {}x{}) incog={incognito}",
                rect.x, rect.y, rect.width, rect.height
            );
            let created = browser_host_create_browser(
                Some(&window_info),
                Some(&mut client),
                Some(&url_cef),
                Some(&browser_settings),
                None,
                ctx.as_mut(),
            );
            if created == 0 {
                if let Ok(mut creating) = self.creating_tabs.lock() {
                    creating.remove(&tab_id);
                }
                if host_xid != 0 {
                    if let Ok(mut hw) = self.host_windows.lock() {
                        hw.remove(&tab_id);
                    }
                    x11::destroy_window(display, host_xid);
                }
            }
            tracing::info!("CEF browser_host_create_browser returned {created}");
        }

        pub fn sync_visibility(&self, active: Option<TabId>) {
            let active_changed = if let Ok(mut act) = self.active_tab.lock() {
                let changed = *act != active;
                *act = active;
                changed
            } else {
                false
            };
            let display = x11::klyro_display();
            let rect = self.viewport.lock().map(|g| *g).unwrap_or_default();
            let hosts = self
                .host_windows
                .lock()
                .map(|m| m.clone())
                .unwrap_or_default();

            // 1. Garante que TODOS os containers X11 inativos (inclusive os ainda em criação/hibernando)
            //    sejam desmapeados.
            //    Isso impede que um container cinza (#18181b) de uma aba em criação cubra a aba ativa.
            for (&id, &host_win) in &hosts {
                if active != Some(id) {
                    x11::set_window_visible(display, host_win, false);
                }
            }

            let entries: Vec<(TabId, Browser)> = self
                .browsers
                .lock()
                .map(|m| m.iter().map(|(&id, b)| (id, b.clone())).collect())
                .unwrap_or_default();

            // 2. Redimensiona e mapeia o filho CEF da aba ativa ANTES de mapear/elevar o container pai
            //    (reduz flash do fundo #18181b).
            for (id, browser) in entries {
                if let Some(host) = browser.host() {
                    let xid = host.window_handle();
                    let show = active == Some(id);
                    let was_shown = self
                        .last_visible
                        .lock()
                        .ok()
                        .and_then(|m| m.get(&id).copied());
                    let vis_changed = was_shown != Some(show);
                    if show {
                        x11::move_resize_window(display, xid, 0, 0, rect.width, rect.height);
                        x11::set_window_visible(display, xid, true);
                    } else if vis_changed {
                        x11::set_window_visible(display, xid, false);
                    }
                    // Força o compositor Viz/XWayland a repintar ao trocar de aba mesmo se `last_visible`
                    // já estiver `true` (ex.: corrida com `on_after_created` ou recuperação pós-crash de GPU).
                    if vis_changed || (show && active_changed) {
                        host.was_hidden(i32::from(!show));
                        if show {
                            host.was_resized();
                        }
                    }
                    if let Ok(mut vis) = self.last_visible.lock() {
                        vis.insert(id, show);
                    }
                }
            }

            // 3. Redimensiona, mapeia e eleva o container X11 ativo por último (com `XSync`).
            if let Some(act_id) = active
                && let Some(&host_win) = hosts.get(&act_id)
            {
                x11::move_resize_window(
                    display,
                    host_win,
                    rect.x,
                    rect.y,
                    rect.width,
                    rect.height,
                );
                x11::set_window_visible(display, host_win, true);
            }
        }
    }
}

#[cfg(feature = "cef-backend")]
pub use backend::{execute_subprocess_or_prepare, initialize_cef, shutdown_cef};

/// Interface unificada entre a UI GTK4 e o motor CEF (Chromium).
pub struct CefHost {
    pub status: EngineStatus,
    adblock: AdblockEngine,
    event_tx: Sender<BrowserEvent>,
    event_rx: Receiver<BrowserEvent>,
    #[cfg(feature = "cef-backend")]
    real: backend::RealCefState,
    #[cfg(not(feature = "cef-backend"))]
    active_handles: HashMap<TabId, bool>,
}

/// No-op: com `multi_threaded_message_loop: 1`, o CEF executa o próprio loop em thread dedicada.
pub fn pump_cef_work() {}

impl CefHost {
    pub fn new(config: &KlyroConfig, _paths: &KlyroPaths, adblock: AdblockEngine) -> Self {
        let (event_tx, event_rx) = mpsc::channel();
        let cef_dir = std::env::var("CEF_PATH")
            .ok()
            .map(std::path::PathBuf::from)
            .filter(|p| p.join("libcef.so").is_file())
            .or_else(|| {
                let sys = std::path::PathBuf::from("/usr/lib/cef");
                sys.join("libcef.so").is_file().then_some(sys)
            })
            .or_else(|| {
                std::env::var_os("HOME")
                    .map(|h| std::path::PathBuf::from(h).join(".local/share/cef"))
            })
            .unwrap_or_else(|| std::path::PathBuf::from("/opt/cef"));
        let exe_has_cef = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.join("libcef.so").is_file()))
            .unwrap_or(false);
        let cef_dir_present = exe_has_cef || cef_dir.join("libcef.so").is_file();
        let switches = build_cef_switches(config)
            .into_iter()
            .map(|(k, v)| match v {
                Some(val) => format!("--{k}={val}"),
                None => format!("--{k}"),
            })
            .collect();

        Self {
            status: EngineStatus {
                cef_active: cfg!(feature = "cef-backend"),
                cef_dir_present,
                cef_dir_path: cef_dir.display().to_string(),
                switches_summary: switches,
            },
            adblock,
            event_tx,
            event_rx,
            #[cfg(feature = "cef-backend")]
            real: backend::RealCefState::new(config),
            #[cfg(not(feature = "cef-backend"))]
            active_handles: HashMap::new(),
        }
    }

    pub fn poll_events(&self) -> Vec<BrowserEvent> {
        #[cfg(feature = "cef-backend")]
        {
            let dpy = crate::platform::x11::klyro_display();
            let ready: Vec<u64> = self
                .real
                .deferred_destroy_windows
                .lock()
                .ok()
                .map(|mut list| {
                    let now = std::time::Instant::now();
                    let mut done = Vec::new();
                    let mut i = 0;
                    while i < list.len() {
                        let (win, queued_at) = list[i];
                        let elapsed = now.duration_since(queued_at);
                        // Só destrói o container pai X11 depois que o Chromium remover `cef_xid`
                        // (evita `BadWindow` e crash `eglSwapBuffers` no processo GPU/Viz).
                        // Mantém fallback de 15 s para não vazar XIDs indefinidamente.
                        let safe_to_destroy = (elapsed >= std::time::Duration::from_millis(2500)
                            && !crate::platform::x11::window_has_children(dpy, win))
                            || elapsed >= std::time::Duration::from_millis(15_000);
                        if safe_to_destroy {
                            done.push(list.swap_remove(i).0);
                        } else {
                            i += 1;
                        }
                    }
                    done
                })
                .unwrap_or_default();
            for win in ready {
                crate::platform::x11::destroy_window(dpy, win);
            }
        }
        let mut out = Vec::new();
        while let Ok(ev) = self.event_rx.try_recv() {
            out.push(ev);
        }
        out
    }

    pub fn ensure_browser(
        &mut self,
        tab_id: TabId,
        url: &str,
        incognito: bool,
        parent_xid: Option<u64>,
    ) {
        self.ensure_browser_with_visibility(tab_id, url, incognito, parent_xid, true);
    }

    pub fn ensure_browser_with_visibility(
        &mut self,
        tab_id: TabId,
        url: &str,
        incognito: bool,
        parent_xid: Option<u64>,
        start_visible: bool,
    ) {
        #[cfg(feature = "cef-backend")]
        {
            let is_creating = self
                .real
                .creating_tabs
                .lock()
                .map(|m| m.contains(&tab_id))
                .unwrap_or(false);
            if is_creating
                && let Ok(mut pending_close) = self.real.pending_close_tabs.lock()
            {
                // Se o usuário clicou na aba enquanto ela ainda estava sendo criada, cancela o fechamento pendente.
                pending_close.remove(&tab_id);
            }
            let already_exists = is_creating
                || self
                    .real
                    .browsers
                    .lock()
                    .map(|m| m.contains_key(&tab_id))
                    .unwrap_or(false);
            if !already_exists && let Some(xid) = parent_xid {
                self.real.create_browser(
                    tab_id,
                    url,
                    incognito,
                    xid,
                    self.adblock.clone(),
                    self.event_tx.clone(),
                    start_visible,
                );
            }
        }
        #[cfg(not(feature = "cef-backend"))]
        {
            let _ = (url, incognito, parent_xid, start_visible, &self.adblock, &self.event_tx);
            self.active_handles.entry(tab_id).or_insert(true);
        }
    }

    pub fn navigate(&mut self, tab_id: TabId, url: &str) {
        if klyro_core::is_external_protocol_url(url) {
            #[cfg(feature = "cef-backend")]
            {
                backend::open_external_protocol_url(url);
            }
            return;
        }
        #[cfg(feature = "cef-backend")]
        {
            use cef::{ImplBrowser, ImplFrame};
            let browser = self.real.browsers.lock().ok().and_then(|m| m.get(&tab_id).cloned());
            if let Some(browser) = browser
                && let Some(frame) = browser.main_frame()
            {
                let cef_url = cef::CefString::from(url);
                frame.load_url(Some(&cef_url));
            }
        }
        #[cfg(not(feature = "cef-backend"))]
        {
            let _ = url;
            self.active_handles.entry(tab_id).or_insert(true);
        }
    }

    pub fn go_back(&self, tab_id: TabId) {
        #[cfg(feature = "cef-backend")]
        {
            use cef::ImplBrowser;
            let browser = self.real.browsers.lock().ok().and_then(|m| m.get(&tab_id).cloned());
            if let Some(browser) = browser
                && browser.can_go_back() != 0
            {
                browser.go_back();
            }
        }
        let _ = tab_id;
    }

    pub fn go_forward(&self, tab_id: TabId) {
        #[cfg(feature = "cef-backend")]
        {
            use cef::ImplBrowser;
            let browser = self.real.browsers.lock().ok().and_then(|m| m.get(&tab_id).cloned());
            if let Some(browser) = browser
                && browser.can_go_forward() != 0
            {
                browser.go_forward();
            }
        }
        let _ = tab_id;
    }

    pub fn reload(&self, tab_id: TabId) {
        #[cfg(feature = "cef-backend")]
        {
            use cef::ImplBrowser;
            let browser = self.real.browsers.lock().ok().and_then(|m| m.get(&tab_id).cloned());
            if let Some(browser) = browser {
                browser.reload();
            }
        }
        let _ = tab_id;
    }

    pub fn reload_ignore_cache(&self, tab_id: TabId) {
        #[cfg(feature = "cef-backend")]
        {
            use cef::ImplBrowser;
            let browser = self.real.browsers.lock().ok().and_then(|m| m.get(&tab_id).cloned());
            if let Some(browser) = browser {
                browser.reload_ignore_cache();
            }
        }
        let _ = tab_id;
    }

    pub fn print(&self, tab_id: TabId) {
        #[cfg(feature = "cef-backend")]
        {
            use cef::{ImplBrowser, ImplBrowserHost};
            let browser = self.real.browsers.lock().ok().and_then(|m| m.get(&tab_id).cloned());
            if let Some(browser) = browser
                && let Some(host) = browser.host()
            {
                host.print();
            }
        }
        let _ = tab_id;
    }

    pub fn save_page(&self, tab_id: TabId, url: &str) {
        #[cfg(feature = "cef-backend")]
        {
            use cef::{ImplBrowser, ImplBrowserHost};
            let browser = self.real.browsers.lock().ok().and_then(|m| m.get(&tab_id).cloned());
            if let Some(browser) = browser
                && let Some(host) = browser.host()
            {
                let cef_url = cef::CefString::from(url);
                host.start_download(Some(&cef_url));
            }
        }
        let _ = (tab_id, url);
    }

    pub fn set_ask_before_download(&self, enabled: bool) {
        #[cfg(feature = "cef-backend")]
        self.real
            .ask_before_download
            .store(enabled, std::sync::atomic::Ordering::Relaxed);
        let _ = enabled;
    }

    pub fn set_download_dir(&self, dir: std::path::PathBuf) {
        #[cfg(feature = "cef-backend")]
        if let Ok(mut g) = self.real.download_dir.lock() {
            *g = dir;
        }
        #[cfg(not(feature = "cef-backend"))]
        let _ = dir;
    }

    pub fn start_download_url(&self, active_tab: Option<TabId>, url: &str) -> bool {
        #[cfg(feature = "cef-backend")]
        {
            use cef::{ImplBrowser, ImplBrowserHost};
            let browser = self.real.browsers.lock().ok().and_then(|m| {
                active_tab
                    .and_then(|id| m.get(&id).cloned())
                    .or_else(|| m.values().next().cloned())
            });
            if let Some(browser) = browser
                && let Some(host) = browser.host()
            {
                let cef_url = cef::CefString::from(url);
                host.start_download(Some(&cef_url));
                return true;
            }
            false
        }
        #[cfg(not(feature = "cef-backend"))]
        {
            let _ = (active_tab, url);
            false
        }
    }

    pub fn eval_js(&self, tab_id: TabId, script: &str) {
        #[cfg(feature = "cef-backend")]
        {
            use cef::{ImplBrowser, ImplFrame};
            let browser = self
                .real
                .browsers
                .lock()
                .ok()
                .and_then(|m| m.get(&tab_id).cloned());
            if let Some(browser) = browser
                && let Some(frame) = browser.main_frame()
            {
                let code = cef::CefString::from(script);
                let url = cef::CefString::from("klyro://mpris");
                frame.execute_java_script(Some(&code), Some(&url), 0);
            }
        }
        #[cfg(not(feature = "cef-backend"))]
        {
            let _ = (tab_id, script);
        }
    }

    pub fn find(
        &self,
        tab_id: TabId,
        text: &str,
        forward: bool,
        match_case: bool,
        find_next: bool,
    ) {
        #[cfg(feature = "cef-backend")]
        {
            use cef::{ImplBrowser, ImplBrowserHost};
            let browser = self.real.browsers.lock().ok().and_then(|m| m.get(&tab_id).cloned());
            if let Some(browser) = browser
                && let Some(host) = browser.host()
            {
                let q = cef::CefString::from(text);
                host.find(
                    Some(&q),
                    i32::from(forward),
                    i32::from(match_case),
                    i32::from(find_next),
                );
            }
        }
        let _ = (tab_id, text, forward, match_case, find_next);
    }

    pub fn stop_finding(&self, tab_id: TabId, clear_selection: bool) {
        #[cfg(feature = "cef-backend")]
        {
            use cef::{ImplBrowser, ImplBrowserHost};
            let browser = self.real.browsers.lock().ok().and_then(|m| m.get(&tab_id).cloned());
            if let Some(browser) = browser
                && let Some(host) = browser.host()
            {
                host.stop_finding(i32::from(clear_selection));
            }
        }
        let _ = (tab_id, clear_selection);
    }

    pub fn set_audio_muted(&self, tab_id: TabId, muted: bool) {
        #[cfg(feature = "cef-backend")]
        {
            use cef::{ImplBrowser, ImplBrowserHost};
            let browser = self.real.browsers.lock().ok().and_then(|m| m.get(&tab_id).cloned());
            if let Some(browser) = browser
                && let Some(host) = browser.host()
            {
                host.set_audio_muted(i32::from(muted));
            }
        }
        let _ = (tab_id, muted);
    }

    /// Define a velocidade de reprodução de vídeos/áudios HTML5 da aba (`0.1` a `6.0`),
    /// aplicando imediatamente no frame principal e em todos os iframes carregados.
    pub fn set_video_speed(&self, tab_id: TabId, rate: f64) -> f64 {
        let clamped = (rate.clamp(0.1, 6.0) * 100.0).round() / 100.0;
        #[cfg(feature = "cef-backend")]
        {
            use cef::{ImplBrowser, ImplFrame, sys};
            if let Ok(mut sp) = self.real.video_speeds.lock() {
                if (clamped - 1.0).abs() <= 0.001 {
                    sp.remove(&tab_id);
                } else {
                    sp.insert(tab_id, clamped);
                }
            }
            let browser = self.real.browsers.lock().ok().and_then(|m| m.get(&tab_id).cloned());
            if let Some(browser) = browser {
                let mut main_id = None;
                if let Some(mut mf) = browser.main_frame() {
                    main_id = Some(cef::CefString::from(&mf.identifier()).to_string());
                    backend::inject_video_speed(Some(&mut mf), clamped);
                }
                let mut list = cef::CefStringList::new();
                browser.frame_identifiers(Some(&mut list));
                let raw: *mut sys::_cef_string_list_t = (&mut list).into();
                if !raw.is_null() {
                    unsafe {
                        let count = sys::cef_string_list_size(raw);
                        for i in 0..count {
                            let mut val: sys::cef_string_t = std::mem::zeroed();
                            if sys::cef_string_list_value(raw, i, &mut val) > 0 {
                                let fid_cef = cef::CefString::from(val);
                                let fid_str = fid_cef.to_string();
                                if main_id.as_deref() == Some(fid_str.as_str()) {
                                    continue;
                                }
                                if let Some(mut f) = browser.frame_by_identifier(Some(&fid_cef)) {
                                    backend::inject_video_speed(Some(&mut f), clamped);
                                }
                            }
                        }
                    }
                }
            }
        }
        let _ = tab_id;
        clamped
    }

    pub fn open_devtools(&self, tab_id: TabId) {
        #[cfg(feature = "cef-backend")]
        {
            use cef::{ImplBrowser, ImplBrowserHost};
            let browser = self.real.browsers.lock().ok().and_then(|m| m.get(&tab_id).cloned());
            if let Some(browser) = browser
                && let Some(host) = browser.host()
            {
                let win_info = cef::WindowInfo::default();
                let settings = cef::BrowserSettings::default();
                host.show_dev_tools(Some(&win_info), None, Some(&settings), None);
            }
        }
        let _ = tab_id;
    }

    /// Libera completamente o processo renderer da aba hibernada.
    pub fn hibernate_tab(&mut self, tab_id: TabId) {
        #[cfg(feature = "cef-backend")]
        {
            use cef::{ImplBrowser, ImplBrowserHost};
            let removed = self.real.browsers.lock().ok().and_then(|mut m| m.remove(&tab_id));
            let in_flight = self
                .real
                .creating_tabs
                .lock()
                .ok()
                .map(|m| m.contains(&tab_id))
                .unwrap_or(false);
            if let Ok(mut vis) = self.real.last_visible.lock() {
                vis.remove(&tab_id);
            }
            if in_flight
                && let Ok(mut pending_close) = self.real.pending_close_tabs.lock()
            {
                pending_close.insert(tab_id);
            }
            if let Some(host_win) = self.real.host_windows.lock().ok().and_then(|mut m| m.remove(&tab_id)) {
                let dpy = crate::platform::x11::klyro_display();
                // Esconde imediatamente, mas só destrói em `on_before_close` (evita crash do processo GPU).
                crate::platform::x11::set_window_visible(dpy, host_win, false);
                if removed.is_some() || in_flight {
                    if let Ok(mut pending) = self.real.pending_destroy_windows.lock() {
                        pending.insert(host_win);
                    }
                } else {
                    crate::platform::x11::destroy_window(dpy, host_win);
                }
            }
            if let Some(browser) = removed
                && let Some(host) = browser.host()
            {
                host.was_hidden(1);
                host.close_browser(1);
            }
        }
        #[cfg(not(feature = "cef-backend"))]
        {
            self.active_handles.remove(&tab_id);
        }
        tracing::info!("Aba {tab_id} hibernada (renderer liberado para economizar RAM e CPU).");
    }

    pub fn close_tab(&mut self, tab_id: TabId) {
        self.hibernate_tab(tab_id);
    }

    pub fn has_browser(&self, tab_id: TabId) -> bool {
        #[cfg(feature = "cef-backend")]
        {
            self.real
                .browsers
                .lock()
                .ok()
                .map(|m| m.contains_key(&tab_id))
                .unwrap_or(false)
        }
        #[cfg(not(feature = "cef-backend"))]
        {
            self.active_handles.contains_key(&tab_id)
        }
    }

    pub fn set_active_tab(&mut self, tab_id: TabId) {
        #[cfg(feature = "cef-backend")]
        self.real.sync_visibility(Some(tab_id));
        let _ = tab_id;
    }

    pub fn set_theme_mode(&self, mode: ThemeMode) {
        #[cfg(feature = "cef-backend")]
        self.real.apply_color_scheme(mode);
        let _ = mode;
    }

    pub fn set_block_youtube_shorts(&self, enabled: bool) {
        #[cfg(feature = "cef-backend")]
        self.real.set_block_youtube_shorts(enabled);
        let _ = enabled;
    }

    pub fn set_site_permission(&self, origin: &str, perm: &str, allowed: bool) {
        #[cfg(feature = "cef-backend")]
        if let Ok(mut map) = self.real.site_permissions.lock() {
            if allowed {
                map.entry(origin.to_string())
                    .or_default()
                    .insert(perm.to_string());
            } else if let Some(set) = map.get_mut(origin) {
                set.remove(perm);
                if set.is_empty() {
                    map.remove(origin);
                }
            }
        }
        let _ = (origin, perm, allowed);
    }

    pub fn respond_permission(&self, request_id: u64, allow: bool) {
        #[cfg(feature = "cef-backend")]
        {
            use cef::{ImplMediaAccessCallback, ImplPermissionPromptCallback, PermissionRequestResult, sys};
            let entry = self
                .real
                .pending_permissions
                .lock()
                .ok()
                .and_then(|mut m| m.remove(&request_id));
            if let Some(pending) = entry {
                match pending {
                    backend::PendingPermission::Media { callback, requested } => {
                        callback.cont(if allow { requested } else { 0 });
                    }
                    backend::PendingPermission::Prompt { callback } => {
                        let res = if allow {
                            sys::cef_permission_request_result_t::CEF_PERMISSION_RESULT_ACCEPT
                        } else {
                            sys::cef_permission_request_result_t::CEF_PERMISSION_RESULT_DENY
                        };
                        callback.cont(PermissionRequestResult::from(res));
                    }
                }
            }
        }
        let _ = (request_id, allow);
    }

    pub fn respond_file_dialog(&self, request_id: u64, paths: Option<Vec<String>>) {
        #[cfg(feature = "cef-backend")]
        {
            use cef::ImplFileDialogCallback;
            let callback = self
                .real
                .pending_file_dialogs
                .lock()
                .ok()
                .and_then(|mut m| m.remove(&request_id));
            if let Some(callback) = callback {
                if let Some(paths) = paths
                    && !paths.is_empty()
                {
                    let mut list = cef::CefStringList::new();
                    for p in paths {
                        list.append(&p);
                    }
                    callback.cont(Some(&mut list));
                } else {
                    callback.cancel();
                }
            }
        }
        #[cfg(not(feature = "cef-backend"))]
        let _ = (request_id, paths);
    }

    pub fn zoom_delta(&self, tab_id: TabId, delta: i32) -> Option<u32> {
        #[cfg(feature = "cef-backend")]
        {
            let browser = self.real.browsers.lock().ok().and_then(|m| m.get(&tab_id).cloned());
            if let Some(browser) = browser {
                return backend::apply_zoom_delta(&browser, delta);
            }
            None
        }
        #[cfg(not(feature = "cef-backend"))]
        {
            let _ = (tab_id, delta);
            None
        }
    }

    pub fn zoom_reset(&self, tab_id: TabId) -> Option<u32> {
        #[cfg(feature = "cef-backend")]
        {
            let browser = self.real.browsers.lock().ok().and_then(|m| m.get(&tab_id).cloned());
            if let Some(browser) = browser {
                return backend::apply_zoom_reset(&browser);
            }
            None
        }
        #[cfg(not(feature = "cef-backend"))]
        {
            let _ = tab_id;
            None
        }
    }

    /// Libera o foco de teclado do Chromium filho e devolve o foco X11 para a janela GTK4 pai.
    /// Essencial para digitar na barra de endereço ou em diálogos sem vazar teclas para a página.
    pub fn release_focus_to_gtk(&self, gtk_xid: Option<u64>) {
        #[cfg(feature = "cef-backend")]
        {
            use cef::{ImplBrowser, ImplBrowserHost};
            use std::sync::atomic::Ordering;
            self.real.gtk_holds_focus.store(true, Ordering::Relaxed);
            let browsers: Vec<cef::Browser> = self
                .real
                .browsers
                .lock()
                .ok()
                .map(|m| m.values().cloned().collect())
                .unwrap_or_default();
            for browser in browsers {
                if let Some(host) = browser.host() {
                    host.set_focus(0);
                }
            }
            if let Some(xid) = gtk_xid {
                crate::platform::x11::set_input_focus(crate::platform::x11::klyro_display(), xid);
            }
        }
        let _ = gtk_xid;
    }

    /// Devolve o foco de teclado para o Chromium da aba ativa (ex.: após apertar Enter na URL).
    pub fn focus_browser(&self, tab_id: TabId) {
        #[cfg(feature = "cef-backend")]
        {
            use cef::{ImplBrowser, ImplBrowserHost};
            use std::sync::atomic::Ordering;
            self.real.gtk_holds_focus.store(false, Ordering::Relaxed);
            let browser = self.real.browsers.lock().ok().and_then(|m| m.get(&tab_id).cloned());
            if let Some(browser) = browser
                && let Some(host) = browser.host()
            {
                let xid = host.window_handle();
                if xid != 0 {
                    crate::platform::x11::set_input_focus(crate::platform::x11::klyro_display(), xid);
                }
                host.set_focus(1);
            }
        }
        let _ = tab_id;
    }

    /// Preenche automaticamente o formulário de login visível na aba ativa.
    pub fn autofill_credentials(&self, tab_id: TabId, username: &str, password: &str) {
        #[cfg(feature = "cef-backend")]
        {
            use cef::{ImplBrowser, ImplFrame};
            let browser = self.real.browsers.lock().ok().and_then(|m| m.get(&tab_id).cloned());
            if let Some(browser) = browser
                && let Some(frame) = browser.main_frame()
                && let (Ok(u_json), Ok(p_json)) = (
                    serde_json::to_string(username),
                    serde_json::to_string(password),
                )
            {
                let js = format!(
                    r#"(()=>{{
const user={u_json},pass={p_json};
const setVal=(el,v)=>{{
  if(!el)return;
  const proto=Object.getOwnPropertyDescriptor(HTMLInputElement.prototype,'value');
  if(proto&&proto.set)proto.set.call(el,v);else el.value=v;
  el.dispatchEvent(new Event('input',{{bubbles:true}}));
  el.dispatchEvent(new Event('change',{{bubbles:true}}));
}};
const isVis=(el)=>{{const r=el.getBoundingClientRect();return r.width>0&&r.height>0&&getComputedStyle(el).visibility!=='hidden';}};
const pws=[...document.querySelectorAll('input[type="password"]')].filter(isVis);
const pw=pws[0]||document.querySelector('input[type="password"]');
if(pw){{setVal(pw,pass);}}
const scope=(pw&&pw.form)||document;
const users=[...scope.querySelectorAll('input[type="email"],input[name*="user" i],input[name*="email" i],input[name*="login" i],input[autocomplete="username"],input[type="text"],input[type="tel"]')].filter(isVis);
let uEl=users.find(el=>el.type==='email'||el.autocomplete==='username')||users[0];
if(!uEl&&pw){{
  const all=[...scope.querySelectorAll('input')].filter(isVis);
  const idx=all.indexOf(pw);
  for(let i=idx-1;i>=0;i--){{const t=(all[i].type||'text').toLowerCase();if(t==='text'||t==='email'||t==='tel'){{uEl=all[i];break;}}}}
}}
if(uEl&&user){{setVal(uEl,user);}}
}})();"#
                );
                let code = cef::CefString::from(js.as_str());
                let script_url = cef::CefString::from("klyro://autofill");
                frame.execute_java_script(Some(&code), Some(&script_url), 0);
            }
        }
        let _ = (tab_id, username, password);
    }

    pub fn set_viewport_rect(&self, rect: ViewportRect) {
        #[cfg(feature = "cef-backend")]
        {
            if let Ok(mut vp) = self.real.viewport.lock() {
                *vp = rect;
            }
            let active = self.real.active_tab.lock().ok().and_then(|g| *g);
            self.real.sync_visibility(active);
        }
        let _ = rect;
    }

    #[allow(dead_code)]
    pub fn pump_work(&self) {
        pump_cef_work();
    }

    pub fn shutdown(&mut self) {
        #[cfg(feature = "cef-backend")]
        {
            use cef::{
                ImplBrowser, ImplBrowserHost, ImplMediaAccessCallback,
                ImplPermissionPromptCallback, PermissionRequestResult, sys,
            };
            // Cancela quaisquer prompts de permissão e callbacks de download pendentes antes de fechar.
            if let Ok(mut map) = backend::pending_before_downloads().lock() {
                map.clear();
            }
            if let Ok(mut map) = backend::active_download_callbacks().lock() {
                map.clear();
            }
            let pending_perms: Vec<_> = self
                .real
                .pending_permissions
                .lock()
                .map(|mut m| m.drain().collect())
                .unwrap_or_default();
            for (_, perm) in pending_perms {
                match perm {
                    backend::PendingPermission::Media { callback, .. } => callback.cont(0),
                    backend::PendingPermission::Prompt { callback } => {
                        callback.cont(PermissionRequestResult::from(
                            sys::cef_permission_request_result_t::CEF_PERMISSION_RESULT_DENY,
                        ));
                    }
                }
            }
            let all: Vec<_> = self
                .real
                .browsers
                .lock()
                .map(|mut m| m.drain().collect())
                .unwrap_or_default();
            for (_, browser) in all {
                if let Some(host) = browser.host() {
                    host.close_browser(1);
                }
            }
            // Bombeia o loop CEF brevemente para processar `on_before_close`.
            for _ in 0..20 {
                pump_cef_work();
                if self
                    .real
                    .pending_destroy_windows
                    .lock()
                    .map(|m| m.is_empty())
                    .unwrap_or(true)
                {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            let dpy = crate::platform::x11::klyro_display();
            if let Ok(mut pending) = self.real.pending_destroy_windows.lock() {
                for w in pending.drain() {
                    crate::platform::x11::destroy_window(dpy, w);
                }
            }
            if let Ok(mut deferred) = self.real.deferred_destroy_windows.lock() {
                for (w, _) in deferred.drain(..) {
                    crate::platform::x11::destroy_window(dpy, w);
                }
            }
            if let Ok(mut hw) = self.real.host_windows.lock() {
                for (_, w) in hw.drain() {
                    crate::platform::x11::destroy_window(dpy, w);
                }
            }
            if let Ok(mut vis) = self.real.last_visible.lock() {
                vis.clear();
            }
            self.real.incognito_ctx.take();
        }
        #[cfg(not(feature = "cef-backend"))]
        self.active_handles.clear();
    }
}

/// Atualiza em tempo real o DNS-over-HTTPS (Cloudflare `1.1.1.1` primário + Google `8.8.8.8` fallback)
/// na thread `TID_UI` do CEF sem exigir reinicialização do navegador.
pub fn apply_secure_dns_live(enabled: bool) {
    #[cfg(feature = "cef-backend")]
    {
        let mut task = backend::ApplyDnsTask::new(enabled);
        let _ = cef::post_task(cef::ThreadId::UI, Some(&mut task));
    }
    #[cfg(not(feature = "cef-backend"))]
    {
        let _ = enabled;
    }
}

/// Confirma um download pendente em `on_before_download` com o caminho escolhido pelo usuário.
pub fn confirm_pending_download(download_key: u32, target_path: &str) -> bool {
    #[cfg(feature = "cef-backend")]
    {
        backend::confirm_pending_download(download_key, target_path)
    }
    #[cfg(not(feature = "cef-backend"))]
    {
        let _ = (download_key, target_path);
        false
    }
}

/// Cancela um download pendente antes ou durante a transferência.
pub fn cancel_pending_download(download_key: u32) {
    #[cfg(feature = "cef-backend")]
    backend::cancel_pending_download(download_key);
    #[cfg(not(feature = "cef-backend"))]
    let _ = download_key;
}

/// Cancela um download em andamento no CEF pelo identificador `download_key`.
pub fn cancel_active_download_by_key(download_key: u32) {
    #[cfg(feature = "cef-backend")]
    backend::cancel_active_download(download_key);
    #[cfg(not(feature = "cef-backend"))]
    let _ = download_key;
}
