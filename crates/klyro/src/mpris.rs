use gtk::gio;
use gtk::glib;
use gtk::prelude::*;
use std::cell::RefCell;
use std::rc::Rc;

const MPRIS_XML: &str = r#"
<node>
  <interface name="org.mpris.MediaPlayer2">
    <method name="Raise"/>
    <method name="Quit"/>
    <property name="CanQuit" type="b" access="read"/>
    <property name="CanRaise" type="b" access="read"/>
    <property name="HasTrackList" type="b" access="read"/>
    <property name="Identity" type="s" access="read"/>
    <property name="DesktopEntry" type="s" access="read"/>
    <property name="SupportedUriSchemes" type="as" access="read"/>
    <property name="SupportedMimeTypes" type="as" access="read"/>
  </interface>
  <interface name="org.mpris.MediaPlayer2.Player">
    <method name="Next"/>
    <method name="Previous"/>
    <method name="Pause"/>
    <method name="PlayPause"/>
    <method name="Stop"/>
    <method name="Play"/>
    <property name="PlaybackStatus" type="s" access="read"/>
    <property name="Metadata" type="a{sv}" access="read"/>
    <property name="Volume" type="d" access="readwrite"/>
    <property name="Rate" type="d" access="readwrite"/>
    <property name="MinimumRate" type="d" access="read"/>
    <property name="MaximumRate" type="d" access="read"/>
    <property name="Position" type="x" access="read"/>
    <property name="CanGoNext" type="b" access="read"/>
    <property name="CanGoPrevious" type="b" access="read"/>
    <property name="CanPlay" type="b" access="read"/>
    <property name="CanPause" type="b" access="read"/>
    <property name="CanSeek" type="b" access="read"/>
    <property name="CanControl" type="b" access="read"/>
  </interface>
</node>
"#;

#[derive(Clone, PartialEq, Eq)]
struct MprisSnapshot {
    status: &'static str,
    title: String,
    url: String,
    art_url: String,
    track_id: String,
}

impl Default for MprisSnapshot {
    fn default() -> Self {
        Self {
            status: "Stopped",
            title: String::new(),
            url: String::new(),
            art_url: default_art_url().to_string(),
            track_id: "/br/klyro/Browser/track/0".to_string(),
        }
    }
}

/// Serviço MPRIS2 nativo via `gio::DBusConnection` para exibir o ícone e nome do
/// **Klyro** no controle de mídia do KDE Plasma (substituindo o MPRIS genérico do Chromium).
#[derive(Clone)]
pub struct MprisHandle {
    inner: Rc<RefCell<MprisInner>>,
}

struct MprisInner {
    snapshot: MprisSnapshot,
    conn: Option<gio::DBusConnection>,
    _owner_id: Option<gio::OwnerId>,
}

fn default_art_url() -> &'static str {
    static ART: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    ART.get_or_init(|| {
        let base = std::env::var_os("XDG_DATA_HOME")
            .map(std::path::PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".local/share")));
        if let Some(p) = base {
            let icon = p.join("icons/hicolor/128x128/apps/br.klyro.Browser.png");
            if icon.is_file() {
                return format!("file://{}", icon.display());
            }
        }
        String::new()
    })
}

fn artist_from_url(url: &str) -> &'static str {
    if url.contains("youtube.com") || url.contains("youtu.be") {
        "YouTube"
    } else if url.contains("twitch.tv") {
        "Twitch"
    } else if url.contains("spotify.com") {
        "Spotify"
    } else if url.contains("soundcloud.com") {
        "SoundCloud"
    } else {
        "Klyro"
    }
}

fn youtube_video_id(url: &str) -> Option<&str> {
    if let Some(rest) = url.split("v=").nth(1) {
        let id = rest.split(['&', '#', '/']).next().unwrap_or("");
        if id.len() == 11 {
            return Some(id);
        }
    }
    for prefix in ["youtu.be/", "/shorts/", "/live/", "/embed/"] {
        if let Some(rest) = url.split(prefix).nth(1) {
            let id = rest.split(['?', '&', '#', '/']).next().unwrap_or("");
            if id.len() == 11 {
                return Some(id);
            }
        }
    }
    None
}

fn resolve_art_url(has_media: bool, url: &str, favicon_url: Option<&str>) -> String {
    if has_media {
        if (url.contains("youtube.com") || url.contains("youtu.be"))
            && let Some(vid) = youtube_video_id(url)
        {
            return format!("https://i.ytimg.com/vi/{vid}/hqdefault.jpg");
        }
        if let Some(fav) = favicon_url
            && !fav.is_empty()
        {
            return fav.to_string();
        }
    }
    default_art_url().to_string()
}

fn metadata_variant(snap: &MprisSnapshot) -> glib::Variant {
    let dict = glib::VariantDict::new(None);
    if let Ok(path) = glib::variant::ObjectPath::try_from(snap.track_id.as_str()) {
        dict.insert("mpris:trackid", path);
    }
    if !snap.title.is_empty() {
        let clean_title = snap
            .title
            .strip_suffix(" - YouTube")
            .unwrap_or(snap.title.as_str());
        dict.insert("xesam:title", clean_title);
        dict.insert("xesam:artist", vec![artist_from_url(&snap.url)]);
    }
    if !snap.url.is_empty() {
        dict.insert("xesam:url", snap.url.as_str());
    }
    if !snap.art_url.is_empty() {
        dict.insert("mpris:artUrl", snap.art_url.as_str());
    }
    dict.end()
}

fn emit_player_properties(conn: &gio::DBusConnection, snap: &MprisSnapshot) {
    let changed = glib::VariantDict::new(None);
    changed.insert("PlaybackStatus", snap.status);
    changed.insert_value("Metadata", &metadata_variant(snap));
    let invalidated: [&str; 0] = [];
    // `tuple_from_iter` mantém `changed.end()` como `a{sv}` direto (assinatura `(sa{sv}as)`),
    // evitando encapsulamento extra em `v` que faria o QtDBus/Plasma ignorar o sinal.
    let params = glib::Variant::tuple_from_iter([
        "org.mpris.MediaPlayer2.Player".to_variant(),
        changed.end(),
        invalidated.as_slice().to_variant(),
    ]);
    let _ = conn.emit_signal(
        None,
        "/org/mpris/MediaPlayer2",
        "org.freedesktop.DBus.Properties",
        "PropertiesChanged",
        Some(&params),
    );
}

impl MprisHandle {
    pub fn register<F>(window: &adw::ApplicationWindow, on_action: F) -> Self
    where
        F: Fn(&str) + 'static,
    {
        let inner = Rc::new(RefCell::new(MprisInner {
            snapshot: MprisSnapshot::default(),
            conn: None,
            _owner_id: None,
        }));
        let Ok(node_info) = gio::DBusNodeInfo::for_xml(MPRIS_XML) else {
            return Self { inner };
        };
        let Some(root_iface) = node_info.lookup_interface("org.mpris.MediaPlayer2") else {
            return Self { inner };
        };
        let Some(player_iface) = node_info.lookup_interface("org.mpris.MediaPlayer2.Player") else {
            return Self { inner };
        };

        let on_action = Rc::new(on_action);
        let win_weak = window.downgrade();
        let inner_acquired = inner.clone();
        let bus_name = format!("org.mpris.MediaPlayer2.klyro.instance{}", std::process::id());

        let owner_id = gio::bus_own_name(
            gio::BusType::Session,
            &bus_name,
            gio::BusNameOwnerFlags::NONE,
            move |conn, _name| {
                inner_acquired.borrow_mut().conn = Some(conn.clone());

                let win_c = win_weak.clone();
                let _ = conn
                    .register_object("/org/mpris/MediaPlayer2", &root_iface)
                    .method_call(move |_conn, _sender, _path, _iface, method, _params, inv| {
                        if method == "Raise"
                            && let Some(w) = win_c.upgrade()
                        {
                            w.present();
                        }
                        inv.return_value(None);
                    })
                    .property(|_conn, _sender, _path, _iface, prop| match prop {
                        "CanQuit" | "HasTrackList" => false.to_variant(),
                        "CanRaise" => true.to_variant(),
                        "Identity" => "Klyro".to_variant(),
                        "DesktopEntry" => "br.klyro.Browser".to_variant(),
                        "SupportedUriSchemes" => ["http", "https"].as_slice().to_variant(),
                        "SupportedMimeTypes" => Vec::<String>::new().to_variant(),
                        _ => "".to_variant(),
                    })
                    .build();

                let act_c = on_action.clone();
                let state_call = inner_acquired.clone();
                let state_prop = inner_acquired.clone();
                let _ = conn
                    .register_object("/org/mpris/MediaPlayer2", &player_iface)
                    .method_call(move |_conn, _sender, _path, _iface, method, _params, inv| {
                        let _ = &state_call;
                        act_c(method);
                        inv.return_value(None);
                    })
                    .property(move |_conn, _sender, _path, _iface, prop| {
                        let guard = state_prop.borrow();
                        match prop {
                            "PlaybackStatus" => guard.snapshot.status.to_variant(),
                            "Metadata" => metadata_variant(&guard.snapshot),
                            "Volume" | "Rate" | "MinimumRate" | "MaximumRate" => 1.0f64.to_variant(),
                            "Position" => 0i64.to_variant(),
                            "CanSeek" => false.to_variant(),
                            "CanGoNext" | "CanGoPrevious" | "CanPlay" | "CanPause" | "CanControl" => {
                                true.to_variant()
                            }
                            _ => "".to_variant(),
                        }
                    })
                    .build();

                let initial = inner_acquired.borrow().snapshot.clone();
                if initial.status != "Stopped" || !initial.title.is_empty() {
                    emit_player_properties(&conn, &initial);
                }
            },
            |_conn, _name| {},
            |_conn, _name| {},
        );
        inner.borrow_mut()._owner_id = Some(owner_id);

        Self { inner }
    }

    pub fn update(
        &self,
        is_playing: bool,
        has_media: bool,
        tab_id: u64,
        title: &str,
        url: &str,
        favicon_url: Option<&str>,
    ) {
        let status = if is_playing {
            "Playing"
        } else if has_media {
            "Paused"
        } else {
            "Stopped"
        };
        let next = if has_media {
            MprisSnapshot {
                status,
                title: title.to_string(),
                url: url.to_string(),
                art_url: resolve_art_url(true, url, favicon_url),
                track_id: format!("/br/klyro/Browser/track/{tab_id}"),
            }
        } else {
            MprisSnapshot::default()
        };
        let conn = {
            let mut guard = self.inner.borrow_mut();
            if guard.snapshot == next {
                return;
            }
            guard.snapshot = next.clone();
            guard.conn.clone()
        };
        if let Some(conn) = conn {
            emit_player_properties(&conn, &next);
        }
    }
}
