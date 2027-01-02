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
    <property name="CanGoNext" type="b" access="read"/>
    <property name="CanGoPrevious" type="b" access="read"/>
    <property name="CanPlay" type="b" access="read"/>
    <property name="CanPause" type="b" access="read"/>
    <property name="CanControl" type="b" access="read"/>
  </interface>
</node>
"#;

#[derive(Clone, PartialEq, Eq)]
struct MprisSnapshot {
    status: &'static str,
    title: String,
    url: String,
    track_id: String,
}

impl Default for MprisSnapshot {
    fn default() -> Self {
        Self {
            status: "Stopped",
            title: String::new(),
            url: String::new(),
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

fn metadata_variant(snap: &MprisSnapshot) -> glib::Variant {
    let dict = glib::VariantDict::new(None);
    if let Ok(path) = glib::variant::ObjectPath::try_from(snap.track_id.as_str()) {
        dict.insert("mpris:trackid", path);
    }
    if !snap.title.is_empty() {
        dict.insert("xesam:title", snap.title.as_str());
    }
    if !snap.url.is_empty() {
        dict.insert("xesam:url", snap.url.as_str());
    }
    dict.end()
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
                            "Volume" => 1.0f64.to_variant(),
                            "CanGoNext" | "CanGoPrevious" | "CanPlay" | "CanPause" | "CanControl" => {
                                true.to_variant()
                            }
                            _ => "".to_variant(),
                        }
                    })
                    .build();
            },
            |_conn, _name| {},
            |_conn, _name| {},
        );
        inner.borrow_mut()._owner_id = Some(owner_id);

        Self { inner }
    }

    pub fn update(&self, is_playing: bool, has_media: bool, tab_id: u64, title: &str, url: &str) {
        let status = if is_playing {
            "Playing"
        } else if has_media {
            "Paused"
        } else {
            "Stopped"
        };
        let next = MprisSnapshot {
            status,
            title: title.to_string(),
            url: url.to_string(),
            track_id: format!("/br/klyro/Browser/track/{tab_id}"),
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
            let changed = glib::VariantDict::new(None);
            changed.insert("PlaybackStatus", next.status);
            changed.insert_value("Metadata", &metadata_variant(&next));
            let invalidated: Vec<&str> = Vec::new();
            let params = (
                "org.mpris.MediaPlayer2.Player",
                changed.end(),
                invalidated.as_slice(),
            )
                .to_variant();
            let _ = conn.emit_signal(
                None,
                "/org/mpris/MediaPlayer2",
                "org.freedesktop.DBus.Properties",
                "PropertiesChanged",
                Some(&params),
            );
        }
    }
}
