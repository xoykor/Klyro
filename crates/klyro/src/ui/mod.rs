mod adblock_updater;
mod apng_bg;
mod context_menu;
mod dialogs;
mod favicons;
pub mod state;
mod theme_store;

use crate::cef_host::{BrowserShortcut, CefHost, FileDialogKind, ViewportRect};
use crate::platform::extract_xid;
use adw::prelude::*;
use favicons::FaviconCache;
use klyro_core::{TabEntry, TabId, ThemeMode, UrlSuggestion, extract_host, resolve_input};
use state::{AppState, SharedState};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::Duration;

const SIDEBAR_EXPANDED_WIDTH: i32 = 244;
const SIDEBAR_RAIL_WIDTH: i32 = 50;

/// Detecta o fator de escala fracionário do sistema (ex.: KDE Plasma Xft.dpi=144 -> 1.5×).
fn detect_ui_scale() -> f64 {
    if let Some(settings) = gtk::Settings::default() {
        let raw_dpi = settings.gtk_xft_dpi();
        if raw_dpi > 0 {
            let dpi = raw_dpi as f64 / 1024.0;
            return (dpi / 96.0).clamp(1.0, 2.5);
        }
    }
    1.0
}

fn px(base: i32, scale: f64) -> i32 {
    (base as f64 * scale).round() as i32
}

/// Escala medidas `px` do CSS (mantendo bordas de `1px` nítidas) para acompanhar o DPI do sistema.
fn scale_css(raw: &str, scale: f64) -> String {
    if (scale - 1.0).abs() < 0.03 {
        return raw.to_string();
    }
    let bytes = raw.as_bytes();
    let mut out = String::with_capacity(raw.len() + 64);
    let mut i = 0;
    while i < bytes.len() {
        let c = bytes[i];
        if c.is_ascii_digit() {
            let start = i;
            while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'.') {
                i += 1;
            }
            if i + 2 <= bytes.len() && &bytes[i..i + 2] == b"px" {
                let next_is_ident = i + 2 < bytes.len()
                    && (bytes[i + 2].is_ascii_alphanumeric() || bytes[i + 2] == b'-');
                let num_str = &raw[start..i];
                if !next_is_ident && let Ok(v) = num_str.parse::<f64>() {
                    if v > 1.0 && v < 500.0 {
                        let scaled = (v * scale * 10.0).round() / 10.0;
                        if (scaled - scaled.round()).abs() < 0.05 {
                            out.push_str(&format!("{}px", scaled.round() as i32));
                        } else {
                            out.push_str(&format!("{scaled}px"));
                        }
                    } else {
                        out.push_str(num_str);
                        out.push_str("px");
                    }
                    i += 2;
                    continue;
                }
            }
            out.push_str(&raw[start..i]);
        } else {
            out.push(raw[i..].chars().next().unwrap());
            i += raw[i..].chars().next().unwrap().len_utf8();
        }
    }
    out
}

thread_local! {
    static THEME_CSS_PROVIDER: RefCell<Option<gtk::CssProvider>> = const { RefCell::new(None) };
}

fn apply_css(ui_scale: f64) {
    let provider = gtk::CssProvider::new();
    let mut css = scale_css(include_str!("style.css"), ui_scale);
    if ui_scale > 1.03 {
        let icon_px = px(16, ui_scale);
        let ctrl_icon_px = px(14, ui_scale);
        css.push_str(&format!(
            "\n.klyro-nav-btn image, .klyro-bottom-bar button image, .klyro-url-box button image {{ -gtk-icon-size: {icon_px}px; }}\n.klyro-headerbar windowcontrols button image {{ -gtk-icon-size: {ctrl_icon_px}px; }}\n"
        ));
    }
    provider.load_from_string(&css);
    if let Some(display) = gtk::gdk::Display::default() {
        gtk::style_context_add_provider_for_display(
            &display,
            &provider,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }
}

fn apply_custom_theme_css(
    state: &SharedState,
    chrome_root: &gtk::Overlay,
    bg_overlay: &gtk::Overlay,
    anim_gen: &Rc<Cell<u64>>,
    shutting_down: &Rc<Cell<bool>>,
) {
    let (themes_dir, theme_id, accent_override) = {
        let st = state.borrow();
        (
            st.paths.themes_dir.clone(),
            st.config.theme_id.clone(),
            st.config.accent_color.clone(),
        )
    };
    let theme = theme_id
        .as_deref()
        .and_then(|id| klyro_core::load_theme_by_id(&themes_dir, id));
    let animated =
        apng_bg::apply_animated_layers(bg_overlay, theme.as_ref(), anim_gen, shutting_down);
    let mut css = klyro_core::generate_theme_css(theme.as_ref(), accent_override.as_deref());
    if animated {
        chrome_root.add_css_class("klyro-chrome-animated");
        css.push_str("\n.klyro-chrome-root.klyro-chrome-animated { background-image: none; }\n");
    } else {
        chrome_root.remove_css_class("klyro-chrome-animated");
    }
    let Some(display) = gtk::gdk::Display::default() else {
        return;
    };
    THEME_CSS_PROVIDER.with(|slot| {
        if let Some(old) = slot.borrow_mut().take() {
            gtk::style_context_remove_provider_for_display(&display, &old);
        }
        if !css.is_empty() {
            let provider = gtk::CssProvider::new();
            provider.load_from_string(&css);
            gtk::style_context_add_provider_for_display(
                &display,
                &provider,
                gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 1,
            );
            *slot.borrow_mut() = Some(provider);
        }
    });
}

pub(crate) fn is_internal_url(url: &str) -> bool {
    url.starts_with("klyro://")
}

pub(crate) fn is_blank_or_internal(url: &str) -> bool {
    url.is_empty() || url == "about:blank" || is_internal_url(url)
}

fn settings_subtab_for_url(url: &str) -> &'static str {
    if url.starts_with("klyro://history") {
        "history"
    } else if url.starts_with("klyro://bookmarks") {
        "bookmarks"
    } else if url.starts_with("klyro://downloads") {
        "downloads"
    } else {
        "settings"
    }
}

fn internal_meta_for_subtab(subtab: &str) -> (&'static str, &'static str) {
    match subtab {
        "history" => ("klyro://history", "Histórico"),
        "bookmarks" => ("klyro://bookmarks", "Favoritos"),
        "downloads" => ("klyro://downloads", "Downloads"),
        _ => ("klyro://settings", "Configurações"),
    }
}

fn entry_has_focus(entry: &gtk::Entry) -> bool {
    entry.has_focus()
        || entry.is_focus()
        || entry
            .delegate()
            .is_some_and(|d| d.has_focus() || d.is_focus())
}

/// Garante que a aba atualmente ativa possua uma instância CEF criada e visível.
/// Essencial após fechar abas quando o foco cai em uma aba restaurada/hibernada ou recém-criada.
pub(crate) fn ensure_active_tab_browser(
    state: &SharedState,
    host: &mut CefHost,
    viewport: &gtk::Box,
) {
    let active = state
        .borrow()
        .tabs
        .active_tab()
        .map(|t| (t.id, t.url.clone(), t.incognito));
    if let Some((id, url, incog)) = active {
        let xid = extract_xid(viewport);
        if is_blank_or_internal(&url) {
            host.set_active_tab(id);
            host.release_focus_to_gtk(xid);
        } else {
            host.ensure_browser(id, &url, incog, xid);
            host.set_active_tab(id);
            host.focus_browser(id);
        }
    }
}

pub fn apply_theme(mode: ThemeMode) {
    let manager = adw::StyleManager::default();
    match mode {
        ThemeMode::Dark => manager.set_color_scheme(adw::ColorScheme::ForceDark),
        ThemeMode::Light => manager.set_color_scheme(adw::ColorScheme::ForceLight),
        ThemeMode::System => manager.set_color_scheme(adw::ColorScheme::Default),
    }
}

fn tab_monogram(tab: &TabEntry) -> String {
    if tab.incognito {
        return "◈".to_string();
    }
    if tab.url.is_empty() || tab.url == "about:blank" {
        return "○".to_string();
    }
    let host = extract_host(&tab.url).unwrap_or_default();
    let cleaned = host.strip_prefix("www.").unwrap_or(&host);
    let source = if !cleaned.is_empty() {
        cleaned
    } else {
        tab.display_title()
    };
    source
        .chars()
        .next()
        .map(|c| c.to_uppercase().to_string())
        .unwrap_or_else(|| "•".to_string())
}

fn build_tab_icon_widget(
    tab: &TabEntry,
    favicons: &Rc<RefCell<FaviconCache>>,
    pixel_size: i32,
) -> gtk::Widget {
    if is_internal_url(&tab.url) {
        let icon_name = match settings_subtab_for_url(&tab.url) {
            "history" => "view-history-symbolic",
            "bookmarks" => "user-bookmarks-symbolic",
            "downloads" => "folder-download-symbolic",
            _ => "configure-symbolic",
        };
        let img = gtk::Image::from_icon_name(icon_name);
        img.set_pixel_size(pixel_size);
        img.add_css_class("klyro-favicon");
        return img.upcast();
    }
    if !tab.incognito && (tab.url.is_empty() || tab.url == "about:blank") {
        let img = gtk::Image::from_icon_name("globe-symbolic");
        img.set_pixel_size(pixel_size);
        img.add_css_class("klyro-favicon");
        img.add_css_class("dim-label");
        if tab.hibernated {
            img.add_css_class("hibernated");
        }
        return img.upcast();
    }
    if !tab.incognito
        && let Some(tex) = favicons
            .borrow_mut()
            .get_or_fetch(&tab.url, tab.favicon_url.as_deref())
    {
        let img = gtk::Image::from_paintable(Some(&tex));
        img.set_pixel_size(pixel_size);
        img.add_css_class("klyro-favicon");
        if tab.hibernated {
            img.add_css_class("hibernated");
        }
        return img.upcast();
    }
    let badge = gtk::Label::new(Some(&tab_monogram(tab)));
    badge.add_css_class("klyro-tab-badge");
    badge.add_css_class("klyro-favicon-letter");
    badge.set_halign(gtk::Align::Center);
    badge.set_valign(gtk::Align::Center);
    if tab.hibernated {
        badge.add_css_class("hibernated");
    }
    badge.upcast()
}

/// Handle retornado por `build_window` para focar a janela e abrir URLs externas (instância única).
pub struct ExternalOpenHandle {
    pub window: adw::ApplicationWindow,
    pub open_url: Rc<dyn Fn(String)>,
}

/// Constrói a janela principal híbrida do Klyro (barra de título + autocomplete + favicons + menu contextual).
fn header_dl_badge_update(badge: &gtk::Label, count: usize) {
    if count == 0 {
        badge.set_visible(false);
    } else {
        let text = if count > 9 { "9+".to_string() } else { count.to_string() };
        badge.set_text(&text);
        badge.set_visible(true);
    }
}

fn format_video_speed(rate: f64) -> String {
    let r = (rate.clamp(0.1, 6.0) * 100.0).round() / 100.0;
    if (r * 10.0 - (r * 10.0).round()).abs() < 0.01 {
        format!("{r:.1}×")
    } else {
        format!("{r:.2}×")
    }
}

pub fn build_window(
    app: &adw::Application,
    app_state: AppState,
    initial_urls: Vec<String>,
) -> ExternalOpenHandle {
    let ui_scale = detect_ui_scale();
    tracing::info!("Escala de interface detectada: {ui_scale:.2}x");
    apply_css(ui_scale);
    apply_theme(app_state.config.theme);

    let cache_dir = app_state.paths.cache_dir.clone();
    let favicons = Rc::new(RefCell::new(FaviconCache::new(&cache_dir)));

    // Atualiza automaticamente EasyList, EasyPrivacy, uBlock Origin e Peter Lowe em background
    // se estiverem ausentes ou com mais de 72h.
    adblock_updater::spawn_update(
        app_state.paths.adblock_dir.clone(),
        app_state.adblock.clone(),
        false,
        None,
    );

    let state: SharedState = Rc::new(RefCell::new(app_state));
    let cef_host = {
        let st = state.borrow();
        Rc::new(RefCell::new(CefHost::new(
            &st.config,
            &st.paths,
            st.adblock.clone(),
        )))
    };

    let tab_zooms: Rc<RefCell<HashMap<TabId, u32>>> = Rc::new(RefCell::new(HashMap::new()));
    let tab_video_speeds: Rc<RefCell<HashMap<TabId, f64>>> = Rc::new(RefCell::new(HashMap::new()));
    let shutting_down = Rc::new(Cell::new(false));
    let theme_anim_gen = Rc::new(Cell::new(0u64));
    let open_perm_origins: Rc<RefCell<HashSet<String>>> = Rc::new(RefCell::new(HashSet::new()));

    gtk::Window::set_default_icon_name("br.klyro.Browser");
    let window = adw::ApplicationWindow::builder()
        .application(app)
        .title("Klyro")
        .icon_name("br.klyro.Browser")
        .default_width(1360)
        .default_height(840)
        .build();

    let last_media_tab: Rc<Cell<Option<TabId>>> = Rc::new(Cell::new(None));
    let mpris = {
        let st_m = state.clone();
        let host_m = cef_host.clone();
        let last_m = last_media_tab.clone();
        crate::mpris::MprisHandle::register(&window, move |method| {
            let target_tab = {
                let st = st_m.borrow();
                st.tabs
                    .tabs()
                    .iter()
                    .find(|t| t.is_audible)
                    .map(|t| t.id)
                    .or_else(|| last_m.get())
                    .or_else(|| st.tabs.active_id())
            };
            let Some(tid) = target_tab else { return };
            let js = match method {
                "PlayPause" => {
                    "(()=>{const v=[...document.querySelectorAll('video,audio')].find(m=>m.readyState>0)||document.querySelector('video,audio');if(v){if(v.paused)v.play();else v.pause();}})();"
                }
                "Play" => {
                    "(()=>{const v=[...document.querySelectorAll('video,audio')].find(m=>m.readyState>0)||document.querySelector('video,audio');if(v&&v.paused)v.play();})();"
                }
                "Pause" | "Stop" => {
                    "(()=>{document.querySelectorAll('video,audio').forEach(m=>{if(!m.paused)m.pause();});})();"
                }
                "Next" => {
                    "(()=>{const b=document.querySelector('.ytp-next-button,[aria-label*=\"Next\" i],[aria-label*=\"Próximo\" i]');if(b)b.click();})();"
                }
                "Previous" => {
                    "(()=>{const b=document.querySelector('.ytp-prev-button,[aria-label*=\"Previous\" i],[aria-label*=\"Anterior\" i]');if(b)b.click();})();"
                }
                _ => return,
            };
            host_m.borrow().eval_js(tid, js);
        })
    };

    let download_ids: Rc<RefCell<HashMap<u32, (i64, String, bool)>>> =
        Rc::new(RefCell::new(HashMap::new()));
    let dl_progress_map: Rc<RefCell<HashMap<u32, (i64, i64)>>> =
        Rc::new(RefCell::new(HashMap::new()));
    let pending_prompt_sizes: Rc<RefCell<HashMap<u32, (i64, i64)>>> =
        Rc::new(RefCell::new(HashMap::new()));
    let dl_done_gen: Rc<Cell<u64>> = Rc::new(Cell::new(0));

    let root_overlay = gtk::Overlay::new();
    root_overlay.add_css_class("klyro-chrome-root");
    let bg_overlay = gtk::Overlay::new();
    bg_overlay.set_can_target(false);
    bg_overlay.set_hexpand(true);
    bg_overlay.set_vexpand(true);
    root_overlay.set_child(Some(&bg_overlay));

    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
    root.set_hexpand(true);
    root.set_vexpand(true);
    apply_custom_theme_css(&state, &root_overlay, &bg_overlay, &theme_anim_gen, &shutting_down);

    // ==================== Barra de Título / Toolbar ====================
    let header = adw::HeaderBar::builder()
        .show_start_title_buttons(false)
        .show_end_title_buttons(true)
        .decoration_layout(":minimize,maximize,close")
        .centering_policy(adw::CenteringPolicy::Loose)
        .build();
    header.add_css_class("klyro-headerbar");

    let toggle_sidebar_btn = gtk::Button::from_icon_name("sidebar-show-symbolic");
    toggle_sidebar_btn.add_css_class("flat");
    toggle_sidebar_btn.add_css_class("klyro-nav-btn");
    toggle_sidebar_btn.set_tooltip_text(Some("Expandir / minimizar barra lateral (Ctrl+B)"));

    let back_btn = gtk::Button::from_icon_name("go-previous-symbolic");
    back_btn.add_css_class("flat");
    back_btn.add_css_class("klyro-nav-btn");
    back_btn.set_tooltip_text(Some("Voltar"));

    let fwd_btn = gtk::Button::from_icon_name("go-next-symbolic");
    fwd_btn.add_css_class("flat");
    fwd_btn.add_css_class("klyro-nav-btn");
    fwd_btn.set_tooltip_text(Some("Avançar"));

    let reload_btn = gtk::Button::from_icon_name("view-refresh-symbolic");
    reload_btn.add_css_class("flat");
    reload_btn.add_css_class("klyro-nav-btn");
    reload_btn.set_tooltip_text(Some("Recarregar (Ctrl+R)"));

    header.pack_start(&toggle_sidebar_btn);
    header.pack_start(&back_btn);
    header.pack_start(&fwd_btn);
    header.pack_start(&reload_btn);

    // Barra de endereço com largura máxima travada (nunca estica a janela)
    let url_clamp = adw::Clamp::builder()
        .maximum_size(px(760, ui_scale))
        .tightening_threshold(px(320, ui_scale))
        .unit(adw::LengthUnit::Px)
        .build();
    url_clamp.set_hexpand(true);

    let url_box = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    url_box.add_css_class("klyro-url-box");
    url_box.set_hexpand(true);
    url_box.set_overflow(gtk::Overflow::Hidden);

    let shield_btn = gtk::Button::from_icon_name("security-high-symbolic");
    shield_btn.add_css_class("flat");
    shield_btn.add_css_class("klyro-shield-btn");
    shield_btn.add_css_class("active");
    shield_btn.set_tooltip_text(Some("Segurança e proteções do site"));

    let url_entry = gtk::Entry::builder()
        .placeholder_text("Pesquisar no Bing ou digitar URL...")
        .hexpand(true)
        .width_chars(1)
        .max_width_chars(1)
        .build();
    url_entry.add_css_class("klyro-url-entry");
    url_entry.set_overflow(gtk::Overflow::Hidden);

    let star_btn = gtk::Button::from_icon_name("non-starred-symbolic");
    star_btn.add_css_class("flat");
    star_btn.add_css_class("klyro-nav-btn");
    star_btn.set_tooltip_text(Some("Favoritar página (Ctrl+D)"));

    url_box.append(&shield_btn);
    url_box.append(&url_entry);
    url_box.append(&star_btn);

    // Popover de preenchimento automático ancorado abaixo de `url_clamp`
    // (fora de `url_box`, que usa `Overflow::Hidden` para bordas arredondadas).
    let ac_popover = gtk::Popover::builder()
        .has_arrow(false)
        .autohide(false)
        .can_focus(false)
        .position(gtk::PositionType::Bottom)
        .build();
    ac_popover.add_css_class("klyro-autocomplete");
    ac_popover.set_offset(0, 4);
    ac_popover.set_parent(&url_clamp);
    let ac_list = gtk::Box::new(gtk::Orientation::Vertical, 2);
    ac_list.set_size_request(px(560, ui_scale), -1);
    ac_popover.set_child(Some(&ac_list));

    let ac_items: Rc<RefCell<Vec<UrlSuggestion>>> = Rc::new(RefCell::new(Vec::new()));
    let ac_selected: Rc<Cell<Option<usize>>> = Rc::new(Cell::new(None));
    let ac_pending_icons: Rc<RefCell<Vec<(String, gtk::Image)>>> =
        Rc::new(RefCell::new(Vec::new()));
    let suppress_ac: Rc<Cell<bool>> = Rc::new(Cell::new(false));
    let url_focused: Rc<Cell<bool>> = Rc::new(Cell::new(false));

    url_clamp.set_child(Some(&url_box));
    header.set_title_widget(Some(&url_clamp));

    let devtools_btn = gtk::Button::from_icon_name("applications-engineering-symbolic");
    devtools_btn.add_css_class("flat");
    devtools_btn.add_css_class("klyro-nav-btn");
    devtools_btn.set_tooltip_text(Some("DevTools (F12)"));

    let zoom_btn = gtk::Button::with_label("100%");
    zoom_btn.add_css_class("flat");
    zoom_btn.add_css_class("klyro-status-pill");
    zoom_btn.set_tooltip_text(Some("Zoom da página — clique para voltar a 100% (Ctrl+0)"));
    zoom_btn.set_visible(false);
    zoom_btn.set_margin_end(4);

    let header_downloads_btn = gtk::Button::from_icon_name("folder-download-symbolic");
    header_downloads_btn.add_css_class("flat");
    header_downloads_btn.add_css_class("klyro-nav-btn");
    header_downloads_btn.set_tooltip_text(Some("Downloads (Ctrl+J)"));

    let header_dl_bar = gtk::ProgressBar::new();
    header_dl_bar.add_css_class("klyro-dl-progress");
    header_dl_bar.set_can_target(false);
    header_dl_bar.set_valign(gtk::Align::End);
    header_dl_bar.set_halign(gtk::Align::Fill);
    header_dl_bar.set_margin_start(4);
    header_dl_bar.set_margin_end(4);
    header_dl_bar.set_margin_bottom(2);
    header_dl_bar.set_visible(false);

    let header_dl_badge = gtk::Label::new(None);
    header_dl_badge.add_css_class("klyro-dl-badge");
    header_dl_badge.set_can_target(false);
    header_dl_badge.set_halign(gtk::Align::End);
    header_dl_badge.set_valign(gtk::Align::Start);
    header_dl_badge.set_visible(false);

    let header_dl_wrap = gtk::Overlay::new();
    header_dl_wrap.set_child(Some(&header_downloads_btn));
    header_dl_wrap.add_overlay(&header_dl_bar);
    header_dl_wrap.add_overlay(&header_dl_badge);

    let speed_btn = gtk::Button::from_icon_name("media-seek-forward-symbolic");
    speed_btn.add_css_class("flat");
    speed_btn.add_css_class("klyro-nav-btn");
    speed_btn.set_tooltip_text(Some("Velocidade do vídeo (0.1× a 6.0×) — Ctrl+[ / Ctrl+]"));

    header.pack_end(&devtools_btn);
    header.pack_end(&zoom_btn);
    header.pack_end(&speed_btn);
    header.pack_end(&header_dl_wrap);
    root.append(&header);

    // ==================== Corpo Principal: Sidebar Retrátil | Viewport CEF ====================
    let body = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    body.set_vexpand(true);
    body.set_hexpand(true);

    let sidebar = gtk::Box::new(gtk::Orientation::Vertical, 6);
    sidebar.add_css_class("klyro-sidebar");
    sidebar.set_hexpand(false);

    let tabs_scroll = gtk::ScrolledWindow::builder()
        .vexpand(true)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vscrollbar_policy(gtk::PolicyType::External)
        .propagate_natural_width(false)
        .build();
    tabs_scroll.add_css_class("klyro-tabs-scroll");
    let tabs_area = gtk::Box::new(gtk::Orientation::Vertical, 0);
    tabs_area.set_hexpand(true);

    let tabs_box = gtk::Box::new(gtk::Orientation::Vertical, 3);
    tabs_box.set_hexpand(true);
    tabs_area.append(&tabs_box);

    let tabs_bottom_spacer = gtk::Box::new(gtk::Orientation::Vertical, 0);
    tabs_bottom_spacer.set_visible(false);
    tabs_area.append(&tabs_bottom_spacer);

    let freeze_bottom_px = Rc::new(Cell::new(0i32));
    let freeze_gen = Rc::new(Cell::new(0u64));
    let pending_scroll_restore: Rc<Cell<Option<f64>>> = Rc::new(Cell::new(None));
    let known_tabs: Rc<RefCell<Option<HashSet<TabId>>>> = Rc::new(RefCell::new(None));
    let bg_pulse_tabs: Rc<RefCell<HashSet<TabId>>> = Rc::new(RefCell::new(HashSet::new()));
    let closing_tabs: Rc<RefCell<HashSet<TabId>>> = Rc::new(RefCell::new(HashSet::new()));
    let tab_revealers: Rc<RefCell<HashMap<TabId, gtk::Revealer>>> =
        Rc::new(RefCell::new(HashMap::new()));
    let reset_tab_freeze: Rc<dyn Fn()> = {
        let bot_sp = tabs_bottom_spacer.clone();
        let bot_px = freeze_bottom_px.clone();
        let fgen = freeze_gen.clone();
        Rc::new(move || {
            fgen.set(fgen.get().wrapping_add(1));
            bot_px.set(0);
            bot_sp.set_size_request(-1, 0);
            bot_sp.set_visible(false);
        })
    };

    tabs_scroll.set_child(Some(&tabs_area));
    sidebar.append(&tabs_scroll);

    // Botão de nova aba fixado fora do trilho rolável (sempre visível, nunca escondido pelo scroll).
    let pinned_newtab_box = gtk::Box::new(gtk::Orientation::Vertical, 0);
    pinned_newtab_box.add_css_class("klyro-pinned-newtab");
    pinned_newtab_box.set_hexpand(true);

    let new_tab_row = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    let new_tab_btn = gtk::Button::with_label("+ Nova aba");
    new_tab_btn.add_css_class("flat");
    new_tab_btn.add_css_class("klyro-new-tab-btn");
    new_tab_btn.set_hexpand(true);
    let incog_btn = gtk::Button::with_label("Anônima");
    incog_btn.add_css_class("flat");
    incog_btn.add_css_class("klyro-new-tab-btn");
    incog_btn.set_tooltip_text(Some("Nova aba anônima (Ctrl+Shift+N)"));
    new_tab_row.append(&new_tab_btn);
    new_tab_row.append(&incog_btn);
    pinned_newtab_box.append(&new_tab_row);

    let rail_new_tab_btn = gtk::Button::with_label("+");
    rail_new_tab_btn.add_css_class("flat");
    rail_new_tab_btn.add_css_class("klyro-rail-tab");
    rail_new_tab_btn.set_hexpand(true);
    rail_new_tab_btn.set_halign(gtk::Align::Fill);
    rail_new_tab_btn.set_tooltip_text(Some("Nova aba (Ctrl+T)"));
    pinned_newtab_box.append(&rail_new_tab_btn);

    sidebar.append(&pinned_newtab_box);

    let bottom_bar = gtk::Box::new(gtk::Orientation::Horizontal, 2);
    bottom_bar.add_css_class("klyro-bottom-bar");

    let passwords_btn = gtk::Button::from_icon_name("dialog-password-symbolic");
    passwords_btn.add_css_class("flat");
    passwords_btn.add_css_class("klyro-nav-btn");
    passwords_btn.set_tooltip_text(Some("Senhas / KWallet (Ctrl+Shift+P)"));

    let import_btn = gtk::Button::from_icon_name("document-open-symbolic");
    import_btn.add_css_class("flat");
    import_btn.add_css_class("klyro-nav-btn");
    import_btn.set_tooltip_text(Some("Importar do Firefox (senhas, favoritos, histórico)"));

    let library_btn = gtk::Button::from_icon_name("user-bookmarks-symbolic");
    library_btn.add_css_class("flat");
    library_btn.add_css_class("klyro-nav-btn");
    library_btn.set_tooltip_text(Some("Favoritos e Histórico (Ctrl+H)"));

    let downloads_btn = gtk::Button::from_icon_name("folder-download-symbolic");
    downloads_btn.add_css_class("flat");
    downloads_btn.add_css_class("klyro-nav-btn");
    downloads_btn.set_tooltip_text(Some("Downloads (Ctrl+J)"));

    let settings_btn = gtk::Button::from_icon_name("emblem-system-symbolic");
    settings_btn.add_css_class("flat");
    settings_btn.add_css_class("klyro-nav-btn");
    settings_btn.set_tooltip_text(Some("Configurações"));

    bottom_bar.append(&passwords_btn);
    bottom_bar.append(&import_btn);
    bottom_bar.append(&library_btn);
    bottom_bar.append(&downloads_btn);
    bottom_bar.append(&settings_btn);
    sidebar.append(&bottom_bar);

    let viewport = gtk::Box::new(gtk::Orientation::Vertical, 0);
    viewport.set_hexpand(true);
    viewport.set_vexpand(true);
    viewport.set_halign(gtk::Align::Fill);
    viewport.set_valign(gtk::Align::Fill);
    viewport.add_css_class("klyro-viewport-placeholder");

    // Barra de favoritos (exibida apenas em nova aba por padrão).
    let bookmarks_bar = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    bookmarks_bar.add_css_class("klyro-bookmarks-bar");
    bookmarks_bar.set_visible(false);

    let bm_scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::External)
        .vscrollbar_policy(gtk::PolicyType::Never)
        .hexpand(true)
        .build();
    let bm_items_box = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    bm_items_box.set_valign(gtk::Align::Center);
    bm_scroll.set_child(Some(&bm_items_box));

    let bm_all_btn = gtk::Button::from_icon_name("user-bookmarks-symbolic");
    bm_all_btn.add_css_class("flat");
    bm_all_btn.add_css_class("klyro-bookmark-chip");
    bm_all_btn.set_tooltip_text(Some("Todos os favoritos (klyro://bookmarks)"));
    bookmarks_bar.append(&bm_scroll);
    bookmarks_bar.append(&bm_all_btn);
    viewport.append(&bookmarks_bar);

    let status_info_label = gtk::Label::builder()
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .max_width_chars(60)
        .justify(gtk::Justification::Center)
        .valign(gtk::Align::Center)
        .vexpand(true)
        .margin_start(24)
        .margin_end(24)
        .css_classes(["dim-label"])
        .build();
    viewport.append(&status_info_label);

    let content_stack = gtk::Stack::new();
    content_stack.set_hexpand(true);
    content_stack.set_vexpand(true);
    content_stack.set_transition_type(gtk::StackTransitionType::None);
    content_stack.add_named(&viewport, Some("browser"));

    let navigate_active_ref: Rc<RefCell<Option<Rc<dyn Fn(String)>>>> = Rc::new(RefCell::new(None));
    let rebuild_tabs_ref: Rc<RefCell<Option<Rc<dyn Fn()>>>> = Rc::new(RefCell::new(None));
    let rebuild_bookmarks_ref: Rc<RefCell<Option<Rc<dyn Fn()>>>> = Rc::new(RefCell::new(None));
    let syncing_internal_subtab = Rc::new(Cell::new(false));

    let settings_tab_view = {
        let host_theme = cef_host.clone();
        let host_shorts = cef_host.clone();
        let host_ask_dl = cef_host.clone();
        let host_dl_dir = cef_host.clone();
        let host_retry_dl = cef_host.clone();
        let nav_ref = navigate_active_ref.clone();
        let st_sub = state.clone();
        let st_theme = state.clone();
        let st_cancel = state.clone();
        let st_retry = state.clone();
        let dl_ids_cancel = download_ids.clone();
        let dl_prog_cancel = dl_progress_map.clone();
        let hdr_dl_btn_cancel = header_downloads_btn.clone();
        let hdr_dl_bar_cancel = header_dl_bar.clone();
        let hdr_dl_badge_cancel = header_dl_badge.clone();
        let side_dl_btn_cancel = downloads_btn.clone();
        let ro_theme = root_overlay.clone();
        let bgo_theme = bg_overlay.clone();
        let gen_theme = theme_anim_gen.clone();
        let shut_theme = shutting_down.clone();
        let fav_clear = favicons.clone();
        let rb_ref = rebuild_tabs_ref.clone();
        let sync_flag = syncing_internal_subtab.clone();
        dialogs::build_settings_tab_view(
            state.clone(),
            Rc::new(move |mode| {
                apply_theme(mode);
                host_theme.borrow().set_theme_mode(mode);
            }),
            Rc::new(move |enabled| {
                host_shorts.borrow().set_block_youtube_shorts(enabled);
            }),
            Rc::new(move || {
                apply_custom_theme_css(&st_theme, &ro_theme, &bgo_theme, &gen_theme, &shut_theme);
            }),
            Rc::new(move || {
                fav_clear.borrow_mut().clear();
            }),
            Rc::new(move |url| {
                if let Some(nav) = nav_ref.borrow().clone() {
                    nav(url);
                }
            }),
            Rc::new(move |subtab| {
                if sync_flag.get() {
                    return;
                }
                let (url, title) = internal_meta_for_subtab(subtab);
                let changed = {
                    let mut st = st_sub.borrow_mut();
                    if let Some(id) = st.tabs.active_id()
                        && let Some(tab) = st.tabs.get_mut(id)
                        && is_internal_url(&tab.url)
                        && tab.url != url
                    {
                        tab.url = url.to_string();
                        tab.title = title.to_string();
                        st.persist_session();
                        true
                    } else {
                        false
                    }
                };
                if changed && let Some(rb) = rb_ref.borrow().clone() {
                    rb();
                }
            }),
            Rc::new(move |enabled| {
                host_ask_dl.borrow().set_ask_before_download(enabled);
            }),
            Rc::new(move |dir| {
                host_dl_dir.borrow().set_download_dir(dir);
            }),
            Rc::new(move |db_id| {
                let found_key = dl_ids_cancel
                    .borrow()
                    .iter()
                    .find(|(_, (id, _, _))| *id == db_id)
                    .map(|(&k, _)| k);
                if let Some(dl_key) = found_key {
                    dl_ids_cancel.borrow_mut().remove(&dl_key);
                    let (got, tot) = dl_prog_cancel
                        .borrow_mut()
                        .remove(&dl_key)
                        .unwrap_or((0, 0));
                    crate::cef_host::cancel_active_download_by_key(dl_key);
                    let _ = st_cancel.borrow().storage.update_download(
                        db_id,
                        got,
                        tot,
                        klyro_core::DownloadStatus::Cancelled,
                    );
                    let active_count = dl_prog_cancel.borrow().len();
                    header_dl_badge_update(&hdr_dl_badge_cancel, active_count);
                    if active_count == 0 {
                        hdr_dl_btn_cancel.remove_css_class("klyro-dl-active");
                        hdr_dl_btn_cancel.remove_css_class("klyro-dl-start");
                        side_dl_btn_cancel.remove_css_class("klyro-dl-active");
                        hdr_dl_bar_cancel.set_visible(false);
                        hdr_dl_btn_cancel.set_tooltip_text(Some("Downloads (Ctrl+J)"));
                    }
                } else {
                    let _ = st_cancel.borrow().storage.update_download(
                        db_id,
                        0,
                        0,
                        klyro_core::DownloadStatus::Cancelled,
                    );
                }
            }),
            Rc::new(move |url| {
                let active = st_retry.borrow().tabs.active_id();
                if !host_retry_dl.borrow().start_download_url(active, &url) {
                    let _ = std::process::Command::new("xdg-open")
                        .arg(&url)
                        .stdin(std::process::Stdio::null())
                        .stdout(std::process::Stdio::null())
                        .stderr(std::process::Stdio::null())
                        .spawn();
                }
            }),
            ui_scale,
        )
    };
    content_stack.add_named(&settings_tab_view.root, Some("settings"));
    content_stack.set_visible_child_name("browser");

    let load_progress = gtk::ProgressBar::new();
    load_progress.add_css_class("klyro-load-progress");
    load_progress.set_visible(false);

    // Barra compacta de busca na página (Ctrl+F), acima do `content_stack` para nunca ser coberta pelo X11 do CEF.
    let find_bar = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    find_bar.add_css_class("klyro-bookmarks-bar");
    find_bar.set_margin_start(8);
    find_bar.set_margin_end(8);
    find_bar.set_margin_top(4);
    find_bar.set_margin_bottom(4);
    find_bar.set_visible(false);

    let find_entry = gtk::SearchEntry::builder()
        .placeholder_text("Buscar na página...")
        .hexpand(true)
        .build();
    let find_prev_btn = gtk::Button::from_icon_name("go-up-symbolic");
    find_prev_btn.add_css_class("flat");
    find_prev_btn.set_tooltip_text(Some("Anterior (Shift+Enter)"));
    let find_next_btn = gtk::Button::from_icon_name("go-down-symbolic");
    find_next_btn.add_css_class("flat");
    find_next_btn.set_tooltip_text(Some("Próximo (Enter)"));
    let find_close_btn = gtk::Button::from_icon_name("window-close-symbolic");
    find_close_btn.add_css_class("flat");
    find_close_btn.set_tooltip_text(Some("Fechar busca (Esc)"));
    find_bar.append(&find_entry);
    find_bar.append(&find_prev_btn);
    find_bar.append(&find_next_btn);
    find_bar.append(&find_close_btn);

    let content_col = gtk::Box::new(gtk::Orientation::Vertical, 0);
    content_col.set_hexpand(true);
    content_col.set_vexpand(true);
    content_col.append(&find_bar);
    content_col.append(&content_stack);

    body.append(&sidebar);
    body.append(&content_col);
    root.append(&load_progress);
    root.append(&body);
    root_overlay.add_overlay(&root);
    root_overlay.set_measure_overlay(&root, true);
    window.set_content(Some(&root_overlay));

    let apply_sidebar_mode: Rc<dyn Fn(bool)> = {
        let sidebar = sidebar.clone();
        let new_tab_row = new_tab_row.clone();
        let rail_new_tab_btn = rail_new_tab_btn.clone();
        let bottom_bar = bottom_bar.clone();
        Rc::new(move |collapsed: bool| {
            if collapsed {
                sidebar.add_css_class("rail");
                sidebar.set_size_request(px(SIDEBAR_RAIL_WIDTH, ui_scale), -1);
                new_tab_row.set_visible(false);
                rail_new_tab_btn.set_visible(true);
                bottom_bar.set_orientation(gtk::Orientation::Vertical);
                bottom_bar.set_halign(gtk::Align::Center);
            } else {
                sidebar.remove_css_class("rail");
                sidebar.set_size_request(px(SIDEBAR_EXPANDED_WIDTH, ui_scale), -1);
                new_tab_row.set_visible(true);
                rail_new_tab_btn.set_visible(false);
                bottom_bar.set_orientation(gtk::Orientation::Horizontal);
                bottom_bar.set_halign(gtk::Align::Fill);
            }
        })
    };
    apply_sidebar_mode(state.borrow().sidebar_collapsed);

    let sync_viewport_bounds: Rc<dyn Fn()> = {
        let window = window.clone();
        let viewport = viewport.clone();
        let cef_host = cef_host.clone();
        Rc::new(move || {
            let sf = window.scale_factor().max(1) as f32;
            let (tx, ty) = window
                .native()
                .map(|n| n.surface_transform())
                .unwrap_or((0.0, 0.0));
            if let Some(bounds) = viewport.compute_bounds(&window) {
                cef_host.borrow().set_viewport_rect(ViewportRect {
                    x: ((bounds.x() + tx as f32) * sf).round() as i32,
                    y: ((bounds.y() + ty as f32) * sf).round() as i32,
                    width: (bounds.width() * sf).round().max(1.0) as i32,
                    height: (bounds.height() * sf).round().max(1.0) as i32,
                });
            }
        })
    };

    let fullscreen_tab: Rc<Cell<Option<TabId>>> = Rc::new(Cell::new(None));
    let apply_web_fullscreen: Rc<dyn Fn(Option<TabId>)> = {
        let fullscreen_tab = fullscreen_tab.clone();
        let header = header.clone();
        let sidebar = sidebar.clone();
        let load_progress = load_progress.clone();
        let window = window.clone();
        let sync_bounds = sync_viewport_bounds.clone();
        Rc::new(move |target_tab: Option<TabId>| {
            let fs = target_tab.is_some();
            fullscreen_tab.set(target_tab);
            header.set_visible(!fs);
            sidebar.set_visible(!fs);
            if fs {
                load_progress.set_visible(false);
                window.fullscreen();
            } else {
                window.unfullscreen();
            }
            sync_bounds();
            let sb1 = sync_bounds.clone();
            gtk::glib::timeout_add_local_once(Duration::from_millis(60), move || sb1());
            let sb2 = sync_bounds.clone();
            gtk::glib::timeout_add_local_once(Duration::from_millis(180), move || sb2());
        })
    };

    let refresh_viewport_info: Rc<dyn Fn()> = {
        let state = state.clone();
        let cef_host = cef_host.clone();
        let window = window.clone();
        let status_info_label = status_info_label.clone();
        let url_entry = url_entry.clone();
        let url_box = url_box.clone();
        let star_btn = star_btn.clone();
        let bookmarks_bar_ref = bookmarks_bar.clone();
        let rb_bm_ref = rebuild_bookmarks_ref.clone();
        let shield_btn = shield_btn.clone();
        let suppress_ac = suppress_ac.clone();
        let url_focused = url_focused.clone();
        let content_stack = content_stack.clone();
        let settings_stack = settings_tab_view.stack.clone();
        let settings_refresh = settings_tab_view.refresh_all.clone();
        let sync_flag = syncing_internal_subtab.clone();
        let back_btn = back_btn.clone();
        let fwd_btn = fwd_btn.clone();
        let zoom_btn_ref = zoom_btn.clone();
        let tab_zooms_ref = tab_zooms.clone();
        let speed_btn_ref = speed_btn.clone();
        let tab_speeds_ref = tab_video_speeds.clone();
        let load_prog_ref = load_progress.clone();
        let sync_bounds = sync_viewport_bounds.clone();
        let fs_tab_ref = fullscreen_tab.clone();
        let apply_fs_ref = apply_web_fullscreen.clone();
        Rc::new(move || {
            let st = state.borrow();
            let host = cef_host.borrow();

            if let Some(fs_id) = fs_tab_ref.get()
                && st.tabs.active_id() != Some(fs_id)
            {
                apply_fs_ref(None);
            }

            if let Some(tab) = st.tabs.active_tab() {
                let is_internal = is_internal_url(&tab.url);
                let is_blank = tab.url.is_empty() || tab.url == "about:blank";

                back_btn.set_sensitive(!is_internal && !is_blank && tab.can_go_back);
                fwd_btn.set_sensitive(!is_internal && !is_blank && tab.can_go_forward);

                let z = tab_zooms_ref.borrow().get(&tab.id).copied().unwrap_or(100);
                zoom_btn_ref.set_label(&format!("{z}%"));
                zoom_btn_ref.set_visible(z != 100 && !is_internal && !is_blank);

                let spd = tab_speeds_ref.borrow().get(&tab.id).copied().unwrap_or(1.0);
                speed_btn_ref.set_visible(!is_internal && !is_blank);
                if (spd - 1.0).abs() <= 0.001 {
                    speed_btn_ref.remove_css_class("klyro-status-pill");
                    speed_btn_ref.add_css_class("klyro-nav-btn");
                    speed_btn_ref.set_icon_name("media-seek-forward-symbolic");
                    speed_btn_ref.set_tooltip_text(Some("Velocidade do vídeo (0.1× a 6.0×) — Ctrl+[ / Ctrl+]"));
                } else {
                    speed_btn_ref.remove_css_class("klyro-nav-btn");
                    speed_btn_ref.add_css_class("klyro-status-pill");
                    speed_btn_ref.set_label(&format_video_speed(spd));
                    speed_btn_ref.set_tooltip_text(Some(&format!(
                        "Velocidade do vídeo: {} — clique para ajustar (Ctrl+[ / Ctrl+])",
                        format_video_speed(spd)
                    )));
                }

                load_prog_ref.set_visible(tab.is_loading && !is_internal && !is_blank);
                if tab.is_loading {
                    load_prog_ref.pulse();
                }

                window.set_title(Some(&format!("{} — Klyro", tab.display_title())));
                if !url_focused.get() && !entry_has_focus(&url_entry) {
                    let display_url = if tab.url == "about:blank" {
                        ""
                    } else {
                        tab.url.as_str()
                    };
                    if url_entry.text().as_str() != display_url {
                        suppress_ac.set(true);
                        url_entry.set_text(display_url);
                        suppress_ac.set(false);
                    }
                }
                if tab.incognito {
                    url_box.add_css_class("incognito");
                } else {
                    url_box.remove_css_class("incognito");
                }
                let bookmarked = !is_internal && !is_blank && st.storage.is_bookmarked(&tab.url);
                star_btn.set_icon_name(if bookmarked {
                    "starred-symbolic"
                } else {
                    "non-starred-symbolic"
                });
                if bookmarked {
                    star_btn.add_css_class("klyro-starred");
                    star_btn.set_tooltip_text(Some("Remover dos favoritos (Ctrl+D)"));
                } else {
                    star_btn.remove_css_class("klyro-starred");
                    star_btn.set_tooltip_text(Some("Favoritar página (Ctrl+D)"));
                }
                star_btn.set_visible(!is_internal && !is_blank);
                star_btn.set_sensitive(!is_internal && !is_blank);
                let show_bm = is_blank && !is_internal;
                if show_bm && !bookmarks_bar_ref.is_visible()
                    && let Some(rb) = rb_bm_ref.borrow().clone()
                {
                    rb();
                }
                bookmarks_bar_ref.set_visible(show_bm);

                let is_https = tab.url.starts_with("https://");
                let host_opt = extract_host(&tab.url);
                let host_allowed = host_opt
                    .as_deref()
                    .map(|h| st.adblock.is_host_allowed(h))
                    .unwrap_or(false);
                let paused = host_allowed || !st.adblock.is_enabled();
                shield_btn.remove_css_class("active");
                shield_btn.remove_css_class("paused");
                shield_btn.remove_css_class("local");
                if is_internal {
                    shield_btn.set_icon_name("configure-symbolic");
                    shield_btn.add_css_class("local");
                    shield_btn.set_tooltip_text(Some("Página interna do Klyro"));
                } else if is_blank {
                    shield_btn.set_icon_name("security-medium-symbolic");
                    shield_btn.add_css_class("local");
                    shield_btn.set_tooltip_text(Some("Nova aba — proteções e segurança"));
                } else if paused {
                    shield_btn.set_icon_name("security-low-symbolic");
                    shield_btn.add_css_class("paused");
                    shield_btn.set_tooltip_text(Some("Adblock pausado neste site — clique para detalhes"));
                } else if !is_https {
                    shield_btn.set_icon_name("security-medium-symbolic");
                    shield_btn.add_css_class("paused");
                    shield_btn.set_tooltip_text(Some("Conexão HTTP não segura — clique para detalhes"));
                } else {
                    shield_btn.set_icon_name("security-high-symbolic");
                    shield_btn.add_css_class("active");
                    shield_btn.set_tooltip_text(Some("HTTPS seguro + Adblock ativo — clique para detalhes"));
                }

                let prev_page = content_stack.visible_child_name();
                if is_internal {
                    let target_sub = settings_subtab_for_url(&tab.url);
                    if settings_stack.visible_child_name().as_deref() != Some(target_sub) {
                        sync_flag.set(true);
                        settings_stack.set_visible_child_name(target_sub);
                        sync_flag.set(false);
                    }
                    if prev_page.as_deref() != Some("settings") {
                        content_stack.set_visible_child_name("settings");
                        drop(host);
                        drop(st);
                        settings_refresh();
                        return;
                    }
                } else if prev_page.as_deref() != Some("browser") {
                    content_stack.set_visible_child_name("browser");
                    let sb = sync_bounds.clone();
                    gtk::glib::idle_add_local_once(move || sb());
                }

                if host.status.cef_active {
                    if is_blank || is_internal {
                        status_info_label.set_text("");
                    } else {
                        status_info_label.set_text(&format!("Carregando {}...", tab.url));
                    }
                } else {
                    status_info_label.set_text(&format!(
                        "Shell nativo Klyro pronto (cofre KWallet, importador Firefox, adblock-rust).\nExecute ./scripts/setup-cef.sh para ativar o Chromium em {}.",
                        host.status.cef_dir_path
                    ));
                }
            }
        })
    };

    // Helper para tirar foco X11 do Chromium filho e entregar ao GTK4
    let grab_url_bar_focus: Rc<dyn Fn(bool)> = {
        let cef_host = cef_host.clone();
        let viewport = viewport.clone();
        let url_entry = url_entry.clone();
        Rc::new(move |select_all: bool| {
            let gtk_xid = extract_xid(&viewport);
            cef_host.borrow().release_focus_to_gtk(gtk_xid);
            url_entry.grab_focus();
            if select_all {
                url_entry.select_region(0, -1);
            }
        })
    };

    let release_url_bar_focus: Rc<dyn Fn()> = {
        let window = window.clone();
        let url_entry = url_entry.clone();
        let url_focused = url_focused.clone();
        let ac_popover = ac_popover.clone();
        Rc::new(move || {
            url_focused.set(false);
            ac_popover.popdown();
            if entry_has_focus(&url_entry) {
                gtk::prelude::GtkWindowExt::set_focus(&window, gtk::Widget::NONE);
            }
        })
    };

    // Fecha uma aba com animação suave de colapso/fade sem empurrar a primeira aba (ou fixadas) para baixo.
    // Usa `tabs_bottom_spacer` por 2s para manter a altura rolável estável ao fechar várias abas em sequência.
    let close_tab_with_freeze: Rc<dyn Fn(TabId)> = {
        let state = state.clone();
        let cef_host = cef_host.clone();
        let viewport = viewport.clone();
        let tabs_scroll = tabs_scroll.clone();
        let bot_sp = tabs_bottom_spacer.clone();
        let bot_px = freeze_bottom_px.clone();
        let fgen = freeze_gen.clone();
        let pending_scroll_restore = pending_scroll_restore.clone();
        let closing_tabs = closing_tabs.clone();
        let tab_revealers = tab_revealers.clone();
        let rebuild_tabs_ref = rebuild_tabs_ref.clone();
        let wake_hibernated_gen: Rc<Cell<u64>> = Rc::new(Cell::new(0));
        Rc::new(move |tab_id: TabId| {
            // Evita fechamento duplo durante os 150ms da animação.
            if !closing_tabs.borrow_mut().insert(tab_id) {
                return;
            }

            let collapsed = state.borrow().sidebar_collapsed;
            let fallback_h = if collapsed {
                px(42, ui_scale)
            } else {
                px(36, ui_scale)
            };

            let rev_opt = tab_revealers.borrow().get(&tab_id).cloned();
            let row_stride = rev_opt
                .as_ref()
                .and_then(|r| {
                    let h = r.height();
                    (h > 0).then_some(h + 3)
                })
                .unwrap_or(fallback_h + 3);

            // Dispara animação de saída (fade + slide collapse).
            if let Some(rev) = rev_opt {
                if let Some(child) = rev.child() {
                    child.add_css_class("klyro-tab-closing");
                }
                rev.set_transition_type(gtk::RevealerTransitionType::SlideDown);
                rev.set_transition_duration(140);
                rev.set_reveal_child(false);
            }

            let state = state.clone();
            let cef_host = cef_host.clone();
            let viewport = viewport.clone();
            let tabs_scroll = tabs_scroll.clone();
            let bot_sp = bot_sp.clone();
            let bot_px = bot_px.clone();
            let fgen = fgen.clone();
            let pending_scroll_restore = pending_scroll_restore.clone();
            let closing_tabs = closing_tabs.clone();
            let rebuild_tabs_ref = rebuild_tabs_ref.clone();
            let wake_gen = wake_hibernated_gen.clone();
            gtk::glib::timeout_add_local_once(Duration::from_millis(145), move || {
                closing_tabs.borrow_mut().remove(&tab_id);
                let prev_scroll = tabs_scroll.vadjustment().value();
                let (closed_idx, prev_active_idx, prev_len) = {
                    let st = state.borrow();
                    let tabs = st.tabs.tabs();
                    let c_idx = tabs.iter().position(|t| t.id == tab_id);
                    let a_idx = st
                        .tabs
                        .active_id()
                        .and_then(|aid| tabs.iter().position(|t| t.id == aid));
                    (c_idx, a_idx, tabs.len())
                };
                if closed_idx.is_none() {
                    return;
                }

                let next_active = {
                    let mut st = state.borrow_mut();
                    st.tabs.close_tab(tab_id);
                    if st.tabs.tabs().is_empty() {
                        let home = st.config.home_url.clone();
                        st.tabs.create_tab(home, false, false, true);
                    }
                    st.persist_session();
                    st.tabs
                        .active_tab()
                        .map(|t| (t.id, is_blank_or_internal(&t.url)))
                };
                let wg = wake_gen.get().wrapping_add(1);
                wake_gen.set(wg);
                {
                    let mut host = cef_host.borrow_mut();
                    host.close_tab(tab_id);
                    if let Some((next_id, false)) = next_active
                        && !host.has_browser(next_id)
                    {
                        // Evita criar e destruir vários renderers/superfícies GPU em sequência ao fechar abas rápido.
                        host.set_active_tab(next_id);
                        let st_w = state.clone();
                        let host_w = cef_host.clone();
                        let vp_w = viewport.clone();
                        let wg_ref = wake_gen.clone();
                        gtk::glib::timeout_add_local_once(Duration::from_millis(300), move || {
                            if wg_ref.get() == wg && st_w.borrow().tabs.active_id() == Some(next_id)
                            {
                                ensure_active_tab_browser(&st_w, &mut host_w.borrow_mut(), &vp_w);
                            }
                        });
                    } else {
                        ensure_active_tab_browser(&state, &mut host, &viewport);
                    }
                }

                let mut next_scroll = prev_scroll;
                if prev_len > 1
                    && let (Some(c_idx), Some(a_idx)) = (closed_idx, prev_active_idx)
                {
                    let next = bot_px.get() + row_stride;
                    bot_px.set(next);
                    bot_sp.set_size_request(-1, next);
                    bot_sp.set_visible(true);

                    // Se fechou uma aba acima da ativa enquanto estava rolado para baixo,
                    // compensa pelo scroll (nunca criando espaço vazio acima da 1ª aba/fixadas).
                    if c_idx < a_idx && prev_scroll > 0.0 {
                        next_scroll = (prev_scroll - row_stride as f64).max(0.0);
                    }

                    let my_gen = fgen.get().wrapping_add(1);
                    fgen.set(my_gen);
                    let bot_sp_r = bot_sp.clone();
                    let bot_px_r = bot_px.clone();
                    let fgen_r = fgen.clone();
                    gtk::glib::timeout_add_local_once(Duration::from_secs(2), move || {
                        if fgen_r.get() == my_gen {
                            bot_px_r.set(0);
                            bot_sp_r.set_size_request(-1, 0);
                            bot_sp_r.set_visible(false);
                        }
                    });
                }

                if next_scroll > 0.0 {
                    pending_scroll_restore.set(Some(next_scroll));
                }
                let ref_idle = rebuild_tabs_ref.clone();
                gtk::glib::idle_add_local_once(move || {
                    if let Some(f) = ref_idle.borrow().as_ref() {
                        f();
                    }
                });
            });
        })
    };

    // Reconstrói a lista vertical de abas (com favicons reais, animações e menu de contexto).
    let rebuild_tabs: Rc<dyn Fn()> = {
        let state = state.clone();
        let cef_host = cef_host.clone();
        let tabs_box = tabs_box.clone();
        let tabs_scroll = tabs_scroll.clone();
        let pending_scroll_restore = pending_scroll_restore.clone();
        let vp_rebuild = viewport.clone();
        let favicons = favicons.clone();
        let refresh_viewport_info = refresh_viewport_info.clone();
        let rebuild_tabs_ref = rebuild_tabs_ref.clone();
        let grab_url = grab_url_bar_focus.clone();
        let release_url = release_url_bar_focus.clone();
        let close_tab_fn = close_tab_with_freeze.clone();
        let known_tabs = known_tabs.clone();
        let bg_pulse_tabs = bg_pulse_tabs.clone();
        let closing_tabs = closing_tabs.clone();
        let tab_revealers = tab_revealers.clone();
        Rc::new(move || {
            // Se o menu de contexto de abas está aberto, não reconstrói: o popover
            // é parentado no botão da aba e destruir o anchor deixaria o menu órfão
            // com grab ativo (cliques "fantasma" selecionando itens do menu).
            if context_menu::is_tab_menu_open() {
                return;
            }
            // Preserva a posição de rolagem antes de esvaziar `tabs_box` (evita o GTK4
            // resetar `vadjustment` para 0 enquanto o novo tamanho ainda não foi medido).
            let target_scroll = pending_scroll_restore
                .take()
                .unwrap_or_else(|| tabs_scroll.vadjustment().value());
            let schedule_scroll_restore = |sw: &gtk::ScrolledWindow, val: f64| {
                if val <= 0.0 {
                    return;
                }
                let attempts = Rc::new(Cell::new(0u8));
                sw.add_tick_callback(move |s, _| {
                    let adj = s.vadjustment();
                    let max_val = (adj.upper() - adj.page_size()).max(0.0);
                    let n = attempts.get().saturating_add(1);
                    attempts.set(n);
                    if max_val > 0.0 {
                        adj.set_value(val.min(max_val));
                    }
                    if n >= 3 {
                        gtk::glib::ControlFlow::Break
                    } else {
                        gtk::glib::ControlFlow::Continue
                    }
                });
            };

            while let Some(c) = tabs_box.first_child() {
                tabs_box.remove(&c);
            }
            tab_revealers.borrow_mut().clear();

            let (tabs_snapshot, active_id, collapsed) = {
                let st = state.borrow();
                (
                    st.tabs.tabs().to_vec(),
                    st.tabs.active_id(),
                    st.sidebar_collapsed,
                )
            };

            // Descobre abas recém-criadas (sem animar as abas restauradas no primeiro boot).
            let newly_added: HashSet<TabId> = {
                let mut known = known_tabs.borrow_mut();
                match known.as_mut() {
                    None => {
                        *known = Some(tabs_snapshot.iter().map(|t| t.id).collect());
                        HashSet::new()
                    }
                    Some(set) => {
                        let mut added = HashSet::new();
                        for t in &tabs_snapshot {
                            if set.insert(t.id) {
                                added.insert(t.id);
                            }
                        }
                        set.retain(|id| tabs_snapshot.iter().any(|t| t.id == *id));
                        added
                    }
                }
            };

            let wrap_tab_animated = |tab_id: TabId, child: &gtk::Widget| -> gtk::Revealer {
                let is_closing = closing_tabs.borrow().contains(&tab_id);
                let is_entering = !is_closing && newly_added.contains(&tab_id);
                let is_bg_pulse = !is_closing && bg_pulse_tabs.borrow_mut().remove(&tab_id);

                let rev = gtk::Revealer::builder()
                    .transition_type(gtk::RevealerTransitionType::SlideDown)
                    .transition_duration(180)
                    .reveal_child(!is_entering && !is_closing)
                    .build();
                rev.add_css_class("klyro-tab-revealer");
                rev.set_hexpand(true);
                if is_closing {
                    child.add_css_class("klyro-tab-closing");
                }
                if is_entering {
                    child.add_css_class("klyro-tab-entering");
                    let rev_in = rev.clone();
                    let child_in = child.clone();
                    gtk::glib::idle_add_local_once(move || {
                        rev_in.set_reveal_child(true);
                        let c_rem = child_in.clone();
                        gtk::glib::timeout_add_local_once(Duration::from_millis(220), move || {
                            c_rem.remove_css_class("klyro-tab-entering");
                        });
                    });
                }
                if is_bg_pulse {
                    child.add_css_class("klyro-tab-bg-pulse");
                    let child_p = child.clone();
                    gtk::glib::timeout_add_local_once(Duration::from_millis(760), move || {
                        child_p.remove_css_class("klyro-tab-bg-pulse");
                    });
                }
                rev.set_child(Some(child));
                tab_revealers.borrow_mut().insert(tab_id, rev.clone());
                rev
            };

            let pinned: Vec<_> = tabs_snapshot.iter().filter(|t| t.pinned).collect();
            let normal: Vec<_> = tabs_snapshot.iter().filter(|t| !t.pinned).collect();

            let attach_tab_gestures = |widget: &gtk::Widget, tab_id: TabId| {
                let gesture = gtk::GestureClick::builder().button(3).build();
                let st_m = state.clone();
                let host_m = cef_host.clone();
                let vp_m = vp_rebuild.clone();
                let ref_m = rebuild_tabs_ref.clone();
                let fu_m = grab_url.clone();
                let w_m = widget.clone();
                gesture.connect_released(move |_, _, _, _| {
                    // Abre o menu no `released`: abrir no `pressed` chama
                    // `release_focus_to_gtk` (XSetInputFocus) no meio do processamento
                    // do clique, o que perturba a entrega de eventos de ponteiro e faz o
                    // menu "clicar duas vezes" e selecionar itens sozinho.
                    if let Some(rb) = ref_m.borrow().clone() {
                        context_menu::show_tab_context_menu(
                            &w_m,
                            tab_id,
                            st_m.clone(),
                            host_m.clone(),
                            vp_m.clone(),
                            rb,
                            fu_m.clone(),
                        );
                    }
                });
                widget.add_controller(gesture);

                // Clique do meio fecha a aba imediatamente (estilo Firefox/Chrome).
                let mid = gtk::GestureClick::builder().button(2).build();
                let cf = close_tab_fn.clone();
                mid.connect_released(move |_, _, _, _| {
                    cf(tab_id);
                });
                widget.add_controller(mid);
            };

            if collapsed {
                for tab in pinned.into_iter().chain(normal) {
                    let btn = gtk::Button::new();
                    btn.add_css_class("flat");
                    btn.add_css_class("klyro-rail-tab");
                    btn.set_hexpand(true);
                    btn.set_halign(gtk::Align::Fill);
                    let icon = build_tab_icon_widget(tab, &favicons, px(20, ui_scale));
                    btn.set_child(Some(&icon));
                    let mut tip = tab.display_title().to_string();
                    if tab.muted {
                        tip.push_str(" (Silenciada)");
                    }
                    if tab.hibernated {
                        tip.push_str(" (Hibernada)");
                    }
                    btn.set_tooltip_text(Some(&tip));
                    if active_id == Some(tab.id) {
                        btn.add_css_class("active");
                    }
                    if tab.hibernated {
                        btn.add_css_class("hibernated");
                    }
                    if tab.incognito {
                        btn.add_css_class("incognito");
                    }

                    let tab_id: TabId = tab.id;
                    let state_sel = state.clone();
                    let host_sel = cef_host.clone();
                    let vp_sel = vp_rebuild.clone();
                    let ref_sel = rebuild_tabs_ref.clone();
                    let release_sel = release_url.clone();
                    btn.connect_clicked(move |_| {
                        let url_opt = {
                            let mut st = state_sel.borrow_mut();
                            st.tabs.set_active(tab_id);
                            st.persist_session();
                            st.tabs.get(tab_id).map(|t| (t.url.clone(), t.incognito))
                        };
                        if let Some((url, incog)) = url_opt {
                            let xid = extract_xid(&vp_sel);
                            let mut host = host_sel.borrow_mut();
                            if is_blank_or_internal(&url) {
                                host.set_active_tab(tab_id);
                                host.release_focus_to_gtk(xid);
                            } else {
                                release_sel();
                                host.ensure_browser(tab_id, &url, incog, xid);
                                host.set_active_tab(tab_id);
                                host.focus_browser(tab_id);
                            }
                        }
                        if let Some(f) = ref_sel.borrow().as_ref() {
                            f();
                        }
                    });
                    attach_tab_gestures(btn.upcast_ref(), tab_id);

                    let overlay = gtk::Overlay::new();
                    overlay.add_css_class("klyro-rail-tab-wrap");
                    overlay.set_hexpand(true);
                    overlay.set_halign(gtk::Align::Fill);
                    overlay.set_child(Some(&btn));

                    // Botão de fechar no canto superior esquerdo (revelado via CSS :hover para não
                    // cancelar o clique nem sumir ao fechar várias abas em sequência).
                    let close_btn = gtk::Button::from_icon_name("window-close-symbolic");
                    close_btn.add_css_class("klyro-tab-overlay-btn");
                    close_btn.add_css_class("close");
                    close_btn.set_can_focus(false);
                    close_btn.set_halign(gtk::Align::Start);
                    close_btn.set_valign(gtk::Align::Start);
                    close_btn.set_tooltip_text(Some("Fechar aba (Ctrl+W ou clique do meio)"));
                    {
                        let cf = close_tab_fn.clone();
                        close_btn.connect_clicked(move |_| {
                            cf(tab_id);
                        });
                    }
                    overlay.add_overlay(&close_btn);

                    // Badge numérico de notificações não lidas no canto superior direito (ex.: WhatsApp Web)
                    if let Some(unread) = tab.unread_count() {
                        let badge_text = if unread > 99 {
                            "99+".to_string()
                        } else {
                            unread.to_string()
                        };
                        let badge = gtk::Label::new(Some(&badge_text));
                        badge.add_css_class("klyro-unread-badge");
                        badge.set_can_target(false);
                        badge.set_halign(gtk::Align::End);
                        badge.set_valign(gtk::Align::Start);
                        badge.set_margin_end(2);
                        badge.set_margin_top(2);
                        overlay.add_overlay(&badge);
                    }

                    // Botão de silenciar/reativar no canto inferior direito quando há áudio ou está mutada
                    if tab.is_audible || tab.muted {
                        let audio_icon = if tab.muted {
                            "audio-volume-muted-symbolic"
                        } else {
                            "audio-volume-high-symbolic"
                        };
                        let audio_btn = gtk::Button::from_icon_name(audio_icon);
                        audio_btn.add_css_class("klyro-tab-overlay-btn");
                        audio_btn.add_css_class("audio");
                        if tab.muted {
                            audio_btn.add_css_class("muted");
                        }
                        audio_btn.set_halign(gtk::Align::End);
                        audio_btn.set_valign(gtk::Align::End);
                        audio_btn.set_margin_end(2);
                        audio_btn.set_margin_bottom(2);
                        audio_btn.set_tooltip_text(Some(if tab.muted {
                            "Reativar som da aba"
                        } else {
                            "Silenciar aba"
                        }));
                        let state_au = state.clone();
                        let host_au = cef_host.clone();
                        let ref_au = rebuild_tabs_ref.clone();
                        audio_btn.connect_clicked(move |_| {
                            if let Some(muted) = state_au.borrow_mut().tabs.toggle_mute(tab_id) {
                                host_au.borrow().set_audio_muted(tab_id, muted);
                            }
                            if let Some(f) = ref_au.borrow().as_ref() {
                                f();
                            }
                        });
                        overlay.add_overlay(&audio_btn);
                    }

                    let wrapped = wrap_tab_animated(tab_id, overlay.upcast_ref());
                    tabs_box.append(&wrapped);
                }
                schedule_scroll_restore(&tabs_scroll, target_scroll);
                refresh_viewport_info();
                return;
            }

            let append_section = |label: &str, items: Vec<&TabEntry>| {
                if items.is_empty() {
                    return;
                }
                let lbl = gtk::Label::new(Some(label));
                lbl.add_css_class("klyro-section-label");
                lbl.set_xalign(0.0);
                tabs_box.append(&lbl);

                for tab in items {
                    let row = gtk::Box::new(gtk::Orientation::Horizontal, 4);
                    row.add_css_class("klyro-tab-row");
                    if active_id == Some(tab.id) {
                        row.add_css_class("active");
                    }
                    if tab.hibernated {
                        row.add_css_class("hibernated");
                    }
                    if tab.incognito {
                        row.add_css_class("incognito");
                    }

                    let select_btn = gtk::Button::new();
                    select_btn.add_css_class("flat");
                    select_btn.set_hexpand(true);
                    let inner = gtk::Box::new(gtk::Orientation::Horizontal, 6);

                    let icon = build_tab_icon_widget(tab, &favicons, px(16, ui_scale));
                    inner.append(&icon);

                    let title_lbl = gtk::Label::new(Some(tab.display_title()));
                    title_lbl.add_css_class("klyro-tab-title");
                    title_lbl.set_ellipsize(gtk::pango::EllipsizeMode::End);
                    title_lbl.set_xalign(0.0);
                    title_lbl.set_hexpand(true);
                    inner.append(&title_lbl);

                    if let Some(unread) = tab.unread_count() {
                        let badge_text = if unread > 99 {
                            "99+".to_string()
                        } else {
                            unread.to_string()
                        };
                        let badge = gtk::Label::new(Some(&badge_text));
                        badge.add_css_class("klyro-unread-badge");
                        badge.add_css_class("expanded");
                        badge.set_valign(gtk::Align::Center);
                        inner.append(&badge);
                    }

                    select_btn.set_child(Some(&inner));

                    let tab_id: TabId = tab.id;
                    let state_sel = state.clone();
                    let host_sel = cef_host.clone();
                    let vp_sel = vp_rebuild.clone();
                    let ref_sel = rebuild_tabs_ref.clone();
                    let release_sel = release_url.clone();
                    select_btn.connect_clicked(move |_| {
                        let url_opt = {
                            let mut st = state_sel.borrow_mut();
                            st.tabs.set_active(tab_id);
                            st.persist_session();
                            st.tabs.get(tab_id).map(|t| (t.url.clone(), t.incognito))
                        };
                        if let Some((url, incog)) = url_opt {
                            let xid = extract_xid(&vp_sel);
                            let mut host = host_sel.borrow_mut();
                            if is_blank_or_internal(&url) {
                                host.set_active_tab(tab_id);
                                host.release_focus_to_gtk(xid);
                            } else {
                                release_sel();
                                host.ensure_browser(tab_id, &url, incog, xid);
                                host.set_active_tab(tab_id);
                                host.focus_browser(tab_id);
                            }
                        }
                        if let Some(f) = ref_sel.borrow().as_ref() {
                            f();
                        }
                    });
                    attach_tab_gestures(select_btn.upcast_ref(), tab_id);

                    row.append(&select_btn);

                    if tab.is_audible || tab.muted {
                        let audio_icon = if tab.muted {
                            "audio-volume-muted-symbolic"
                        } else {
                            "audio-volume-high-symbolic"
                        };
                        let audio_btn = gtk::Button::from_icon_name(audio_icon);
                        audio_btn.add_css_class("flat");
                        audio_btn.add_css_class("klyro-tab-audio-btn");
                        if tab.muted {
                            audio_btn.add_css_class("muted");
                        }
                        audio_btn.set_tooltip_text(Some(if tab.muted {
                            "Reativar som da aba"
                        } else {
                            "Silenciar aba"
                        }));
                        let state_au = state.clone();
                        let host_au = cef_host.clone();
                        let ref_au = rebuild_tabs_ref.clone();
                        audio_btn.connect_clicked(move |_| {
                            if let Some(muted) = state_au.borrow_mut().tabs.toggle_mute(tab_id) {
                                host_au.borrow().set_audio_muted(tab_id, muted);
                            }
                            if let Some(f) = ref_au.borrow().as_ref() {
                                f();
                            }
                        });
                        row.append(&audio_btn);
                    }

                    let close_btn = gtk::Button::from_icon_name("window-close-symbolic");
                    close_btn.add_css_class("flat");
                    close_btn.add_css_class("klyro-tab-close-btn");
                    close_btn.set_tooltip_text(Some("Fechar aba (Ctrl+W)"));
                    let cf = close_tab_fn.clone();
                    close_btn.connect_clicked(move |_| {
                        cf(tab_id);
                    });

                    row.append(&close_btn);
                    let wrapped = wrap_tab_animated(tab_id, row.upcast_ref());
                    tabs_box.append(&wrapped);
                }
            };

            append_section("FIXADAS", pinned);
            append_section("ABAS", normal);
            schedule_scroll_restore(&tabs_scroll, target_scroll);
            refresh_viewport_info();
        })
    };
    *rebuild_tabs_ref.borrow_mut() = Some(rebuild_tabs.clone());

    let toggle_sidebar: Rc<dyn Fn()> = {
        let state = state.clone();
        let apply_sidebar_mode = apply_sidebar_mode.clone();
        let rebuild_tabs = rebuild_tabs.clone();
        let sync_bounds = sync_viewport_bounds.clone();
        Rc::new(move || {
            let collapsed = {
                let mut st = state.borrow_mut();
                st.sidebar_collapsed = !st.sidebar_collapsed;
                st.config.sidebar_collapsed = st.sidebar_collapsed;
                st.persist_config();
                st.sidebar_collapsed
            };
            apply_sidebar_mode(collapsed);
            rebuild_tabs();
            let sb = sync_bounds.clone();
            gtk::glib::idle_add_local_once(move || sb());
        })
    };

    let open_internal_tab: Rc<dyn Fn(&str)> = {
        let state = state.clone();
        let cef_host = cef_host.clone();
        let viewport = viewport.clone();
        let rebuild_tabs = rebuild_tabs.clone();
        let reset_freeze = reset_tab_freeze.clone();
        let settings_refresh = settings_tab_view.refresh_all.clone();
        let settings_stack = settings_tab_view.stack.clone();
        let sync_flag = syncing_internal_subtab.clone();
        Rc::new(move |subtab: &str| {
            reset_freeze();
            let (url, title) = internal_meta_for_subtab(subtab);
            let id = {
                let mut st = state.borrow_mut();
                if let Some(existing_id) = st
                    .tabs
                    .tabs()
                    .iter()
                    .find(|t| is_internal_url(&t.url))
                    .map(|t| t.id)
                {
                    st.tabs.set_active(existing_id);
                    if let Some(tab) = st.tabs.get_mut(existing_id) {
                        tab.url = url.to_string();
                        tab.title = title.to_string();
                    }
                    st.persist_session();
                    existing_id
                } else {
                    let id = st.tabs.create_tab(url.to_string(), false, false, true);
                    if let Some(tab) = st.tabs.get_mut(id) {
                        tab.title = title.to_string();
                    }
                    st.persist_session();
                    id
                }
            };
            let xid = extract_xid(&viewport);
            {
                let mut host = cef_host.borrow_mut();
                host.set_active_tab(id);
                host.release_focus_to_gtk(xid);
            }
            sync_flag.set(true);
            settings_stack.set_visible_child_name(subtab);
            sync_flag.set(false);
            settings_refresh();
            rebuild_tabs();
        })
    };

    let navigate_active: Rc<dyn Fn(String)> = {
        let state = state.clone();
        let cef_host = cef_host.clone();
        let viewport = viewport.clone();
        let rebuild_tabs = rebuild_tabs.clone();
        let ac_popover = ac_popover.clone();
        let release_url = release_url_bar_focus.clone();
        let settings_refresh = settings_tab_view.refresh_all.clone();
        Rc::new(move |raw: String| {
            release_url();
            ac_popover.popdown();
            let (tab_id, resolved, incognito) = {
                let mut st = state.borrow_mut();
                let resolved = resolve_input(&raw, st.config.search_engine);
                if klyro_core::is_external_protocol_url(&resolved) {
                    drop(st);
                    cef_host.borrow_mut().navigate(0, &resolved);
                    return;
                }
                let internal = is_internal_url(&resolved);
                let id = match st.tabs.active_id() {
                    Some(id) => id,
                    None => st.tabs.create_tab(resolved.clone(), false, false, true),
                };
                let incog = if let Some(tab) = st.tabs.get_mut(id) {
                    tab.url = resolved.clone();
                    tab.title = if internal {
                        internal_meta_for_subtab(settings_subtab_for_url(&resolved))
                            .1
                            .to_string()
                    } else {
                        extract_host(&resolved).unwrap_or_else(|| resolved.clone())
                    };
                    tab.hibernated = false;
                    tab.favicon_url = None;
                    tab.incognito
                } else {
                    false
                };
                if !incog && !internal {
                    let _ = st.storage.record_visit(&resolved, "");
                }
                st.persist_session();
                (id, resolved, incog)
            };
            let xid = extract_xid(&viewport);
            let mut host = cef_host.borrow_mut();
            if is_blank_or_internal(&resolved) {
                host.set_active_tab(tab_id);
                host.release_focus_to_gtk(xid);
                drop(host);
                if is_internal_url(&resolved) {
                    settings_refresh();
                }
            } else {
                host.ensure_browser(tab_id, &resolved, incognito, xid);
                host.set_active_tab(tab_id);
                host.navigate(tab_id, &resolved);
                host.focus_browser(tab_id);
                drop(host);
            }
            rebuild_tabs();
        })
    };
    *navigate_active_ref.borrow_mut() = Some(navigate_active.clone());

    // ==================== Preenchimento Automático (Autocomplete) ====================
    let update_autocomplete: Rc<dyn Fn(&str)> = {
        let state = state.clone();
        let ac_list = ac_list.clone();
        let ac_popover = ac_popover.clone();
        let ac_items = ac_items.clone();
        let ac_selected = ac_selected.clone();
        let ac_pending_icons = ac_pending_icons.clone();
        let favicons = favicons.clone();
        let nav = navigate_active.clone();
        let url_entry = url_entry.clone();
        let url_box = url_box.clone();
        let url_focused = url_focused.clone();
        let suppress_ac = suppress_ac.clone();
        Rc::new(move |raw_query: &str| {
            while let Some(c) = ac_list.first_child() {
                ac_list.remove(&c);
            }
            ac_pending_icons.borrow_mut().clear();
            let q = raw_query.trim();
            if q.chars().count() < 3 {
                ac_items.borrow_mut().clear();
                ac_selected.set(None);
                ac_popover.popdown();
                return;
            }
            let mut suggestions = state.borrow().storage.suggest_urls(q, 7);
            if !q.is_empty() && !q.contains("://") {
                let search_url = resolve_input(q, state.borrow().config.search_engine);
                if !suggestions.iter().any(|s| s.url == search_url) {
                    suggestions.push(UrlSuggestion {
                        url: q.to_string(),
                        title: format!(
                            "Pesquisar \"{q}\" no {}",
                            state.borrow().config.search_engine.label()
                        ),
                        is_bookmark: false,
                    });
                }
            }

            let is_focused = url_focused.get() || entry_has_focus(&url_entry);
            if suggestions.is_empty() || !is_focused {
                ac_items.borrow_mut().clear();
                ac_selected.set(None);
                ac_popover.popdown();
                return;
            }

            let target_w = url_box
                .width()
                .max(px(460, ui_scale))
                .min(px(760, ui_scale));
            ac_list.set_size_request(target_w, -1);

            *ac_items.borrow_mut() = suggestions.clone();
            ac_selected.set(None);

            for (idx, item) in suggestions.iter().enumerate() {
                let btn = gtk::Button::new();
                btn.add_css_class("flat");
                btn.add_css_class("klyro-suggest-row");
                btn.set_can_focus(false);
                let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
                let icon_px = px(16, ui_scale);
                let is_http = item.url.starts_with("http://") || item.url.starts_with("https://");
                let icon = if is_http {
                    if let Some(tex) = favicons.borrow_mut().get_or_fetch(&item.url, None) {
                        let img = gtk::Image::from_paintable(Some(&tex));
                        img.set_pixel_size(icon_px);
                        img.add_css_class("klyro-favicon");
                        img
                    } else {
                        let fallback = if item.is_bookmark {
                            "starred-symbolic"
                        } else {
                            "globe-symbolic"
                        };
                        let img = gtk::Image::from_icon_name(fallback);
                        img.set_pixel_size(icon_px);
                        img.add_css_class("dim-label");
                        ac_pending_icons
                            .borrow_mut()
                            .push((item.url.clone(), img.clone()));
                        img
                    }
                } else {
                    let img = gtk::Image::from_icon_name("preferences-system-search-symbolic");
                    img.set_pixel_size(icon_px);
                    img.add_css_class("dim-label");
                    img
                };

                let texts = gtk::Box::new(gtk::Orientation::Vertical, 1);
                texts.set_hexpand(true);
                texts.set_overflow(gtk::Overflow::Hidden);
                let title_text = if item.title.is_empty() {
                    &item.url
                } else {
                    &item.title
                };
                let t_lbl = gtk::Label::new(Some(title_text));
                t_lbl.add_css_class("klyro-suggest-title");
                t_lbl.set_xalign(0.0);
                t_lbl.set_max_width_chars(64);
                t_lbl.set_ellipsize(gtk::pango::EllipsizeMode::End);

                let u_lbl = gtk::Label::new(Some(&item.url));
                u_lbl.add_css_class("klyro-suggest-url");
                u_lbl.set_xalign(0.0);
                u_lbl.set_max_width_chars(76);
                u_lbl.set_ellipsize(gtk::pango::EllipsizeMode::End);

                texts.append(&t_lbl);
                texts.append(&u_lbl);
                row.append(&icon);
                row.append(&texts);
                btn.set_child(Some(&row));

                let target = item.url.clone();
                let nav_cb = nav.clone();
                let ue = url_entry.clone();
                let sup = suppress_ac.clone();
                let pop = ac_popover.clone();
                btn.connect_clicked(move |_| {
                    sup.set(true);
                    ue.set_text(&target);
                    sup.set(false);
                    pop.popdown();
                    nav_cb(target.clone());
                });
                let _ = idx;
                ac_list.append(&btn);
            }

            if !ac_popover.is_visible() {
                ac_popover.popup();
            }
        })
    };

    let highlight_ac_row = {
        let ac_list = ac_list.clone();
        Rc::new(move |sel: Option<usize>| {
            let mut idx = 0usize;
            let mut child = ac_list.first_child();
            while let Some(w) = child {
                if sel == Some(idx) {
                    w.add_css_class("selected");
                } else {
                    w.remove_css_class("selected");
                }
                child = w.next_sibling();
                idx += 1;
            }
        })
    };

    {
        let update_ac = update_autocomplete.clone();
        let sup = suppress_ac.clone();
        url_entry.connect_changed(move |e| {
            if !sup.get() {
                update_ac(&e.text());
            }
        });
    }
    {
        let ac_items = ac_items.clone();
        let ac_selected = ac_selected.clone();
        let ac_popover = ac_popover.clone();
        let highlight = highlight_ac_row.clone();
        let sup = suppress_ac.clone();
        let url_key = gtk::EventControllerKey::new();
        url_key.set_propagation_phase(gtk::PropagationPhase::Capture);
        let ue_clone = url_entry.clone();
        url_key.connect_key_pressed(move |_, key, _, _| match key {
            gtk::gdk::Key::Escape => {
                ac_popover.popdown();
                ac_selected.set(None);
                gtk::glib::Propagation::Stop
            }
            gtk::gdk::Key::Down => {
                let len = ac_items.borrow().len();
                if len == 0 || !ac_popover.is_visible() {
                    return gtk::glib::Propagation::Proceed;
                }
                let next = match ac_selected.get() {
                    Some(i) if i + 1 < len => i + 1,
                    _ => 0,
                };
                ac_selected.set(Some(next));
                highlight(Some(next));
                if let Some(item) = ac_items.borrow().get(next) {
                    sup.set(true);
                    ue_clone.set_text(&item.url);
                    ue_clone.set_position(-1);
                    sup.set(false);
                }
                gtk::glib::Propagation::Stop
            }
            gtk::gdk::Key::Up => {
                let len = ac_items.borrow().len();
                if len == 0 || !ac_popover.is_visible() {
                    return gtk::glib::Propagation::Proceed;
                }
                let prev = match ac_selected.get() {
                    Some(i) if i > 0 => i - 1,
                    _ => len - 1,
                };
                ac_selected.set(Some(prev));
                highlight(Some(prev));
                if let Some(item) = ac_items.borrow().get(prev) {
                    sup.set(true);
                    ue_clone.set_text(&item.url);
                    ue_clone.set_position(-1);
                    sup.set(false);
                }
                gtk::glib::Propagation::Stop
            }
            _ => gtk::glib::Propagation::Proceed,
        });
        url_entry.add_controller(url_key);
    }

    // Foco X11 + autocomplete ao clicar / focar na barra de endereço
    {
        let gf = grab_url_bar_focus.clone();
        let click = gtk::GestureClick::new();
        click.set_propagation_phase(gtk::PropagationPhase::Capture);
        click.connect_pressed(move |_, n_press, _, _| {
            gf(n_press == 1);
        });
        url_entry.add_controller(click);
    }
    {
        let cef_host = cef_host.clone();
        let viewport = viewport.clone();
        let ac_popover = ac_popover.clone();
        let uf_enter = url_focused.clone();
        let uf_leave = url_focused.clone();
        let focus_ctrl = gtk::EventControllerFocus::new();
        focus_ctrl.connect_enter(move |_| {
            uf_enter.set(true);
            let gtk_xid = extract_xid(&viewport);
            cef_host.borrow().release_focus_to_gtk(gtk_xid);
        });
        focus_ctrl.connect_leave(move |_| {
            uf_leave.set(false);
            let pop = ac_popover.clone();
            let uf_check = uf_leave.clone();
            gtk::glib::timeout_add_local_once(Duration::from_millis(180), move || {
                if !uf_check.get() {
                    pop.popdown();
                }
            });
        });
        url_entry.add_controller(focus_ctrl);
    }

    // Nova aba reutilizável
    let create_new_tab: Rc<dyn Fn(bool)> = {
        let state = state.clone();
        let cef_host = cef_host.clone();
        let viewport = viewport.clone();
        let rebuild_tabs = rebuild_tabs.clone();
        let url_entry = url_entry.clone();
        let suppress_ac = suppress_ac.clone();
        let reset_freeze = reset_tab_freeze.clone();
        Rc::new(move |incognito: bool| {
            reset_freeze();
            let (id, url) = {
                let mut st = state.borrow_mut();
                let url = if incognito {
                    "about:blank".to_string()
                } else {
                    st.config.home_url.clone()
                };
                let id = st.tabs.create_tab(url.clone(), false, incognito, true);
                if !incognito {
                    st.persist_session();
                }
                (id, url)
            };
            let xid = extract_xid(&viewport);
            let is_blank = url.is_empty() || url == "about:blank";
            {
                let mut host = cef_host.borrow_mut();
                if !is_blank {
                    host.ensure_browser(id, &url, incognito, xid);
                }
                host.set_active_tab(id);
                host.release_focus_to_gtk(xid);
            }
            rebuild_tabs();
            suppress_ac.set(true);
            url_entry.set_text(if is_blank { "" } else { url.as_str() });
            url_entry.grab_focus();
            url_entry.select_region(0, -1);
            suppress_ac.set(false);
            if !is_blank {
                let host_later = cef_host.clone();
                let vp_later = viewport.clone();
                let ue_later = url_entry.clone();
                gtk::glib::timeout_add_local_once(Duration::from_millis(120), move || {
                    host_later
                        .borrow()
                        .release_focus_to_gtk(extract_xid(&vp_later));
                    ue_later.grab_focus();
                    ue_later.select_region(0, -1);
                });
            }
        })
    };

    // Conexões
    {
        let ts = toggle_sidebar.clone();
        toggle_sidebar_btn.connect_clicked(move |_| ts());
    }
    {
        let nav = navigate_active.clone();
        let ac_popover = ac_popover.clone();
        url_entry.connect_activate(move |e| {
            ac_popover.popdown();
            nav(e.text().to_string());
        });
    }
    {
        let state = state.clone();
        let host = cef_host.clone();
        back_btn.connect_clicked(move |_| {
            if let Some(id) = state.borrow().tabs.active_id() {
                host.borrow().go_back(id);
            }
        });
    }
    {
        let state = state.clone();
        let host = cef_host.clone();
        fwd_btn.connect_clicked(move |_| {
            if let Some(id) = state.borrow().tabs.active_id() {
                host.borrow().go_forward(id);
            }
        });
    }
    {
        let state = state.clone();
        let host = cef_host.clone();
        reload_btn.connect_clicked(move |_| {
            if let Some(id) = state.borrow().tabs.active_id() {
                host.borrow().reload(id);
            }
        });
    }
    {
        let state = state.clone();
        let host = cef_host.clone();
        let zoom_btn_c = zoom_btn.clone();
        zoom_btn.connect_clicked(move |_| {
            if let Some(id) = state.borrow().tabs.active_id()
                && let Some(p) = host.borrow().zoom_reset(id)
            {
                zoom_btn_c.set_label(&format!("{p}%"));
                zoom_btn_c.set_visible(p != 100);
            }
        });
    }
    // Controle de velocidade de vídeo HTML5 (0.1× a 6.0×) na barra de título
    let update_speed_ui: Rc<dyn Fn(TabId, f64)> = {
        let cef_host = cef_host.clone();
        let tab_video_speeds = tab_video_speeds.clone();
        let speed_btn = speed_btn.clone();
        let state = state.clone();
        Rc::new(move |tab_id: TabId, rate: f64| {
            let applied = cef_host.borrow().set_video_speed(tab_id, rate);
            if (applied - 1.0).abs() <= 0.001 {
                tab_video_speeds.borrow_mut().remove(&tab_id);
            } else {
                tab_video_speeds.borrow_mut().insert(tab_id, applied);
            }
            if state.borrow().tabs.active_id() == Some(tab_id) {
                if (applied - 1.0).abs() <= 0.001 {
                    speed_btn.remove_css_class("klyro-status-pill");
                    speed_btn.add_css_class("klyro-nav-btn");
                    speed_btn.set_icon_name("media-seek-forward-symbolic");
                    speed_btn.set_tooltip_text(Some("Velocidade do vídeo (0.1× a 6.0×) — Ctrl+[ / Ctrl+]"));
                } else {
                    speed_btn.remove_css_class("klyro-nav-btn");
                    speed_btn.add_css_class("klyro-status-pill");
                    speed_btn.set_label(&format_video_speed(applied));
                    speed_btn.set_tooltip_text(Some(&format!(
                        "Velocidade do vídeo: {} — clique para ajustar (Ctrl+[ / Ctrl+])",
                        format_video_speed(applied)
                    )));
                }
            }
        })
    };
    {
        let state = state.clone();
        let host = cef_host.clone();
        let viewport = viewport.clone();
        let tab_speeds = tab_video_speeds.clone();
        let apply_speed = update_speed_ui.clone();
        speed_btn.connect_clicked(move |btn| {
            host.borrow().release_focus_to_gtk(extract_xid(&viewport));
            let Some(tab_id) = state.borrow().tabs.active_id() else {
                return;
            };
            let current = tab_speeds.borrow().get(&tab_id).copied().unwrap_or(1.0);

            let popover = gtk::Popover::new();
            popover.add_css_class("klyro-shield-popover");
            popover.set_parent(btn);
            popover.set_autohide(true);

            let box_root = gtk::Box::new(gtk::Orientation::Vertical, 10);
            box_root.set_margin_top(12);
            box_root.set_margin_bottom(12);
            box_root.set_margin_start(14);
            box_root.set_margin_end(14);
            box_root.set_size_request(300, -1);

            let top_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            let title_lbl = gtk::Label::new(Some("Velocidade do vídeo"));
            title_lbl.add_css_class("heading");
            title_lbl.set_xalign(0.0);
            title_lbl.set_hexpand(true);
            let val_lbl = gtk::Label::new(Some(&format_video_speed(current)));
            val_lbl.add_css_class("klyro-status-pill");
            top_row.append(&title_lbl);
            top_row.append(&val_lbl);
            box_root.append(&top_row);

            let scale = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.1, 6.0, 0.05);
            scale.set_draw_value(false);
            scale.set_hexpand(true);
            scale.set_value(current);
            box_root.append(&scale);

            let presets_row = gtk::Box::new(gtk::Orientation::Horizontal, 4);
            presets_row.set_homogeneous(true);
            let presets: &[(f64, &str)] = &[
                (0.25, "0.25×"),
                (0.5, "0.5×"),
                (1.0, "1×"),
                (1.5, "1.5×"),
                (2.0, "2×"),
                (3.0, "3×"),
                (6.0, "6×"),
            ];
            let mut preset_btns: Vec<(f64, gtk::Button)> = Vec::new();
            for &(val, lbl) in presets {
                let pb = gtk::Button::with_label(lbl);
                pb.add_css_class("flat");
                if (current - val).abs() < 0.05 {
                    pb.add_css_class("suggested-action");
                }
                presets_row.append(&pb);
                preset_btns.push((val, pb));
            }
            box_root.append(&presets_row);

            let hint = gtk::Label::new(Some("Atalhos: Ctrl+[ (-0.1×) · Ctrl+] (+0.1×) · preserva o tom"));
            hint.add_css_class("dim-label");
            hint.set_xalign(0.0);
            box_root.append(&hint);

            let syncing = Rc::new(Cell::new(false));
            let val_lbl_s = val_lbl.clone();
            let apply_s = apply_speed.clone();
            let syncing_s = syncing.clone();
            let pbtns_s = preset_btns.clone();
            scale.connect_value_changed(move |sc| {
                if syncing_s.get() {
                    return;
                }
                let v = (sc.value().clamp(0.1, 6.0) * 100.0).round() / 100.0;
                val_lbl_s.set_text(&format_video_speed(v));
                for (pv, pb) in &pbtns_s {
                    if (v - pv).abs() < 0.02 {
                        pb.add_css_class("suggested-action");
                    } else {
                        pb.remove_css_class("suggested-action");
                    }
                }
                apply_s(tab_id, v);
            });

            for (val, pb) in preset_btns.clone() {
                let sc_p = scale.clone();
                let vl_p = val_lbl.clone();
                let ap_p = apply_speed.clone();
                let sy_p = syncing.clone();
                let all_p = preset_btns.clone();
                pb.connect_clicked(move |_| {
                    sy_p.set(true);
                    sc_p.set_value(val);
                    sy_p.set(false);
                    vl_p.set_text(&format_video_speed(val));
                    for (pv, b) in &all_p {
                        if (val - pv).abs() < 0.02 {
                            b.add_css_class("suggested-action");
                        } else {
                            b.remove_css_class("suggested-action");
                        }
                    }
                    ap_p(tab_id, val);
                });
            }

            popover.set_child(Some(&box_root));
            popover.connect_closed(|p| {
                p.unparent();
            });
            popover.popup();
        });
    }
    {
        let state = state.clone();
        let host = cef_host.clone();
        devtools_btn.connect_clicked(move |_| {
            if let Some(id) = state.borrow().tabs.active_id() {
                host.borrow().open_devtools(id);
            }
        });
    }
    {
        let state = state.clone();
        let host = cef_host.clone();
        let viewport = viewport.clone();
        let refresh = refresh_viewport_info.clone();
        shield_btn.connect_clicked(move |btn| {
            host.borrow().release_focus_to_gtk(extract_xid(&viewport));

            let (tab_id, url, blocked_count, global_enabled, host_allowed, shorts_enabled) = {
                let st = state.borrow();
                let Some(tab) = st.tabs.active_tab() else {
                    return;
                };
                let h_allowed = extract_host(&tab.url)
                    .map(|h| st.adblock.is_host_allowed(&h))
                    .unwrap_or(false);
                (
                    tab.id,
                    tab.url.clone(),
                    tab.blocked_count,
                    st.adblock.is_enabled(),
                    h_allowed,
                    st.config.block_youtube_shorts,
                )
            };

            let host_name = extract_host(&url);
            let is_internal = is_internal_url(&url);
            let is_blank = url.is_empty() || url == "about:blank";
            let is_https = url.starts_with("https://");
            let is_youtube = host_name
                .as_deref()
                .map(|h| {
                    let hl = h.to_ascii_lowercase();
                    hl == "youtube.com"
                        || hl.ends_with(".youtube.com")
                        || hl == "youtu.be"
                        || hl.ends_with(".youtu.be")
                })
                .unwrap_or(false);

            let popover = gtk::Popover::builder()
                .has_arrow(true)
                .autohide(true)
                .position(gtk::PositionType::Bottom)
                .build();
            popover.add_css_class("klyro-shield-popover");
            popover.set_parent(btn);
            let pop_weak = popover.downgrade();
            popover.connect_closed(move |_| {
                if let Some(p) = pop_weak.upgrade() {
                    p.unparent();
                }
            });

            let box_root = gtk::Box::new(gtk::Orientation::Vertical, 10);
            box_root.set_margin_top(12);
            box_root.set_margin_bottom(12);
            box_root.set_margin_start(14);
            box_root.set_margin_end(14);
            box_root.set_width_request(px(290, ui_scale));

            // Cabeçalho de segurança da conexão
            let conn_row = gtk::Box::new(gtk::Orientation::Horizontal, 10);
            let conn_icon_name = if is_internal {
                "configure-symbolic"
            } else if is_blank {
                "security-medium-symbolic"
            } else if is_https {
                "channel-secure-symbolic"
            } else {
                "channel-insecure-symbolic"
            };
            let conn_icon = gtk::Image::from_icon_name(conn_icon_name);
            conn_icon.set_pixel_size(px(20, ui_scale));
            conn_icon.add_css_class(if is_blank || is_internal {
                "dim-label"
            } else if is_https {
                "klyro-conn-secure"
            } else {
                "klyro-conn-insecure"
            });
            let conn_texts = gtk::Box::new(gtk::Orientation::Vertical, 2);
            let conn_title = gtk::Label::new(Some(if is_internal {
                "Página interna do Klyro"
            } else if is_blank {
                "Página local (Nova aba)"
            } else if is_https {
                "Conexão segura (HTTPS)"
            } else {
                "Conexão não segura (HTTP)"
            }));
            conn_title.set_xalign(0.0);
            conn_title.add_css_class("heading");
            let conn_sub = gtk::Label::new(Some(if is_internal {
                url.as_str()
            } else {
                host_name.as_deref().unwrap_or("about:blank")
            }));
            conn_sub.set_xalign(0.0);
            conn_sub.set_ellipsize(gtk::pango::EllipsizeMode::End);
            conn_sub.add_css_class("dim-label");
            conn_texts.append(&conn_title);
            conn_texts.append(&conn_sub);
            conn_row.append(&conn_icon);
            conn_row.append(&conn_texts);
            box_root.append(&conn_row);

            box_root.append(&gtk::Separator::new(gtk::Orientation::Horizontal));

            // Switch do Adblock para este site
            let ad_row = gtk::Box::new(gtk::Orientation::Horizontal, 10);
            let ad_texts = gtk::Box::new(gtk::Orientation::Vertical, 2);
            ad_texts.set_hexpand(true);
            let ad_title = gtk::Label::new(Some("Proteção contra anúncios"));
            ad_title.set_xalign(0.0);
            let ad_sub_text = if !global_enabled {
                "Desativado globalmente em Configurações".to_string()
            } else if host_name.is_none() {
                "Ativo globalmente (sem site carregado)".to_string()
            } else if host_allowed {
                "Pausado neste site".to_string()
            } else {
                format!("{blocked_count} bloqueado(s) nesta aba")
            };
            let ad_sub = gtk::Label::new(Some(&ad_sub_text));
            ad_sub.set_xalign(0.0);
            ad_sub.add_css_class("dim-label");
            ad_texts.append(&ad_title);
            ad_texts.append(&ad_sub);
            let ad_switch = gtk::Switch::new();
            ad_switch.set_valign(gtk::Align::Center);
            ad_switch.set_active(global_enabled && !host_allowed);
            ad_switch.set_sensitive(global_enabled && host_name.is_some());
            ad_row.append(&ad_texts);
            ad_row.append(&ad_switch);
            box_root.append(&ad_row);

            // Botão para recarregar após alterar a proteção do site
            let reload_hint_btn = gtk::Button::with_label("Recarregar página");
            reload_hint_btn.set_visible(!is_blank && !is_internal);
            {
                let h_rel = host.clone();
                let pop_rel = popover.downgrade();
                reload_hint_btn.connect_clicked(move |_| {
                    h_rel.borrow().reload(tab_id);
                    if let Some(p) = pop_rel.upgrade() {
                        p.popdown();
                    }
                });
            }

            if let Some(h_name) = host_name.clone() {
                let st_sw = state.clone();
                let ref_sw = refresh.clone();
                let ad_sub_c = ad_sub.clone();
                let rel_btn_c = reload_hint_btn.clone();
                ad_switch.connect_state_set(move |_, active| {
                    let mut st = st_sw.borrow_mut();
                    let currently_allowed = st.adblock.is_host_allowed(&h_name);
                    let want_allowed = !active;
                    if currently_allowed != want_allowed {
                        st.adblock.toggle_host(&h_name);
                        st.config.adblock_allowlist = st.adblock.allowlist_snapshot();
                        st.persist_config();
                    }
                    drop(st);
                    ad_sub_c.set_text(if active {
                        "Ativo — recarregue para aplicar"
                    } else {
                        "Pausado neste site — recarregue"
                    });
                    rel_btn_c.add_css_class("suggested-action");
                    ref_sw();
                    gtk::glib::Propagation::Proceed
                });
            }

            // Toggle rápido de YouTube Shorts quando estiver no YouTube
            if is_youtube {
                let sh_row = gtk::Box::new(gtk::Orientation::Horizontal, 10);
                let sh_texts = gtk::Box::new(gtk::Orientation::Vertical, 2);
                sh_texts.set_hexpand(true);
                let sh_title = gtk::Label::new(Some("Bloquear YouTube Shorts"));
                sh_title.set_xalign(0.0);
                let sh_sub = gtk::Label::new(Some("Efeito imediato nas abas abertas"));
                sh_sub.set_xalign(0.0);
                sh_sub.add_css_class("dim-label");
                sh_texts.append(&sh_title);
                sh_texts.append(&sh_sub);
                let sh_switch = gtk::Switch::new();
                sh_switch.set_valign(gtk::Align::Center);
                sh_switch.set_active(shorts_enabled);
                sh_row.append(&sh_texts);
                sh_row.append(&sh_switch);
                box_root.append(&sh_row);

                let st_sh = state.clone();
                let h_sh = host.clone();
                sh_switch.connect_state_set(move |_, active| {
                    {
                        let mut st = st_sh.borrow_mut();
                        st.config.block_youtube_shorts = active;
                        st.persist_config();
                    }
                    h_sh.borrow().set_block_youtube_shorts(active);
                    gtk::glib::Propagation::Proceed
                });
            }

            // Permissões do site (Microfone, Câmera, Notificações) — persistem por origem
            if let Some(origin) = klyro_core::url_bar::extract_origin(&url) {
                box_root.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
                let perm_hdr = gtk::Label::new(Some("Permissões deste site"));
                perm_hdr.set_xalign(0.0);
                perm_hdr.add_css_class("heading");
                box_root.append(&perm_hdr);

                for (perm_key, perm_label) in [
                    ("mic", "Microfone"),
                    ("camera", "Câmera"),
                    ("notifications", "Notificações"),
                    ("geolocation", "Localização"),
                ] {
                    let p_row = gtk::Box::new(gtk::Orientation::Horizontal, 10);
                    let p_lbl = gtk::Label::new(Some(perm_label));
                    p_lbl.set_xalign(0.0);
                    p_lbl.set_hexpand(true);
                    let p_sw = gtk::Switch::new();
                    p_sw.set_valign(gtk::Align::Center);
                    let currently = state
                        .borrow()
                        .config
                        .is_site_permission_allowed(&origin, perm_key);
                    p_sw.set_active(currently);
                    p_row.append(&p_lbl);
                    p_row.append(&p_sw);
                    box_root.append(&p_row);

                    let st_p = state.clone();
                    let h_p = host.clone();
                    let orig_p = origin.clone();
                    let rel_btn_p = reload_hint_btn.clone();
                    p_sw.connect_state_set(move |_, active| {
                        {
                            let mut st = st_p.borrow_mut();
                            st.config.set_site_permission(&orig_p, perm_key, active);
                            st.persist_config();
                        }
                        h_p.borrow().set_site_permission(&orig_p, perm_key, active);
                        rel_btn_p.add_css_class("suggested-action");
                        gtk::glib::Propagation::Proceed
                    });
                }
            }

            if !is_blank && !is_internal {
                box_root.append(&reload_hint_btn);
            }

            popover.set_child(Some(&box_root));
            popover.popup();
        });
    }
    let rebuild_bookmarks_bar: Rc<dyn Fn()> = {
        let state_bm = state.clone();
        let bm_box = bm_items_box.clone();
        let favicons_bm = favicons.clone();
        let nav_ref = navigate_active_ref.clone();
        let host_bm = cef_host.clone();
        let vp_bm = viewport.clone();
        let rb_tabs_ref = rebuild_tabs_ref.clone();
        let rb_self_ref = rebuild_bookmarks_ref.clone();
        let refresh_bm = refresh_viewport_info.clone();
        let settings_refresh_bm = settings_tab_view.refresh_all.clone();
        Rc::new(move || {
            while let Some(child) = bm_box.first_child() {
                bm_box.remove(&child);
            }
            let items = state_bm
                .borrow()
                .storage
                .list_toolbar_bookmarks()
                .unwrap_or_default();
            if items.is_empty() {
                let hint = gtk::Label::new(Some(
                    "Nenhum favorito na barra — clique na estrela (Ctrl+D) ou importe do Firefox.",
                ));
                hint.add_css_class("dim-label");
                hint.set_margin_start(4);
                bm_box.append(&hint);
                return;
            }
            for bm in items {
                let btn = gtk::Button::new();
                btn.add_css_class("flat");
                btn.add_css_class("klyro-bookmark-chip");
                let label_text = if bm.title.trim().is_empty() {
                    extract_host(&bm.url).unwrap_or_else(|| bm.url.clone())
                } else {
                    bm.title.clone()
                };
                btn.set_tooltip_text(Some(&format!("{label_text}\n{}", bm.url)));

                let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
                let icon_w: gtk::Widget =
                    if let Some(tex) = favicons_bm.borrow_mut().get_or_fetch(&bm.url, None) {
                        let img = gtk::Image::from_paintable(Some(&tex));
                        img.set_pixel_size(14);
                        img.add_css_class("klyro-favicon");
                        img.upcast()
                    } else {
                        let img = gtk::Image::from_icon_name("web-browser-symbolic");
                        img.set_pixel_size(14);
                        img.upcast()
                    };
                let lbl = gtk::Label::new(Some(&label_text));
                lbl.set_ellipsize(gtk::pango::EllipsizeMode::End);
                lbl.set_max_width_chars(22);
                row.append(&icon_w);
                row.append(&lbl);
                btn.set_child(Some(&row));

                // Clique esquerdo: abre na aba atual.
                {
                    let nav = nav_ref.clone();
                    let url_c = bm.url.clone();
                    btn.connect_clicked(move |_| {
                        if let Some(f) = nav.borrow().clone() {
                            f(url_c.clone());
                        }
                    });
                }

                // Clique do meio: abre em nova aba em segundo plano.
                {
                    let mid = gtk::GestureClick::builder().button(2).build();
                    let st_m = state_bm.clone();
                    let host_m = host_bm.clone();
                    let vp_m = vp_bm.clone();
                    let rb_m = rb_tabs_ref.clone();
                    let url_m = bm.url.clone();
                    mid.connect_pressed(move |_, _, _, _| {
                        let id = {
                            let mut st = st_m.borrow_mut();
                            let id = st.tabs.create_tab(url_m.clone(), false, false, false);
                            st.persist_session();
                            id
                        };
                        let xid = extract_xid(&vp_m);
                        host_m
                            .borrow_mut()
                            .ensure_browser_with_visibility(id, &url_m, false, xid, false);
                        if let Some(rb) = rb_m.borrow().clone() {
                            rb();
                        }
                    });
                    btn.add_controller(mid);
                }

                // Botão direito: abrir em nova aba ou remover dos favoritos.
                {
                    let rclick = gtk::GestureClick::builder().button(3).build();
                    let btn_anchor = btn.clone();
                    let st_r = state_bm.clone();
                    let host_r = host_bm.clone();
                    let vp_r = vp_bm.clone();
                    let rb_t = rb_tabs_ref.clone();
                    let rb_b = rb_self_ref.clone();
                    let rf_r = refresh_bm.clone();
                    let sr_r = settings_refresh_bm.clone();
                    let url_r = bm.url.clone();
                    rclick.connect_pressed(move |_, _, _, _| {
                        let pop = gtk::Popover::builder()
                            .has_arrow(false)
                            .autohide(true)
                            .build();
                        pop.add_css_class("klyro-ctx-menu");
                        pop.set_parent(&btn_anchor);
                        let pw = pop.downgrade();
                        pop.connect_closed(move |_| {
                            if let Some(p) = pw.upgrade() {
                                p.unparent();
                            }
                        });
                        let m = gtk::Box::new(gtk::Orientation::Vertical, 2);
                        let open_new = gtk::Button::with_label("Abrir em nova aba");
                        open_new.add_css_class("flat");
                        open_new.add_css_class("klyro-ctx-item");
                        {
                            let st_o = st_r.clone();
                            let host_o = host_r.clone();
                            let vp_o = vp_r.clone();
                            let rb_o = rb_t.clone();
                            let u_o = url_r.clone();
                            let po = pop.downgrade();
                            open_new.connect_clicked(move |_| {
                                if let Some(p) = po.upgrade() {
                                    p.popdown();
                                }
                                let id = {
                                    let mut st = st_o.borrow_mut();
                                    let id = st.tabs.create_tab(u_o.clone(), false, false, true);
                                    st.persist_session();
                                    id
                                };
                                let xid = extract_xid(&vp_o);
                                let mut h = host_o.borrow_mut();
                                h.ensure_browser(id, &u_o, false, xid);
                                h.set_active_tab(id);
                                h.focus_browser(id);
                                drop(h);
                                if let Some(rb) = rb_o.borrow().clone() {
                                    rb();
                                }
                            });
                        }
                        let del_btn = gtk::Button::with_label("Remover dos favoritos");
                        del_btn.add_css_class("flat");
                        del_btn.add_css_class("klyro-ctx-item");
                        del_btn.add_css_class("danger");
                        {
                            let st_d = st_r.clone();
                            let rb_d = rb_b.clone();
                            let rf_d = rf_r.clone();
                            let sr_d = sr_r.clone();
                            let u_d = url_r.clone();
                            let pd = pop.downgrade();
                            del_btn.connect_clicked(move |_| {
                                if let Some(p) = pd.upgrade() {
                                    p.popdown();
                                }
                                let _ = st_d.borrow().storage.remove_bookmark(&u_d);
                                if let Some(rb) = rb_d.borrow().clone() {
                                    rb();
                                }
                                sr_d();
                                rf_d();
                            });
                        }
                        m.append(&open_new);
                        m.append(&del_btn);
                        pop.set_child(Some(&m));
                        pop.popup();
                    });
                    btn.add_controller(rclick);
                }

                bm_box.append(&btn);
            }
        })
    };
    *rebuild_bookmarks_ref.borrow_mut() = Some(rebuild_bookmarks_bar.clone());
    rebuild_bookmarks_bar();

    {
        let open_int = open_internal_tab.clone();
        bm_all_btn.connect_clicked(move |_| open_int("bookmarks"));
    }

    {
        let state = state.clone();
        let refresh = refresh_viewport_info.clone();
        let rebuild_bm = rebuild_bookmarks_bar.clone();
        let settings_refresh_star = settings_tab_view.refresh_all.clone();
        star_btn.connect_clicked(move |_| {
            {
                let st = state.borrow();
                if let Some(tab) = st.tabs.active_tab()
                    && !is_internal_url(&tab.url)
                    && !tab.url.is_empty()
                    && tab.url != "about:blank"
                {
                    if st.storage.is_bookmarked(&tab.url) {
                        let _ = st.storage.remove_bookmark(&tab.url);
                    } else {
                        let _ = st.storage.add_bookmark(
                            &tab.url,
                            tab.display_title(),
                            "Barra de favoritos",
                        );
                    }
                }
            }
            rebuild_bm();
            settings_refresh_star();
            refresh();
        });
    }
    {
        let ct = create_new_tab.clone();
        new_tab_btn.connect_clicked(move |_| ct(false));
    }
    {
        let ct = create_new_tab.clone();
        rail_new_tab_btn.connect_clicked(move |_| ct(false));
    }
    {
        let ct = create_new_tab.clone();
        incog_btn.connect_clicked(move |_| ct(true));
    }

    // Diálogos
    {
        let win = window.clone();
        let st = state.clone();
        let host = cef_host.clone();
        let vp = viewport.clone();
        passwords_btn.connect_clicked(move |_| {
            host.borrow().release_focus_to_gtk(extract_xid(&vp));
            let st_af = st.clone();
            let host_af = host.clone();
            dialogs::show_passwords_dialog(
                &win,
                st.clone(),
                Rc::new(move |user, pw| {
                    if let Some(id) = st_af.borrow().tabs.active_id() {
                        let h = host_af.borrow();
                        h.autofill_credentials(id, &user, &pw);
                        h.focus_browser(id);
                    }
                }),
            );
        });
    }
    {
        let win = window.clone();
        let st = state.clone();
        let host = cef_host.clone();
        let vp = viewport.clone();
        import_btn.connect_clicked(move |_| {
            host.borrow().release_focus_to_gtk(extract_xid(&vp));
            dialogs::show_firefox_import_dialog(&win, st.clone());
        });
    }
    {
        let open_int = open_internal_tab.clone();
        library_btn.connect_clicked(move |_| {
            open_int("history");
        });
    }
    {
        let open_int = open_internal_tab.clone();
        header_downloads_btn.connect_clicked(move |_| {
            open_int("downloads");
        });
    }
    {
        let open_int = open_internal_tab.clone();
        downloads_btn.connect_clicked(move |_| {
            open_int("downloads");
        });
    }
    {
        let open_int = open_internal_tab.clone();
        settings_btn.connect_clicked(move |_| {
            open_int("settings");
        });
    }

    // Lógica da barra de busca na página (Ctrl+F).
    let open_find_bar: Rc<dyn Fn()> = {
        let find_bar = find_bar.clone();
        let find_entry = find_entry.clone();
        let cef_host = cef_host.clone();
        let viewport = viewport.clone();
        let sync_bounds = sync_viewport_bounds.clone();
        Rc::new(move || {
            let xid = extract_xid(&viewport);
            cef_host.borrow().release_focus_to_gtk(xid);
            find_bar.set_visible(true);
            find_entry.grab_focus();
            find_entry.select_region(0, -1);
            let sb = sync_bounds.clone();
            gtk::glib::idle_add_local_once(move || sb());
        })
    };
    let close_find_bar: Rc<dyn Fn()> = {
        let find_bar = find_bar.clone();
        let state = state.clone();
        let cef_host = cef_host.clone();
        let sync_bounds = sync_viewport_bounds.clone();
        Rc::new(move || {
            find_bar.set_visible(false);
            if let Some(id) = state.borrow().tabs.active_id() {
                let h = cef_host.borrow();
                h.stop_finding(id, true);
                h.focus_browser(id);
            }
            let sb = sync_bounds.clone();
            gtk::glib::idle_add_local_once(move || sb());
        })
    };
    let run_find: Rc<dyn Fn(bool, bool)> = {
        let find_entry = find_entry.clone();
        let state = state.clone();
        let cef_host = cef_host.clone();
        Rc::new(move |forward: bool, find_next: bool| {
            let q = find_entry.text().to_string();
            if let Some(id) = state.borrow().tabs.active_id() {
                if q.is_empty() {
                    cef_host.borrow().stop_finding(id, true);
                } else {
                    cef_host.borrow().find(id, &q, forward, false, find_next);
                }
            }
        })
    };
    {
        let rf = run_find.clone();
        find_entry.connect_search_changed(move |_| {
            rf(true, false);
        });
    }
    {
        let rf = run_find.clone();
        find_entry.connect_activate(move |_| {
            rf(true, true);
        });
    }
    {
        let rf = run_find.clone();
        find_prev_btn.connect_clicked(move |_| {
            rf(false, true);
        });
    }
    {
        let rf = run_find.clone();
        find_next_btn.connect_clicked(move |_| {
            rf(true, true);
        });
    }
    {
        let cf = close_find_bar.clone();
        find_close_btn.connect_clicked(move |_| {
            cf();
        });
    }
    {
        let find_key = gtk::EventControllerKey::new();
        let rf = run_find.clone();
        let cf = close_find_bar.clone();
        find_key.connect_key_pressed(move |_, key, _, mods| {
            let shift = mods.contains(gtk::gdk::ModifierType::SHIFT_MASK);
            match key {
                gtk::gdk::Key::Escape => {
                    cf();
                    gtk::glib::Propagation::Stop
                }
                gtk::gdk::Key::Return | gtk::gdk::Key::KP_Enter if shift => {
                    rf(false, true);
                    gtk::glib::Propagation::Stop
                }
                _ => gtk::glib::Propagation::Proceed,
            }
        });
        find_entry.add_controller(find_key);
    }

    // Atalhos de teclado essenciais (compartilhados entre GTK4 e eventos encaminhados pelo CEF)
    let handle_shortcut: Rc<dyn Fn(BrowserShortcut)> = {
        let state = state.clone();
        let cef_host = cef_host.clone();
        let viewport = viewport.clone();
        let rebuild = rebuild_tabs.clone();
        let grab_url = grab_url_bar_focus.clone();
        let release_url = release_url_bar_focus.clone();
        let toggle_sidebar = toggle_sidebar.clone();
        let create_new_tab = create_new_tab.clone();
        let win = window.clone();
        let open_int = open_internal_tab.clone();
        let open_find = open_find_bar.clone();
        let refresh = refresh_viewport_info.clone();
        let rebuild_bm_key = rebuild_bookmarks_bar.clone();
        let settings_refresh_key = settings_tab_view.refresh_all.clone();
        let tab_speeds_key = tab_video_speeds.clone();
        let update_speed_key = update_speed_ui.clone();
        let close_tab_key = close_tab_with_freeze.clone();
        let nav_active_sc = navigate_active.clone();

        let st_sc = state.clone();
        let host_sc = cef_host.clone();
        let vp_sc = viewport.clone();
        let rebuild_sc = rebuild_tabs.clone();
        let win_sc = win.clone();

        let activate_tab = move |tab_id: TabId| {
            let url_opt = {
                let mut st = state.borrow_mut();
                if !st.tabs.set_active(tab_id) {
                    return;
                }
                st.persist_session();
                st.tabs.get(tab_id).map(|t| (t.url.clone(), t.incognito))
            };
            if let Some((url, incog)) = url_opt {
                let xid = extract_xid(&viewport);
                let mut host = cef_host.borrow_mut();
                if is_blank_or_internal(&url) {
                    host.set_active_tab(tab_id);
                    host.release_focus_to_gtk(xid);
                } else {
                    release_url();
                    host.ensure_browser(tab_id, &url, incog, xid);
                    host.set_active_tab(tab_id);
                    host.focus_browser(tab_id);
                }
            }
            rebuild();
        };
        Rc::new(move |shortcut| match shortcut {
            BrowserShortcut::NextTab | BrowserShortcut::PrevTab => {
                let target = {
                    let st = st_sc.borrow();
                    let tabs = st.tabs.tabs();
                    if tabs.len() <= 1 {
                        None
                    } else {
                        let cur = st
                            .tabs
                            .active_id()
                            .and_then(|aid| tabs.iter().position(|t| t.id == aid))
                            .unwrap_or(0);
                        let next = if shortcut == BrowserShortcut::NextTab {
                            (cur + 1) % tabs.len()
                        } else {
                            (cur + tabs.len() - 1) % tabs.len()
                        };
                        Some(tabs[next].id)
                    }
                };
                if let Some(id) = target {
                    activate_tab(id);
                }
            }
            BrowserShortcut::SwitchToTab(idx) => {
                let target = st_sc.borrow().tabs.tabs().get(idx).map(|t| t.id);
                if let Some(id) = target {
                    activate_tab(id);
                }
            }
            BrowserShortcut::SwitchToLastTab => {
                let target = st_sc.borrow().tabs.tabs().last().map(|t| t.id);
                if let Some(id) = target {
                    activate_tab(id);
                }
            }
            BrowserShortcut::VideoSpeedDown => {
                if let Some(id) = st_sc.borrow().tabs.active_id() {
                    let cur = tab_speeds_key.borrow().get(&id).copied().unwrap_or(1.0);
                    update_speed_key(id, (cur - 0.1).max(0.1));
                }
            }
            BrowserShortcut::VideoSpeedUp => {
                if let Some(id) = st_sc.borrow().tabs.active_id() {
                    let cur = tab_speeds_key.borrow().get(&id).copied().unwrap_or(1.0);
                    update_speed_key(id, (cur + 0.1).min(6.0));
                }
            }
            BrowserShortcut::ToggleBookmark => {
                let changed = {
                    let st = st_sc.borrow();
                    if let Some(tab) = st.tabs.active_tab()
                        && !is_internal_url(&tab.url)
                        && !tab.url.is_empty()
                        && tab.url != "about:blank"
                    {
                        if st.storage.is_bookmarked(&tab.url) {
                            let _ = st.storage.remove_bookmark(&tab.url);
                        } else {
                            let _ = st.storage.add_bookmark(
                                &tab.url,
                                tab.display_title(),
                                "Barra de favoritos",
                            );
                        }
                        true
                    } else {
                        false
                    }
                };
                if changed {
                    rebuild_bm_key();
                    settings_refresh_key();
                    refresh();
                }
            }
            BrowserShortcut::FocusUrlBar => {
                grab_url(true);
            }
            BrowserShortcut::NewTab => {
                create_new_tab(false);
            }
            BrowserShortcut::ReopenClosedTab => {
                let reopened = {
                    let mut s = st_sc.borrow_mut();
                    let id = s.tabs.reopen_last_closed();
                    s.persist_session();
                    id.and_then(|id| s.tabs.get(id).map(|t| (id, t.url.clone(), t.incognito)))
                };
                if let Some((id, u, incog)) = reopened {
                    let xid = extract_xid(&vp_sc);
                    let mut h = host_sc.borrow_mut();
                    if is_blank_or_internal(&u) {
                        h.set_active_tab(id);
                        h.release_focus_to_gtk(xid);
                    } else {
                        h.ensure_browser(id, &u, incog, xid);
                        h.set_active_tab(id);
                    }
                }
                rebuild_sc();
            }
            BrowserShortcut::NewIncognitoTab => {
                create_new_tab(true);
            }
            BrowserShortcut::CloseTab => {
                if let Some(id) = st_sc.borrow().tabs.active_id() {
                    close_tab_key(id);
                }
            }
            BrowserShortcut::ToggleSidebar => {
                toggle_sidebar();
            }
            BrowserShortcut::ToggleFullscreen => {
                if win_sc.is_fullscreen() {
                    win_sc.unfullscreen();
                } else {
                    win_sc.fullscreen();
                }
            }
            BrowserShortcut::Reload => {
                if let Some(id) = st_sc.borrow().tabs.active_id() {
                    host_sc.borrow().reload(id);
                }
            }
            BrowserShortcut::HardReload => {
                if let Some(id) = st_sc.borrow().tabs.active_id() {
                    host_sc.borrow().reload_ignore_cache(id);
                }
            }
            BrowserShortcut::GoBack => {
                if let Some(id) = st_sc.borrow().tabs.active_id() {
                    host_sc.borrow().go_back(id);
                }
            }
            BrowserShortcut::GoForward => {
                if let Some(id) = st_sc.borrow().tabs.active_id() {
                    host_sc.borrow().go_forward(id);
                }
            }
            BrowserShortcut::GoHome => {
                let home = st_sc.borrow().config.home_url.clone();
                nav_active_sc(home);
            }
            BrowserShortcut::FindInPage => {
                open_find();
            }
            BrowserShortcut::Print => {
                if let Some(id) = st_sc.borrow().tabs.active_id() {
                    host_sc.borrow().print(id);
                }
            }
            BrowserShortcut::SavePage => {
                let target = st_sc
                    .borrow()
                    .tabs
                    .active_tab()
                    .filter(|t| !is_blank_or_internal(&t.url))
                    .map(|t| (t.id, t.url.clone()));
                if let Some((id, url)) = target {
                    host_sc.borrow().save_page(id, &url);
                }
            }
            BrowserShortcut::ViewSource => {
                let src = st_sc
                    .borrow()
                    .tabs
                    .active_tab()
                    .filter(|t| t.url.starts_with("http://") || t.url.starts_with("https://"))
                    .map(|t| (format!("view-source:{}", t.url), t.incognito));
                if let Some((url, incog)) = src {
                    let id = {
                        let mut s = st_sc.borrow_mut();
                        let id = s.tabs.create_tab(url.clone(), false, incog, true);
                        s.persist_session();
                        id
                    };
                    let xid = extract_xid(&vp_sc);
                    let mut h = host_sc.borrow_mut();
                    h.ensure_browser(id, &url, incog, xid);
                    h.set_active_tab(id);
                    h.focus_browser(id);
                    drop(h);
                    rebuild_sc();
                }
            }
            BrowserShortcut::OpenDevTools => {
                if let Some(id) = st_sc.borrow().tabs.active_id() {
                    host_sc.borrow().open_devtools(id);
                }
            }
            BrowserShortcut::OpenHistory => {
                open_int("history");
            }
            BrowserShortcut::OpenBookmarks => {
                open_int("bookmarks");
            }
            BrowserShortcut::OpenDownloads => {
                open_int("downloads");
            }
            BrowserShortcut::OpenSettings => {
                open_int("settings");
            }
            BrowserShortcut::OpenPasswords => {
                let st_af = st_sc.clone();
                let host_af = host_sc.clone();
                dialogs::show_passwords_dialog(
                    &win_sc,
                    st_sc.clone(),
                    Rc::new(move |user, pw| {
                        if let Some(id) = st_af.borrow().tabs.active_id() {
                            let h = host_af.borrow();
                            h.autofill_credentials(id, &user, &pw);
                            h.focus_browser(id);
                        }
                    }),
                );
            }
        })
    };

    let key_ctrl = gtk::EventControllerKey::new();
    key_ctrl.set_propagation_phase(gtk::PropagationPhase::Capture);
    {
        let state = state.clone();
        let cef_host = cef_host.clone();
        let zoom_btn = zoom_btn.clone();
        let handle_sc = handle_shortcut.clone();

        key_ctrl.connect_key_pressed(move |_, key, _, mods| {
            let ctrl = mods.contains(gtk::gdk::ModifierType::CONTROL_MASK);
            let alt = mods.contains(gtk::gdk::ModifierType::ALT_MASK);
            let shift = mods.contains(gtk::gdk::ModifierType::SHIFT_MASK);
            if alt && !ctrl && !shift {
                return match key {
                    gtk::gdk::Key::Left => {
                        handle_sc(BrowserShortcut::GoBack);
                        gtk::glib::Propagation::Stop
                    }
                    gtk::gdk::Key::Right => {
                        handle_sc(BrowserShortcut::GoForward);
                        gtk::glib::Propagation::Stop
                    }
                    gtk::gdk::Key::Home => {
                        handle_sc(BrowserShortcut::GoHome);
                        gtk::glib::Propagation::Stop
                    }
                    gtk::gdk::Key::d | gtk::gdk::Key::D => {
                        handle_sc(BrowserShortcut::FocusUrlBar);
                        gtk::glib::Propagation::Stop
                    }
                    _ => gtk::glib::Propagation::Proceed,
                };
            }
            if ctrl && alt {
                return gtk::glib::Propagation::Proceed;
            }
            match (ctrl, shift, key) {
                (true, false, gtk::gdk::Key::Tab)
                | (true, false, gtk::gdk::Key::KP_Tab)
                | (true, false, gtk::gdk::Key::Page_Down) => {
                    handle_sc(BrowserShortcut::NextTab);
                    gtk::glib::Propagation::Stop
                }
                (true, true, gtk::gdk::Key::Tab)
                | (true, true, gtk::gdk::Key::ISO_Left_Tab)
                | (true, false, gtk::gdk::Key::ISO_Left_Tab)
                | (true, false, gtk::gdk::Key::Page_Up) => {
                    handle_sc(BrowserShortcut::PrevTab);
                    gtk::glib::Propagation::Stop
                }
                (true, false, gtk::gdk::Key::_1) => {
                    handle_sc(BrowserShortcut::SwitchToTab(0));
                    gtk::glib::Propagation::Stop
                }
                (true, false, gtk::gdk::Key::_2) => {
                    handle_sc(BrowserShortcut::SwitchToTab(1));
                    gtk::glib::Propagation::Stop
                }
                (true, false, gtk::gdk::Key::_3) => {
                    handle_sc(BrowserShortcut::SwitchToTab(2));
                    gtk::glib::Propagation::Stop
                }
                (true, false, gtk::gdk::Key::_4) => {
                    handle_sc(BrowserShortcut::SwitchToTab(3));
                    gtk::glib::Propagation::Stop
                }
                (true, false, gtk::gdk::Key::_5) => {
                    handle_sc(BrowserShortcut::SwitchToTab(4));
                    gtk::glib::Propagation::Stop
                }
                (true, false, gtk::gdk::Key::_6) => {
                    handle_sc(BrowserShortcut::SwitchToTab(5));
                    gtk::glib::Propagation::Stop
                }
                (true, false, gtk::gdk::Key::_7) => {
                    handle_sc(BrowserShortcut::SwitchToTab(6));
                    gtk::glib::Propagation::Stop
                }
                (true, false, gtk::gdk::Key::_8) => {
                    handle_sc(BrowserShortcut::SwitchToTab(7));
                    gtk::glib::Propagation::Stop
                }
                (true, false, gtk::gdk::Key::_9) => {
                    handle_sc(BrowserShortcut::SwitchToLastTab);
                    gtk::glib::Propagation::Stop
                }
                (true, _, gtk::gdk::Key::plus)
                | (true, _, gtk::gdk::Key::equal)
                | (true, _, gtk::gdk::Key::KP_Add) => {
                    if let Some(id) = state.borrow().tabs.active_id()
                        && let Some(p) = cef_host.borrow().zoom_delta(id, 1)
                    {
                        zoom_btn.set_label(&format!("{p}%"));
                        zoom_btn.set_visible(p != 100);
                    }
                    gtk::glib::Propagation::Stop
                }
                (true, _, gtk::gdk::Key::minus)
                | (true, _, gtk::gdk::Key::underscore)
                | (true, _, gtk::gdk::Key::KP_Subtract) => {
                    if let Some(id) = state.borrow().tabs.active_id()
                        && let Some(p) = cef_host.borrow().zoom_delta(id, -1)
                    {
                        zoom_btn.set_label(&format!("{p}%"));
                        zoom_btn.set_visible(p != 100);
                    }
                    gtk::glib::Propagation::Stop
                }
                (true, false, gtk::gdk::Key::_0) | (true, false, gtk::gdk::Key::KP_0) => {
                    if let Some(id) = state.borrow().tabs.active_id()
                        && let Some(p) = cef_host.borrow().zoom_reset(id)
                    {
                        zoom_btn.set_label(&format!("{p}%"));
                        zoom_btn.set_visible(false);
                    }
                    gtk::glib::Propagation::Stop
                }
                (true, false, gtk::gdk::Key::bracketleft) => {
                    handle_sc(BrowserShortcut::VideoSpeedDown);
                    gtk::glib::Propagation::Stop
                }
                (true, false, gtk::gdk::Key::bracketright) => {
                    handle_sc(BrowserShortcut::VideoSpeedUp);
                    gtk::glib::Propagation::Stop
                }
                (true, false, gtk::gdk::Key::d) | (true, false, gtk::gdk::Key::D) => {
                    handle_sc(BrowserShortcut::ToggleBookmark);
                    gtk::glib::Propagation::Stop
                }
                (true, false, gtk::gdk::Key::l)
                | (true, false, gtk::gdk::Key::L)
                | (true, false, gtk::gdk::Key::k)
                | (true, false, gtk::gdk::Key::K)
                | (true, false, gtk::gdk::Key::e)
                | (true, false, gtk::gdk::Key::E)
                | (false, false, gtk::gdk::Key::F6) => {
                    handle_sc(BrowserShortcut::FocusUrlBar);
                    gtk::glib::Propagation::Stop
                }
                (true, false, gtk::gdk::Key::t) | (true, false, gtk::gdk::Key::T) => {
                    handle_sc(BrowserShortcut::NewTab);
                    gtk::glib::Propagation::Stop
                }
                (true, true, gtk::gdk::Key::T) | (true, true, gtk::gdk::Key::t) => {
                    handle_sc(BrowserShortcut::ReopenClosedTab);
                    gtk::glib::Propagation::Stop
                }
                (true, true, gtk::gdk::Key::N) | (true, true, gtk::gdk::Key::n) => {
                    handle_sc(BrowserShortcut::NewIncognitoTab);
                    gtk::glib::Propagation::Stop
                }
                (true, false, gtk::gdk::Key::w)
                | (true, false, gtk::gdk::Key::W)
                | (true, false, gtk::gdk::Key::F4) => {
                    handle_sc(BrowserShortcut::CloseTab);
                    gtk::glib::Propagation::Stop
                }
                (true, false, gtk::gdk::Key::b) | (true, false, gtk::gdk::Key::B) => {
                    handle_sc(BrowserShortcut::ToggleSidebar);
                    gtk::glib::Propagation::Stop
                }
                (false, false, gtk::gdk::Key::F11) => {
                    handle_sc(BrowserShortcut::ToggleFullscreen);
                    gtk::glib::Propagation::Stop
                }
                (true, false, gtk::gdk::Key::r)
                | (true, false, gtk::gdk::Key::R)
                | (false, false, gtk::gdk::Key::F5) => {
                    handle_sc(BrowserShortcut::Reload);
                    gtk::glib::Propagation::Stop
                }
                (true, true, gtk::gdk::Key::R)
                | (true, true, gtk::gdk::Key::r)
                | (true, false, gtk::gdk::Key::F5) => {
                    handle_sc(BrowserShortcut::HardReload);
                    gtk::glib::Propagation::Stop
                }
                (true, false, gtk::gdk::Key::f) | (true, false, gtk::gdk::Key::F) => {
                    handle_sc(BrowserShortcut::FindInPage);
                    gtk::glib::Propagation::Stop
                }
                (true, false, gtk::gdk::Key::p) | (true, false, gtk::gdk::Key::P) => {
                    handle_sc(BrowserShortcut::Print);
                    gtk::glib::Propagation::Stop
                }
                (true, false, gtk::gdk::Key::s) | (true, false, gtk::gdk::Key::S) => {
                    handle_sc(BrowserShortcut::SavePage);
                    gtk::glib::Propagation::Stop
                }
                (true, false, gtk::gdk::Key::u) | (true, false, gtk::gdk::Key::U) => {
                    handle_sc(BrowserShortcut::ViewSource);
                    gtk::glib::Propagation::Stop
                }
                (false, false, gtk::gdk::Key::F12)
                | (true, true, gtk::gdk::Key::I)
                | (true, true, gtk::gdk::Key::i) => {
                    handle_sc(BrowserShortcut::OpenDevTools);
                    gtk::glib::Propagation::Stop
                }
                (true, false, gtk::gdk::Key::h)
                | (true, false, gtk::gdk::Key::H)
                | (true, true, gtk::gdk::Key::Delete) => {
                    handle_sc(BrowserShortcut::OpenHistory);
                    gtk::glib::Propagation::Stop
                }
                (true, true, gtk::gdk::Key::O) | (true, true, gtk::gdk::Key::o) => {
                    handle_sc(BrowserShortcut::OpenBookmarks);
                    gtk::glib::Propagation::Stop
                }
                (true, false, gtk::gdk::Key::j) | (true, false, gtk::gdk::Key::J) => {
                    handle_sc(BrowserShortcut::OpenDownloads);
                    gtk::glib::Propagation::Stop
                }
                (true, false, gtk::gdk::Key::comma) => {
                    handle_sc(BrowserShortcut::OpenSettings);
                    gtk::glib::Propagation::Stop
                }
                (true, true, gtk::gdk::Key::P) | (true, true, gtk::gdk::Key::p) => {
                    handle_sc(BrowserShortcut::OpenPasswords);
                    gtk::glib::Propagation::Stop
                }
                _ => gtk::glib::Propagation::Proceed,
            }
        });
    }
    window.add_controller(key_ctrl);

    // Timer de hibernação automática (30s; padrão 10 min inativo)
    {
        let state = state.clone();
        let cef_host = cef_host.clone();
        let rebuild = rebuild_tabs.clone();
        let shut_hib = shutting_down.clone();
        gtk::glib::timeout_add_local(Duration::from_secs(30), move || {
            if shut_hib.get() {
                return gtk::glib::ControlFlow::Break;
            }
            let hibernated = {
                let mut st = state.borrow_mut();
                if !st.config.hibernation_enabled {
                    Vec::new()
                } else {
                    let timeout = Duration::from_secs(st.config.hibernation_minutes.max(1) * 60);
                    let warm_cap = st.config.low_ram_mode.then_some(2);
                    st.tabs.collect_hibernations_with_cap(timeout, warm_cap)
                }
            };
            if !hibernated.is_empty() {
                let mut host = cef_host.borrow_mut();
                for id in hibernated {
                    host.hibernate_tab(id);
                }
                drop(host);
                rebuild();
            }
            gtk::glib::ControlFlow::Continue
        });
    }

    let open_external_url: Rc<dyn Fn(String)> = {
        let state = state.clone();
        let cef_host = cef_host.clone();
        let viewport = viewport.clone();
        let rebuild_tabs = rebuild_tabs.clone();
        let window = window.clone();
        let reset_freeze = reset_tab_freeze.clone();
        Rc::new(move |raw: String| {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                window.present();
                return;
            }
            reset_freeze();
            let (id, resolved) = {
                let mut st = state.borrow_mut();
                let resolved = resolve_input(trimmed, st.config.search_engine);
                if klyro_core::is_external_protocol_url(&resolved) {
                    drop(st);
                    cef_host.borrow_mut().navigate(0, &resolved);
                    window.present();
                    return;
                }
                let id = st.tabs.create_tab(resolved.clone(), false, false, true);
                if !is_blank_or_internal(&resolved) {
                    let _ = st.storage.record_visit(&resolved, "");
                }
                st.persist_session();
                (id, resolved)
            };
            let xid = extract_xid(&viewport);
            let mut host = cef_host.borrow_mut();
            if is_blank_or_internal(&resolved) {
                host.set_active_tab(id);
                host.release_focus_to_gtk(xid);
            } else {
                host.ensure_browser(id, &resolved, false, xid);
                host.set_active_tab(id);
                host.focus_browser(id);
            }
            drop(host);
            rebuild_tabs();
            window.present();
        })
    };

    // Bomba de eventos CEF + Favicons → UI GTK4 (sem borrow durante `pump_cef_work()`)
    {
        let state = state.clone();
        let cef_host = cef_host.clone();
        let viewport = viewport.clone();
        let rebuild = rebuild_tabs.clone();
        let refresh = refresh_viewport_info.clone();
        let download_ids = download_ids.clone();
        let dl_prog_map = dl_progress_map.clone();
        let pending_prompt_sizes = pending_prompt_sizes.clone();
        let dl_done_gen = dl_done_gen.clone();
        let hdr_dl_btn = header_downloads_btn.clone();
        let hdr_dl_bar = header_dl_bar.clone();
        let hdr_dl_badge = header_dl_badge.clone();
        let side_dl_btn = downloads_btn.clone();
        let open_ext_dl = open_external_url.clone();
        let sync_bounds = sync_viewport_bounds.clone();
        let favicons = favicons.clone();
        let rebuild_bm_pump = rebuild_bookmarks_bar.clone();
        let ac_pending_icons = ac_pending_icons.clone();
        let bg_pulse_tabs = bg_pulse_tabs.clone();
        let release_url_pump = release_url_bar_focus.clone();
        let refresh_dl = settings_tab_view.refresh_downloads.clone();
        let tab_zooms_pump = tab_zooms.clone();
        let shut_pump = shutting_down.clone();
        let perm_origins_pump = open_perm_origins.clone();
        let last_rect = Rc::new(RefCell::new((0i32, 0i32, 0i32, 0i32, 0i32, 0i32, 0i32)));
        let win_w = window.clone();
        let cs_pump = content_stack.clone();

        let interval_ms = if cfg!(feature = "cef-backend") { 33 } else { 250 };
        gtk::glib::timeout_add_local(Duration::from_millis(interval_ms), move || {
            if shut_pump.get() {
                return gtk::glib::ControlFlow::Break;
            }
            if cfg!(feature = "cef-backend")
                && cs_pump.visible_child_name().as_deref() == Some("browser")
                && let Some(bounds) = viewport.compute_bounds(&win_w)
            {
                let sf = win_w.scale_factor().max(1);
                let (tx, ty) = win_w
                    .native()
                    .map(|n| n.surface_transform())
                    .unwrap_or((0.0, 0.0));
                let cur = (
                    bounds.x().round() as i32,
                    bounds.y().round() as i32,
                    bounds.width().round() as i32,
                    bounds.height().round() as i32,
                    sf,
                    tx.round() as i32,
                    ty.round() as i32,
                );
                if *last_rect.borrow() != cur && cur.2 > 0 && cur.3 > 0 {
                    *last_rect.borrow_mut() = cur;
                    sync_bounds();
                }
            }

            crate::cef_host::pump_cef_work();

            let mut need_rebuild = favicons.borrow_mut().poll_ready();
            if need_rebuild {
                rebuild_bm_pump();
                let mut pending = ac_pending_icons.borrow_mut();
                if !pending.is_empty() {
                    let mut fav = favicons.borrow_mut();
                    pending.retain(|(url, img)| {
                        if let Some(tex) = fav.get_or_fetch(url, None) {
                            img.set_paintable(Some(&tex));
                            img.remove_css_class("dim-label");
                            img.add_css_class("klyro-favicon");
                            false
                        } else {
                            true
                        }
                    });
                }
            }
            let events = cef_host.borrow().poll_events();
            if events.is_empty() {
                if need_rebuild {
                    rebuild();
                }
                return gtk::glib::ControlFlow::Continue;
            }
            for ev in events {
                use crate::cef_host::BrowserEvent;
                match ev {
                    BrowserEvent::TitleChanged { tab_id, title } => {
                        let mut st = state.borrow_mut();
                        if let Some(tab) = st.tabs.get_mut(tab_id) {
                            tab.title = title.clone();
                            let url = tab.url.clone();
                            let incog = tab.incognito;
                            if !incog && !is_blank_or_internal(&url) {
                                let _ = st.storage.record_visit(&url, &title);
                            }
                            need_rebuild = true;
                        }
                    }
                    BrowserEvent::UrlChanged { tab_id, url } => {
                        let mut st = state.borrow_mut();
                        if let Some(tab) = st.tabs.get_mut(tab_id) {
                            let old_host = extract_host(&tab.url);
                            let new_host = extract_host(&url);
                            if old_host != new_host {
                                tab.favicon_url = None;
                            }
                            tab.url = url.clone();
                            let incog = tab.incognito;
                            if !incog && !is_blank_or_internal(&url) {
                                let _ = st.storage.record_visit(&url, "");
                            }
                            st.persist_session();
                            need_rebuild = true;
                        }
                    }
                    BrowserEvent::FaviconChanged { tab_id, icon_url } => {
                        let mut st = state.borrow_mut();
                        if let Some(tab) = st.tabs.get_mut(tab_id) {
                            tab.favicon_url = Some(icon_url);
                            need_rebuild = true;
                        }
                    }
                    BrowserEvent::AudioStateChanged { tab_id, is_audible } => {
                        let mut st = state.borrow_mut();
                        if let Some(tab) = st.tabs.get_mut(tab_id)
                            && tab.is_audible != is_audible
                        {
                            tab.is_audible = is_audible;
                            need_rebuild = true;
                        }
                    }
                    BrowserEvent::ZoomChanged { tab_id, percent } => {
                        tab_zooms_pump.borrow_mut().insert(tab_id, percent);
                        if state.borrow().tabs.active_id() == Some(tab_id) {
                            zoom_btn.set_label(&format!("{percent}%"));
                            zoom_btn.set_visible(percent != 100);
                        }
                    }
                    BrowserEvent::FullscreenChanged { tab_id, fullscreen } => {
                        if fullscreen {
                            if state.borrow().tabs.active_id() == Some(tab_id) {
                                apply_web_fullscreen(Some(tab_id));
                            }
                        } else if fullscreen_tab.get() == Some(tab_id)
                            || fullscreen_tab.get().is_some()
                        {
                            apply_web_fullscreen(None);
                        }
                    }
                    BrowserEvent::ShortcutRequested(shortcut) => {
                        handle_shortcut(shortcut);
                    }
                    BrowserEvent::LoadingChanged {
                        tab_id,
                        is_loading,
                        can_back,
                        can_forward,
                    } => {
                        let mut st = state.borrow_mut();
                        if let Some(tab) = st.tabs.get_mut(tab_id) {
                            tab.is_loading = is_loading;
                            tab.can_go_back = can_back;
                            tab.can_go_forward = can_forward;
                            need_rebuild = true;
                        }
                    }
                    BrowserEvent::BlockedCountChanged { tab_id, count } => {
                        let mut st = state.borrow_mut();
                        if let Some(tab) = st.tabs.get_mut(tab_id) {
                            tab.blocked_count = count;
                        }
                    }
                    BrowserEvent::NewTabRequested {
                        url,
                        incognito,
                        activate,
                    } => {
                        let id = {
                            let mut st = state.borrow_mut();
                            let id = if let Some(active_id) = st.tabs.active_id() {
                                st.tabs
                                    .create_tab_after(active_id, url.clone(), incognito, activate)
                            } else {
                                st.tabs.create_tab(url.clone(), false, incognito, activate)
                            };
                            if !incognito {
                                st.persist_session();
                            }
                            id
                        };
                        let xid = extract_xid(&viewport);
                        let mut host = cef_host.borrow_mut();
                        if is_blank_or_internal(&url) {
                            if activate {
                                host.set_active_tab(id);
                                host.release_focus_to_gtk(xid);
                            }
                        } else {
                            host.ensure_browser_with_visibility(id, &url, incognito, xid, activate);
                            if activate {
                                host.set_active_tab(id);
                                host.focus_browser(id);
                            } else {
                                bg_pulse_tabs.borrow_mut().insert(id);
                            }
                        }
                        need_rebuild = true;
                    }
                    BrowserEvent::CopyToClipboard { text } => {
                        if let Some(display) = gtk::gdk::Display::default() {
                            display.clipboard().set_text(&text);
                        }
                    }
                    BrowserEvent::DownloadPromptRequested {
                        download_key,
                        url,
                        suggested_name,
                        default_dir,
                        mime_type,
                        total_bytes,
                        is_dangerous,
                    } => {
                        let xid = extract_xid(&viewport);
                        cef_host.borrow().release_focus_to_gtk(xid);

                        let default_dir_buf = if default_dir.trim().is_empty() {
                            state.borrow().config.resolved_download_dir()
                        } else {
                            std::path::PathBuf::from(&default_dir)
                        };
                        let st_dlg = state.clone();
                        let host_ask = cef_host.clone();
                        let st_reg = state.clone();
                        let dl_ids_reg = download_ids.clone();
                        let dl_prog_reg = dl_prog_map.clone();
                        let pend_sizes_reg = pending_prompt_sizes.clone();
                        let hdr_btn_reg = hdr_dl_btn.clone();
                        let hdr_bar_reg = hdr_dl_bar.clone();
                        let hdr_badge_reg = hdr_dl_badge.clone();
                        let side_btn_reg = side_dl_btn.clone();
                        let shut_reg = shut_pump.clone();
                        let ref_dl_reg = refresh_dl.clone();
                        let url_reg = url.clone();
                        dialogs::show_download_confirm_dialog(
                            &win_w,
                            st_dlg,
                            dialogs::DownloadPromptInfo {
                                url,
                                suggested_name,
                                default_dir: default_dir_buf,
                                mime_type,
                                total_bytes,
                                is_dangerous,
                            },
                            Rc::new(move |enabled| {
                                host_ask.borrow().set_ask_before_download(enabled);
                            }),
                            Rc::new(move |decision| match decision {
                                Some(dec) => {
                                    let cached =
                                        pend_sizes_reg.borrow_mut().remove(&download_key);
                                    let (got_init, tot_init) = cached
                                        .map(|(g, t)| (g.max(0), t.max(total_bytes)))
                                        .unwrap_or((0, total_bytes));
                                    if crate::cef_host::confirm_pending_download(
                                        download_key,
                                        &dec.target_path,
                                    ) && let Ok(db_id) = st_reg
                                        .borrow()
                                        .storage
                                        .add_download(&url_reg, &dec.target_path, tot_init)
                                    {
                                        dl_ids_reg.borrow_mut().insert(
                                            download_key,
                                            (db_id, dec.target_path, dec.open_pdf_in_tab),
                                        );
                                        dl_prog_reg
                                            .borrow_mut()
                                            .insert(download_key, (got_init, tot_init.max(0)));
                                        let active_count = dl_prog_reg.borrow().len();
                                        hdr_btn_reg.remove_css_class("klyro-dl-done");
                                        hdr_btn_reg.add_css_class("klyro-dl-active");
                                        hdr_btn_reg.add_css_class("klyro-dl-start");
                                        side_btn_reg.remove_css_class("klyro-dl-done");
                                        side_btn_reg.add_css_class("klyro-dl-active");
                                        header_dl_badge_update(&hdr_badge_reg, active_count);
                                        hdr_bar_reg.set_visible(true);
                                        hdr_bar_reg.pulse();
                                        hdr_btn_reg.set_tooltip_text(Some(&format!(
                                            "Baixando {active_count} arquivo(s)… (Ctrl+J)"
                                        )));
                                        let hdr_pop = hdr_btn_reg.clone();
                                        let shut_pop = shut_reg.clone();
                                        gtk::glib::timeout_add_local_once(
                                            Duration::from_millis(900),
                                            move || {
                                                if !shut_pop.get() {
                                                    hdr_pop.remove_css_class("klyro-dl-start");
                                                }
                                            },
                                        );
                                        ref_dl_reg();
                                    }
                                }
                                None => {
                                    pend_sizes_reg.borrow_mut().remove(&download_key);
                                    crate::cef_host::cancel_pending_download(download_key);
                                }
                            }),
                        );
                    }
                    BrowserEvent::DownloadStarted {
                        download_key,
                        url,
                        suggested_name,
                        file_path,
                        mime_type,
                        total_bytes,
                    } => {
                        let resolved_path = if file_path.is_empty() {
                            state
                                .borrow()
                                .config
                                .resolved_download_dir()
                                .join(&suggested_name)
                                .display()
                                .to_string()
                        } else {
                            file_path
                        };
                        let is_pdf = mime_type.eq_ignore_ascii_case("application/pdf")
                            || resolved_path.to_ascii_lowercase().ends_with(".pdf");
                        if let Ok(db_id) =
                            state
                                .borrow()
                                .storage
                                .add_download(&url, &resolved_path, total_bytes)
                        {
                            download_ids
                                .borrow_mut()
                                .insert(download_key, (db_id, resolved_path, is_pdf));
                            dl_prog_map
                                .borrow_mut()
                                .insert(download_key, (0, total_bytes.max(0)));
                            let active_count = dl_prog_map.borrow().len();
                            hdr_dl_btn.remove_css_class("klyro-dl-done");
                            hdr_dl_btn.add_css_class("klyro-dl-active");
                            hdr_dl_btn.add_css_class("klyro-dl-start");
                            side_dl_btn.remove_css_class("klyro-dl-done");
                            side_dl_btn.add_css_class("klyro-dl-active");
                            header_dl_badge_update(&hdr_dl_badge, active_count);
                            hdr_dl_bar.set_visible(true);
                            hdr_dl_bar.pulse();
                            hdr_dl_btn.set_tooltip_text(Some(&format!(
                                "Baixando {active_count} arquivo(s)… (Ctrl+J)"
                            )));
                            let hdr_pop = hdr_dl_btn.clone();
                            let shut_pop = shut_pump.clone();
                            gtk::glib::timeout_add_local_once(Duration::from_millis(900), move || {
                                if !shut_pop.get() {
                                    hdr_pop.remove_css_class("klyro-dl-start");
                                }
                            });
                            refresh_dl();
                        }
                    }
                    BrowserEvent::DownloadUpdated {
                        download_key,
                        received_bytes,
                        total_bytes,
                        completed,
                        cancelled,
                        failed,
                    } => {
                        let entry = download_ids.borrow().get(&download_key).cloned();
                        if let Some((db_id, file_path, is_pdf)) = entry {
                            let status = if cancelled {
                                klyro_core::DownloadStatus::Cancelled
                            } else if failed {
                                klyro_core::DownloadStatus::Failed
                            } else if completed {
                                klyro_core::DownloadStatus::Completed
                            } else {
                                klyro_core::DownloadStatus::InProgress
                            };
                            let _ = state.borrow().storage.update_download(
                                db_id,
                                received_bytes,
                                total_bytes,
                                status,
                            );
                            let finished = completed || cancelled || failed;
                            if finished {
                                download_ids.borrow_mut().remove(&download_key);
                                dl_prog_map.borrow_mut().remove(&download_key);
                                if completed && !cancelled && !failed && is_pdf {
                                    // Abre PDFs automaticamente em nova aba (funciona inclusive para
                                    // PDFs gerados via POST/attachment como histórico e declaração do SIGAA).
                                    let uri = gtk::gio::File::for_path(&file_path).uri();
                                    let open_fn = open_ext_dl.clone();
                                    let uri_s = uri.to_string();
                                    gtk::glib::idle_add_local_once(move || open_fn(uri_s));
                                }
                            } else {
                                dl_prog_map
                                    .borrow_mut()
                                    .insert(download_key, (received_bytes.max(0), total_bytes.max(0)));
                            }

                            let (active_count, got_sum, tot_sum, all_known) = {
                                let m = dl_prog_map.borrow();
                                let mut got = 0i64;
                                let mut tot = 0i64;
                                let mut known = !m.is_empty();
                                for &(r, t) in m.values() {
                                    got = got.saturating_add(r);
                                    if t > 0 {
                                        tot = tot.saturating_add(t);
                                    } else {
                                        known = false;
                                    }
                                }
                                (m.len(), got, tot, known)
                            };
                            header_dl_badge_update(&hdr_dl_badge, active_count);
                            if active_count > 0 {
                                hdr_dl_btn.add_css_class("klyro-dl-active");
                                side_dl_btn.add_css_class("klyro-dl-active");
                                hdr_dl_bar.set_visible(true);
                                if all_known && tot_sum > 0 {
                                    let frac = (got_sum as f64 / tot_sum as f64).clamp(0.0, 1.0);
                                    hdr_dl_bar.set_fraction(frac);
                                    hdr_dl_btn.set_tooltip_text(Some(&format!(
                                        "Baixando {active_count} arquivo(s) — {}% (Ctrl+J)",
                                        (frac * 100.0).round() as u32
                                    )));
                                } else {
                                    hdr_dl_bar.pulse();
                                    hdr_dl_btn.set_tooltip_text(Some(&format!(
                                        "Baixando {active_count} arquivo(s)… (Ctrl+J)"
                                    )));
                                }
                            } else {
                                hdr_dl_btn.remove_css_class("klyro-dl-active");
                                hdr_dl_btn.remove_css_class("klyro-dl-start");
                                side_dl_btn.remove_css_class("klyro-dl-active");
                                hdr_dl_bar.set_visible(false);
                                if completed && !cancelled && !failed {
                                    let done_gen = dl_done_gen.get().wrapping_add(1);
                                    dl_done_gen.set(done_gen);
                                    hdr_dl_btn.add_css_class("klyro-dl-done");
                                    side_dl_btn.add_css_class("klyro-dl-done");
                                    hdr_dl_btn.set_tooltip_text(Some("Download concluído! (Ctrl+J)"));
                                    let hdr_d = hdr_dl_btn.clone();
                                    let side_d = side_dl_btn.clone();
                                    let gen_c = dl_done_gen.clone();
                                    let shut_d = shut_pump.clone();
                                    gtk::glib::timeout_add_local_once(
                                        Duration::from_millis(2600),
                                        move || {
                                            if !shut_d.get() && gen_c.get() == done_gen {
                                                hdr_d.remove_css_class("klyro-dl-done");
                                                side_d.remove_css_class("klyro-dl-done");
                                                hdr_d.set_tooltip_text(Some("Downloads (Ctrl+J)"));
                                            }
                                        },
                                    );
                                } else if failed {
                                    hdr_dl_btn.set_tooltip_text(Some("Falha no download (Ctrl+J)"));
                                } else {
                                    hdr_dl_btn.set_tooltip_text(Some("Downloads (Ctrl+J)"));
                                }
                            }
                            refresh_dl();
                        } else if cancelled || failed {
                            pending_prompt_sizes.borrow_mut().remove(&download_key);
                        } else {
                            pending_prompt_sizes
                                .borrow_mut()
                                .insert(download_key, (received_bytes.max(0), total_bytes.max(0)));
                        }
                    }
                    BrowserEvent::CredentialsSubmitted {
                        origin,
                        username,
                        password,
                    } => {
                        if let Ok(vault) = state.borrow_mut().ensure_vault() {
                            let _ = vault.upsert(&origin, &username, &password, "");
                        }
                    }
                    BrowserEvent::FileDialogRequested {
                        request_id,
                        kind,
                        title,
                        default_path,
                        accept_filters,
                    } => {
                        let fallback_title = match kind {
                            FileDialogKind::Open => "Selecionar arquivo",
                            FileDialogKind::OpenMultiple => "Selecionar arquivos",
                            FileDialogKind::OpenFolder => "Selecionar pasta",
                            FileDialogKind::Save => "Salvar arquivo",
                        };
                        let dialog_title = if title.trim().is_empty() {
                            fallback_title
                        } else {
                            title.as_str()
                        };
                        let dialog = gtk::FileDialog::builder()
                            .title(dialog_title)
                            .modal(true)
                            .build();
                        if !accept_filters.is_empty() && kind != FileDialogKind::OpenFolder {
                            let store = gtk::gio::ListStore::new::<gtk::FileFilter>();
                            let accepted = gtk::FileFilter::new();
                            accepted.set_name(Some("Arquivos aceitos"));
                            let mut has_rule = false;
                            for f in &accept_filters {
                                let t = f.trim();
                                if let Some(ext) = t.strip_prefix('.') {
                                    if !ext.is_empty() {
                                        accepted.add_suffix(ext);
                                        has_rule = true;
                                    }
                                } else if t.contains('/') {
                                    accepted.add_mime_type(t);
                                    has_rule = true;
                                }
                            }
                            if has_rule {
                                store.append(&accepted);
                            }
                            let all = gtk::FileFilter::new();
                            all.set_name(Some("Todos os arquivos"));
                            all.add_pattern("*");
                            store.append(&all);
                            dialog.set_filters(Some(&store));
                            if has_rule {
                                dialog.set_default_filter(Some(&accepted));
                            } else {
                                dialog.set_default_filter(Some(&all));
                            }
                        }
                        if kind == FileDialogKind::Save && !default_path.trim().is_empty() {
                            let name = std::path::Path::new(&default_path)
                                .file_name()
                                .and_then(|n| n.to_str())
                                .unwrap_or(default_path.as_str());
                            dialog.set_initial_name(Some(name));
                        }
                        let host_fd = cef_host.clone();
                        match kind {
                            FileDialogKind::Open => {
                                dialog.open(
                                    Some(&win_w),
                                    gtk::gio::Cancellable::NONE,
                                    move |res| {
                                        let paths = res
                                            .ok()
                                            .and_then(|f| f.path())
                                            .map(|p| vec![p.to_string_lossy().to_string()]);
                                        host_fd.borrow().respond_file_dialog(request_id, paths);
                                    },
                                );
                            }
                            FileDialogKind::OpenMultiple => {
                                dialog.open_multiple(
                                    Some(&win_w),
                                    gtk::gio::Cancellable::NONE,
                                    move |res| {
                                        let paths = res.ok().map(|model| {
                                            let mut out = Vec::new();
                                            for i in 0..model.n_items() {
                                                if let Some(obj) = model.item(i)
                                                    && let Ok(file) =
                                                        obj.downcast::<gtk::gio::File>()
                                                    && let Some(p) = file.path()
                                                {
                                                    out.push(p.to_string_lossy().to_string());
                                                }
                                            }
                                            out
                                        });
                                        host_fd.borrow().respond_file_dialog(request_id, paths);
                                    },
                                );
                            }
                            FileDialogKind::OpenFolder => {
                                dialog.select_folder(
                                    Some(&win_w),
                                    gtk::gio::Cancellable::NONE,
                                    move |res| {
                                        let paths = res
                                            .ok()
                                            .and_then(|f| f.path())
                                            .map(|p| vec![p.to_string_lossy().to_string()]);
                                        host_fd.borrow().respond_file_dialog(request_id, paths);
                                    },
                                );
                            }
                            FileDialogKind::Save => {
                                dialog.save(
                                    Some(&win_w),
                                    gtk::gio::Cancellable::NONE,
                                    move |res| {
                                        let paths = res
                                            .ok()
                                            .and_then(|f| f.path())
                                            .map(|p| vec![p.to_string_lossy().to_string()]);
                                        host_fd.borrow().respond_file_dialog(request_id, paths);
                                    },
                                );
                            }
                        }
                    }
                    BrowserEvent::PermissionRequested {
                        request_id,
                        origin,
                        permissions,
                    } => {
                        let dedup_key = format!("{origin}|{}", permissions.join(","));
                        if !perm_origins_pump.borrow_mut().insert(dedup_key.clone()) {
                            cef_host.borrow().respond_permission(request_id, false);
                            continue;
                        }
                        let can_persist = !origin.is_empty();
                        let perm_labels: Vec<&str> = permissions
                            .iter()
                            .map(|p| match p.as_str() {
                                "mic" => "Microfone",
                                "camera" => "Câmera",
                                "screen" => "Tela",
                                "notifications" => "Notificações",
                                "geolocation" => "Localização",
                                other => other,
                            })
                            .collect();
                        let perm_text = perm_labels.join(" e ");

                        cef_host
                            .borrow()
                            .release_focus_to_gtk(extract_xid(&viewport));

                        let dlg = adw::Window::builder()
                            .transient_for(&win_w)
                            .modal(false)
                            .title("Permissão solicitada — Klyro")
                            .default_width(px(400, ui_scale))
                            .resizable(false)
                            .build();
                        let root_p = gtk::Box::new(gtk::Orientation::Vertical, 0);
                        root_p.append(&adw::HeaderBar::new());
                        let body_p = gtk::Box::new(gtk::Orientation::Vertical, 12);
                        body_p.set_margin_top(14);
                        body_p.set_margin_bottom(14);
                        body_p.set_margin_start(16);
                        body_p.set_margin_end(16);

                        let msg = gtk::Label::builder()
                            .label(format!(
                                "O site \"{origin}\" quer usar: {perm_text}."
                            ))
                            .wrap(true)
                            .xalign(0.0)
                            .build();
                        body_p.append(&msg);

                        let actions = gtk::Box::new(gtk::Orientation::Horizontal, 8);
                        actions.set_halign(gtk::Align::End);
                        let deny_btn = gtk::Button::with_label("Bloquear");
                        let once_btn = gtk::Button::with_label("Permitir desta vez");
                        let always_btn = gtk::Button::with_label("Sempre permitir");
                        always_btn.add_css_class("suggested-action");
                        always_btn.set_visible(can_persist);
                        actions.append(&deny_btn);
                        actions.append(&once_btn);
                        actions.append(&always_btn);
                        body_p.append(&actions);
                        root_p.append(&body_p);
                        dlg.set_content(Some(&root_p));

                        let answered = Rc::new(Cell::new(false));
                        {
                            let h = cef_host.clone();
                            let d = dlg.clone();
                            let ans = answered.clone();
                            deny_btn.connect_clicked(move |_| {
                                ans.set(true);
                                h.borrow().respond_permission(request_id, false);
                                d.close();
                            });
                        }
                        {
                            let h = cef_host.clone();
                            let d = dlg.clone();
                            let ans = answered.clone();
                            once_btn.connect_clicked(move |_| {
                                ans.set(true);
                                h.borrow().respond_permission(request_id, true);
                                d.close();
                            });
                        }
                        {
                            let st_c = state.clone();
                            let h = cef_host.clone();
                            let d = dlg.clone();
                            let ans = answered.clone();
                            let orig_c = origin.clone();
                            let perms_c = permissions.clone();
                            always_btn.connect_clicked(move |_| {
                                ans.set(true);
                                {
                                    let mut st = st_c.borrow_mut();
                                    for p in &perms_c {
                                        st.config.set_site_permission(&orig_c, p, true);
                                    }
                                    st.persist_config();
                                }
                                let host_b = h.borrow();
                                for p in &perms_c {
                                    host_b.set_site_permission(&orig_c, p, true);
                                }
                                host_b.respond_permission(request_id, true);
                                d.close();
                            });
                        }
                        {
                            let h = cef_host.clone();
                            let ans = answered.clone();
                            let po = perm_origins_pump.clone();
                            let dk = dedup_key.clone();
                            dlg.connect_close_request(move |_| {
                                po.borrow_mut().remove(&dk);
                                if !ans.get() {
                                    h.borrow().respond_permission(request_id, false);
                                }
                                gtk::glib::Propagation::Proceed
                            });
                        }
                        dlg.present();
                    }
                    BrowserEvent::BrowserClosed { tab_id } => {
                        {
                            let mut st = state.borrow_mut();
                            st.tabs.close_tab(tab_id);
                            if st.tabs.tabs().is_empty() {
                                let home = st.config.home_url.clone();
                                st.tabs.create_tab(home, false, false, true);
                            }
                            st.persist_session();
                        }
                        let mut h = cef_host.borrow_mut();
                        ensure_active_tab_browser(&state, &mut h, &viewport);
                        drop(h);
                        need_rebuild = true;
                    }
                    BrowserEvent::BrowserFocused => {
                        release_url_pump();
                    }
                }
            }
            if need_rebuild {
                rebuild();
            } else {
                refresh();
            }
            {
                let st = state.borrow();
                let audible = st.tabs.tabs().iter().find(|t| t.is_audible);
                if let Some(t) = audible {
                    last_media_tab.set(Some(t.id));
                    mpris.update(
                        true,
                        true,
                        t.id,
                        &t.title,
                        &t.url,
                        t.favicon_url.as_deref(),
                    );
                } else if let Some(tid) = last_media_tab.get().and_then(|id| st.tabs.get(id)) {
                    mpris.update(
                        false,
                        true,
                        tid.id,
                        &tid.title,
                        &tid.url,
                        tid.favicon_url.as_deref(),
                    );
                } else {
                    last_media_tab.set(None);
                    mpris.update(false, false, 0, "", "", None);
                }
            }
            gtk::glib::ControlFlow::Continue
        });
    }

    // Salva sessão, cancela timers e encerra CEF ao fechar a janela.
    {
        let state = state.clone();
        let cef_host = cef_host.clone();
        let shut = shutting_down.clone();
        window.connect_close_request(move |_| {
            shut.set(true);
            state.borrow().persist_session();
            cef_host.borrow_mut().shutdown();
            gtk::glib::Propagation::Proceed
        });
    }

    rebuild_tabs();
    window.present();

    #[cfg(feature = "cef-backend")]
    {
        let state = state.clone();
        let cef_host = cef_host.clone();
        let viewport = viewport.clone();
        let sync_bounds = sync_viewport_bounds.clone();
        let open_ext = open_external_url.clone();
        gtk::glib::idle_add_local_once(move || {
            sync_bounds();
            if initial_urls.is_empty() {
                let mut host = cef_host.borrow_mut();
                ensure_active_tab_browser(&state, &mut host, &viewport);
            } else {
                for url in initial_urls {
                    open_ext(url);
                }
            }
        });
    }
    #[cfg(not(feature = "cef-backend"))]
    {
        for url in initial_urls {
            open_external_url(url);
        }
    }

    ExternalOpenHandle {
        window,
        open_url: open_external_url,
    }
}
