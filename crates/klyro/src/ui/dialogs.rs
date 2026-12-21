use crate::platform::copy_secret_with_auto_clear;
use crate::ui::state::SharedState;
use adw::prelude::*;
use klyro_core::{
    BitwardenBackend, BitwardenStatus, HistoryClearRange, SearchEngine, ThemeMode,
    bitwarden_get_password, bitwarden_list, bitwarden_lock, bitwarden_status, bitwarden_sync,
    bitwarden_unlock, bitwarden_unlock_with_password, discover_firefox_profiles,
    filter_query_for_url, generate_password, import_bitwarden_into_local_vault,
    import_bookmarks_from_profile, import_entries_into_bitwarden, import_history_from_profile,
    import_passwords_from_csv, import_passwords_from_profile_isolated,
    read_passwords_from_profile_isolated,
};
use std::rc::Rc;

fn make_dialog_window(parent: &adw::ApplicationWindow, title: &str, width: i32, height: i32) -> adw::Window {
    let win = adw::Window::builder()
        .transient_for(parent)
        .modal(true)
        .title(title)
        .default_width(width)
        .default_height(height)
        .build();
    win
}

/// Gerenciador de senhas integrado ao Bitwarden (`rbw`/`bw`) + cofre local KWallet.
pub fn show_passwords_dialog(parent: &adw::ApplicationWindow, state: SharedState) {
    let win = make_dialog_window(parent, "Cofre de Senhas — Klyro", 680, 560);

    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let header = adw::HeaderBar::new();
    let stack = adw::ViewStack::new();
    let switcher = adw::ViewSwitcher::builder().stack(&stack).build();
    header.set_title_widget(Some(&switcher));

    let add_btn = gtk::Button::from_icon_name("list-add-symbolic");
    add_btn.set_tooltip_text(Some("Adicionar credencial no cofre local"));
    header.pack_end(&add_btn);
    root.append(&header);

    // ==================== Aba 1: Bitwarden (nuvem grátis / Vaultwarden) ====================
    let bw_box = gtk::Box::new(gtk::Orientation::Vertical, 10);
    bw_box.set_margin_top(12);
    bw_box.set_margin_bottom(12);
    bw_box.set_margin_start(14);
    bw_box.set_margin_end(14);

    let bw_status_label = gtk::Label::new(Some("Verificando Bitwarden..."));
    bw_status_label.set_xalign(0.0);
    bw_status_label.set_wrap(true);
    bw_status_label.add_css_class("dim-label");
    bw_box.append(&bw_status_label);

    let bw_actions = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    let bw_unlock_btn = gtk::Button::with_label("Desbloquear");
    bw_unlock_btn.add_css_class("suggested-action");
    let bw_lock_btn = gtk::Button::with_label("Bloquear");
    let bw_sync_btn = gtk::Button::with_label("Sincronizar");
    let bw_mirror_btn = gtk::Button::with_label("Copiar p/ cofre local");
    bw_mirror_btn.set_tooltip_text(Some("Salva uma cópia criptografada offline no cofre KWallet"));
    let bw_from_ff_btn = gtk::Button::with_label("Importar do Firefox");
    bw_from_ff_btn.set_tooltip_text(Some(
        "Lê logins.json + key4.db via libnss3 e envia direto para o Bitwarden (CSV temporário em RAM apagado na hora)",
    ));
    bw_actions.append(&bw_unlock_btn);
    bw_actions.append(&bw_lock_btn);
    bw_actions.append(&bw_sync_btn);
    bw_actions.append(&bw_from_ff_btn);
    bw_actions.append(&bw_mirror_btn);
    bw_box.append(&bw_actions);

    let bw_search_row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    let bw_search = gtk::SearchEntry::builder()
        .placeholder_text("Buscar no Bitwarden por site ou usuário...")
        .hexpand(true)
        .build();
    let active_site_filter = state
        .borrow()
        .tabs
        .active_tab()
        .map(|t| filter_query_for_url(&t.url))
        .unwrap_or_default();
    let bw_site_btn = gtk::Button::with_label("Site atual");
    bw_site_btn.set_sensitive(!active_site_filter.is_empty());
    bw_site_btn.set_tooltip_text(Some("Filtrar pelo site da aba aberta"));
    bw_search_row.append(&bw_search);
    bw_search_row.append(&bw_site_btn);
    bw_box.append(&bw_search_row);

    let bw_scroll = gtk::ScrolledWindow::builder()
        .vexpand(true)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .build();
    let bw_list = gtk::ListBox::new();
    bw_list.add_css_class("boxed-list");
    bw_list.set_selection_mode(gtk::SelectionMode::None);
    bw_scroll.set_child(Some(&bw_list));
    bw_box.append(&bw_scroll);

    stack.add_titled(&bw_box, Some("bitwarden"), "Bitwarden");

    // ==================== Aba 2: Cofre Local (KWallet) ====================
    let content = gtk::Box::new(gtk::Orientation::Vertical, 10);
    content.set_margin_top(12);
    content.set_margin_bottom(12);
    content.set_margin_start(14);
    content.set_margin_end(14);

    let status_banner = gtk::Label::new(None);
    status_banner.set_xalign(0.0);
    status_banner.set_wrap(true);
    status_banner.add_css_class("dim-label");
    content.append(&status_banner);

    let search_entry = gtk::SearchEntry::new();
    search_entry.set_placeholder_text(Some("Filtrar por site ou usuário..."));
    content.append(&search_entry);

    let scroll = gtk::ScrolledWindow::builder()
        .vexpand(true)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .build();
    let list_box = gtk::ListBox::new();
    list_box.add_css_class("boxed-list");
    list_box.set_selection_mode(gtk::SelectionMode::None);
    scroll.set_child(Some(&list_box));
    content.append(&scroll);

    stack.add_titled(&content, Some("local"), "Cofre Local (KWallet)");

    root.append(&stack);
    win.set_content(Some(&root));

    let clear_secs_global = state.borrow().config.clipboard_clear_seconds;

    let refresh_bitwarden: Rc<dyn Fn(&str)> = {
        let bw_list = bw_list.clone();
        let bw_status_label = bw_status_label.clone();
        let bw_unlock_btn = bw_unlock_btn.clone();
        let bw_lock_btn = bw_lock_btn.clone();
        let bw_sync_btn = bw_sync_btn.clone();
        let bw_from_ff_btn = bw_from_ff_btn.clone();
        let bw_mirror_btn = bw_mirror_btn.clone();
        Rc::new(move |query: &str| {
            while let Some(child) = bw_list.first_child() {
                bw_list.remove(&child);
            }
            let st = bitwarden_status();
            match st {
                BitwardenStatus::NotInstalled => {
                    bw_status_label.set_text("Cliente Bitwarden (`rbw`) ainda não está instalado neste PC.");
                    bw_unlock_btn.set_sensitive(false);
                    bw_lock_btn.set_sensitive(false);
                    bw_sync_btn.set_sensitive(false);
                    bw_from_ff_btn.set_sensitive(false);
                    bw_mirror_btn.set_sensitive(false);

                    let row1 = adw::ActionRow::builder()
                        .title("1. Instalar o cliente Rust `rbw`")
                        .subtitle("sudo pacman -S rbw")
                        .build();
                    let cp1 = gtk::Button::from_icon_name("edit-copy-symbolic");
                    cp1.add_css_class("flat");
                    cp1.set_tooltip_text(Some("Copiar comando"));
                    cp1.connect_clicked(|b| b.clipboard().set_text("sudo pacman -S rbw"));
                    row1.add_suffix(&cp1);

                    let row2 = adw::ActionRow::builder()
                        .title("2. Conectar na sua conta Bitwarden grátis")
                        .subtitle("rbw config set email SEU_EMAIL && rbw config set pinentry pinentry-qt && rbw login")
                        .build();
                    let cp2 = gtk::Button::from_icon_name("edit-copy-symbolic");
                    cp2.add_css_class("flat");
                    cp2.set_tooltip_text(Some("Copiar comando"));
                    cp2.connect_clicked(|b| {
                        b.clipboard().set_text("rbw config set email SEU_EMAIL && rbw config set pinentry pinentry-qt && rbw login");
                    });
                    row2.add_suffix(&cp2);

                    let row3 = adw::ActionRow::builder()
                        .title("3. Reabrir este cofre")
                        .subtitle("As mesmas senhas do celular, Firefox e PC aparecerão aqui automaticamente.")
                        .build();
                    bw_list.append(&row1);
                    bw_list.append(&row2);
                    bw_list.append(&row3);
                }
                BitwardenStatus::NotConfigured { backend, detail } => {
                    bw_status_label.set_text(&format!(
                        "{} detectado, mas ainda não conectado à sua conta. ({detail})",
                        backend.label()
                    ));
                    bw_unlock_btn.set_sensitive(false);
                    bw_lock_btn.set_sensitive(false);
                    bw_sync_btn.set_sensitive(false);
                    bw_from_ff_btn.set_sensitive(false);
                    bw_mirror_btn.set_sensitive(false);

                    let cmd_hint = match backend {
                        BitwardenBackend::Bw => "bw login",
                        _ => "rbw config set email SEU_EMAIL && rbw config set pinentry pinentry-qt && rbw login",
                    };
                    let row = adw::ActionRow::builder()
                        .title("Conectar conta Bitwarden no terminal (uma única vez)")
                        .subtitle(cmd_hint)
                        .build();
                    let cp = gtk::Button::from_icon_name("edit-copy-symbolic");
                    cp.add_css_class("flat");
                    cp.connect_clicked(move |b| b.clipboard().set_text(cmd_hint));
                    row.add_suffix(&cp);
                    bw_list.append(&row);
                }
                BitwardenStatus::Locked { backend } => {
                    bw_status_label.set_text(&format!(
                        "Bitwarden ({}) está bloqueado — clique em Desbloquear para acessar suas senhas.",
                        backend.label()
                    ));
                    bw_unlock_btn.set_sensitive(true);
                    bw_lock_btn.set_sensitive(false);
                    bw_sync_btn.set_sensitive(false);
                    bw_from_ff_btn.set_sensitive(false);
                    bw_mirror_btn.set_sensitive(false);
                    bw_list.append(
                        &adw::ActionRow::builder()
                            .title("Cofre bloqueado")
                            .subtitle("A janela nativa de senha (pinentry) será aberta ao desbloquear.")
                            .build(),
                    );
                }
                BitwardenStatus::Unlocked { backend } => {
                    bw_status_label.set_text(&format!(
                        "Conectado via {} — carregando senhas...",
                        backend.label()
                    ));
                    bw_unlock_btn.set_sensitive(false);
                    bw_lock_btn.set_sensitive(true);
                    bw_sync_btn.set_sensitive(true);
                    bw_from_ff_btn.set_sensitive(true);
                    bw_mirror_btn.set_sensitive(true);

                    let q_owned = query.to_string();
                    let (tx, rx) = std::sync::mpsc::channel();
                    std::thread::spawn(move || {
                        let _ = tx.send(bitwarden_list(&q_owned));
                    });

                    let list_c = bw_list.clone();
                    let status_c = bw_status_label.clone();
                    gtk::glib::timeout_add_local(std::time::Duration::from_millis(80), move || {
                        match rx.try_recv() {
                            Ok(Ok(entries)) => {
                                while let Some(child) = list_c.first_child() {
                                    list_c.remove(&child);
                                }
                                status_c.set_text(&format!(
                                    "Bitwarden ({}) desbloqueado — {} itens encontrados",
                                    backend.label(),
                                    entries.len()
                                ));
                                if entries.is_empty() {
                                    list_c.append(
                                        &adw::ActionRow::builder()
                                            .title("Nenhum item encontrado")
                                            .subtitle("Tente outro filtro ou clique em Sincronizar.")
                                            .build(),
                                    );
                                    return gtk::glib::ControlFlow::Break;
                                }
                                for entry in entries.into_iter().take(200) {
                                    let subtitle = if entry.folder.is_empty() {
                                        entry.username.clone()
                                    } else {
                                        format!("{} • {}", entry.username, entry.folder)
                                    };
                                    let row = adw::ActionRow::builder()
                                        .title(&entry.name)
                                        .subtitle(&subtitle)
                                        .build();

                                    let copy_user = gtk::Button::from_icon_name("avatar-default-symbolic");
                                    copy_user.add_css_class("flat");
                                    copy_user.set_tooltip_text(Some("Copiar usuário"));
                                    let u = entry.username.clone();
                                    copy_user.connect_clicked(move |btn| btn.clipboard().set_text(&u));

                                    let copy_pw = gtk::Button::from_icon_name("dialog-password-symbolic");
                                    copy_pw.add_css_class("flat");
                                    copy_pw.set_tooltip_text(Some("Copiar senha do Bitwarden (limpeza automática)"));
                                    let id = entry.id.clone();
                                    let status_pw = status_c.clone();
                                    copy_pw.connect_clicked(move |btn| {
                                        let (ptx, prx) = std::sync::mpsc::channel();
                                        let id_bg = id.clone();
                                        std::thread::spawn(move || {
                                            let _ = ptx.send(bitwarden_get_password(&id_bg));
                                        });
                                        let btn_cb = btn.clone();
                                        let st_cb = status_pw.clone();
                                        gtk::glib::timeout_add_local(
                                            std::time::Duration::from_millis(60),
                                            move || match prx.try_recv() {
                                                Ok(Ok(pw)) => {
                                                    copy_secret_with_auto_clear(
                                                        &btn_cb,
                                                        &pw,
                                                        clear_secs_global,
                                                    );
                                                    st_cb.set_text(&format!(
                                                        "Senha copiada (será limpa em {clear_secs_global}s)."
                                                    ));
                                                    gtk::glib::ControlFlow::Break
                                                }
                                                Ok(Err(err)) => {
                                                    st_cb.set_text(&format!("Erro ao ler senha: {err}"));
                                                    gtk::glib::ControlFlow::Break
                                                }
                                                Err(std::sync::mpsc::TryRecvError::Empty) => {
                                                    gtk::glib::ControlFlow::Continue
                                                }
                                                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                                                    gtk::glib::ControlFlow::Break
                                                }
                                            },
                                        );
                                    });

                                    row.add_suffix(&copy_user);
                                    row.add_suffix(&copy_pw);
                                    list_c.append(&row);
                                }
                                gtk::glib::ControlFlow::Break
                            }
                            Ok(Err(err)) => {
                                status_c.set_text(&format!("Erro ao listar Bitwarden: {err}"));
                                gtk::glib::ControlFlow::Break
                            }
                            Err(std::sync::mpsc::TryRecvError::Empty) => gtk::glib::ControlFlow::Continue,
                            Err(std::sync::mpsc::TryRecvError::Disconnected) => gtk::glib::ControlFlow::Break,
                        }
                    });
                }
            }
        })
    };

    refresh_bitwarden("");

    {
        let rf = refresh_bitwarden.clone();
        bw_search.connect_search_changed(move |e| rf(&e.text()));
    }
    {
        let bw_search = bw_search.clone();
        let site = active_site_filter.clone();
        bw_site_btn.connect_clicked(move |_| {
            bw_search.set_text(&site);
        });
    }
    {
        let rf = refresh_bitwarden.clone();
        let bw_search = bw_search.clone();
        let status_c = bw_status_label.clone();
        let win_parent = win.clone();
        bw_unlock_btn.connect_clicked(move |btn| {
            if BitwardenBackend::detect() == BitwardenBackend::Bw {
                let unlock_win = adw::Window::builder()
                    .transient_for(&win_parent)
                    .modal(true)
                    .title("Desbloquear Bitwarden")
                    .default_width(380)
                    .default_height(170)
                    .build();
                let vbox = gtk::Box::new(gtk::Orientation::Vertical, 0);
                vbox.append(&adw::HeaderBar::new());
                let form = gtk::Box::new(gtk::Orientation::Vertical, 10);
                form.set_margin_top(12);
                form.set_margin_bottom(12);
                form.set_margin_start(14);
                form.set_margin_end(14);
                let pw_entry = gtk::PasswordEntry::builder()
                    .show_peek_icon(true)
                    .placeholder_text("Senha mestra do Bitwarden")
                    .build();
                let ok_btn = gtk::Button::with_label("Desbloquear");
                ok_btn.add_css_class("suggested-action");
                form.append(&gtk::Label::builder().label("A sessão fica apenas em memória (não é gravada em disco).").wrap(true).xalign(0.0).css_classes(["dim-label"]).build());
                form.append(&pw_entry);
                form.append(&ok_btn);
                vbox.append(&form);
                unlock_win.set_content(Some(&vbox));

                let do_unlock: Rc<dyn Fn()> = {
                    let pw_entry = pw_entry.clone();
                    let rf_c = rf.clone();
                    let search_c = bw_search.clone();
                    let st_c = status_c.clone();
                    let btn_c = btn.clone();
                    let uw = unlock_win.clone();
                    Rc::new(move || {
                        let pw = pw_entry.text().to_string();
                        if pw.is_empty() {
                            return;
                        }
                        btn_c.set_sensitive(false);
                        st_c.set_text("Desbloqueando Bitwarden...");
                        uw.close();
                        let (tx, rx) = std::sync::mpsc::channel();
                        std::thread::spawn(move || {
                            let _ = tx.send(bitwarden_unlock_with_password(&pw));
                        });
                        let rf_done = rf_c.clone();
                        let s_done = search_c.clone();
                        let st_done = st_c.clone();
                        let b_done = btn_c.clone();
                        gtk::glib::timeout_add_local(
                            std::time::Duration::from_millis(100),
                            move || match rx.try_recv() {
                                Ok(Ok(())) => {
                                    rf_done(&s_done.text());
                                    gtk::glib::ControlFlow::Break
                                }
                                Ok(Err(err)) => {
                                    st_done.set_text(&format!("Falha ao desbloquear: {err}"));
                                    b_done.set_sensitive(true);
                                    gtk::glib::ControlFlow::Break
                                }
                                Err(std::sync::mpsc::TryRecvError::Empty) => {
                                    gtk::glib::ControlFlow::Continue
                                }
                                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                                    b_done.set_sensitive(true);
                                    gtk::glib::ControlFlow::Break
                                }
                            },
                        );
                    })
                };
                {
                    let f = do_unlock.clone();
                    ok_btn.connect_clicked(move |_| f());
                }
                {
                    let f = do_unlock;
                    pw_entry.connect_activate(move |_| f());
                }
                unlock_win.present();
                pw_entry.grab_focus();
                return;
            }

            btn.set_sensitive(false);
            status_c.set_text("Abrindo desbloqueio do Bitwarden...");
            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let _ = tx.send(bitwarden_unlock());
            });
            let btn_c = btn.clone();
            let rf_c = rf.clone();
            let search_c = bw_search.clone();
            let st_c = status_c.clone();
            gtk::glib::timeout_add_local(std::time::Duration::from_millis(120), move || {
                match rx.try_recv() {
                    Ok(Ok(())) => {
                        rf_c(&search_c.text());
                        gtk::glib::ControlFlow::Break
                    }
                    Ok(Err(err)) => {
                        st_c.set_text(&format!("Falha ao desbloquear: {err}"));
                        btn_c.set_sensitive(true);
                        gtk::glib::ControlFlow::Break
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => gtk::glib::ControlFlow::Continue,
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        btn_c.set_sensitive(true);
                        gtk::glib::ControlFlow::Break
                    }
                }
            });
        });
    }
    {
        let rf = refresh_bitwarden.clone();
        let bw_search = bw_search.clone();
        bw_lock_btn.connect_clicked(move |_| {
            let _ = bitwarden_lock();
            rf(&bw_search.text());
        });
    }
    {
        let rf = refresh_bitwarden.clone();
        let bw_search = bw_search.clone();
        let status_c = bw_status_label.clone();
        bw_sync_btn.connect_clicked(move |btn| {
            btn.set_sensitive(false);
            status_c.set_text("Sincronizando com a nuvem do Bitwarden...");
            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let _ = tx.send(bitwarden_sync());
            });
            let btn_c = btn.clone();
            let rf_c = rf.clone();
            let search_c = bw_search.clone();
            let st_c = status_c.clone();
            gtk::glib::timeout_add_local(std::time::Duration::from_millis(120), move || {
                match rx.try_recv() {
                    Ok(Ok(())) => {
                        btn_c.set_sensitive(true);
                        rf_c(&search_c.text());
                        gtk::glib::ControlFlow::Break
                    }
                    Ok(Err(err)) => {
                        st_c.set_text(&format!("Falha ao sincronizar: {err}"));
                        btn_c.set_sensitive(true);
                        gtk::glib::ControlFlow::Break
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => gtk::glib::ControlFlow::Continue,
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        btn_c.set_sensitive(true);
                        gtk::glib::ControlFlow::Break
                    }
                }
            });
        });
    }
    {
        let bw_from_ff_btn = bw_from_ff_btn.clone();
        let status_c = bw_status_label.clone();
        let rf = refresh_bitwarden.clone();
        let bw_search = bw_search.clone();
        bw_from_ff_btn.connect_clicked(move |btn| {
            let profiles = discover_firefox_profiles();
            let Some(profile) = profiles.into_iter().find(|p| p.has_logins) else {
                status_c.set_text("Nenhum perfil do Firefox com logins.json + key4.db encontrado.");
                return;
            };
            btn.set_sensitive(false);
            status_c.set_text(&format!(
                "Importando senhas do perfil {} direto para o Bitwarden...",
                profile.name
            ));
            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let res = read_passwords_from_profile_isolated(&profile.path, None)
                    .and_then(|entries| import_entries_into_bitwarden(&entries));
                let _ = tx.send(res);
            });
            let btn_c = btn.clone();
            let st_c = status_c.clone();
            let rf_c = rf.clone();
            let search_c = bw_search.clone();
            gtk::glib::timeout_add_local(std::time::Duration::from_millis(150), move || {
                match rx.try_recv() {
                    Ok(Ok(count)) => {
                        btn_c.set_sensitive(true);
                        st_c.set_text(&format!(
                            "Concluído: {count} senhas enviadas do Firefox para o Bitwarden!"
                        ));
                        rf_c(&search_c.text());
                        gtk::glib::ControlFlow::Break
                    }
                    Ok(Err(err)) => {
                        btn_c.set_sensitive(true);
                        st_c.set_text(&format!("Falha na importação: {err:#}"));
                        gtk::glib::ControlFlow::Break
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => gtk::glib::ControlFlow::Continue,
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        btn_c.set_sensitive(true);
                        gtk::glib::ControlFlow::Break
                    }
                }
            });
        });
    }
    {
        let state_m = state.clone();
        let status_c = bw_status_label.clone();
        bw_mirror_btn.connect_clicked(move |_| {
            let mut st = state_m.borrow_mut();
            match st.ensure_vault() {
                Ok(vault) => match import_bitwarden_into_local_vault(vault) {
                    Ok((added, skipped)) => status_c.set_text(&format!(
                        "Backup offline concluído: {added} credenciais copiadas ({skipped} ignoradas)."
                    )),
                    Err(err) => status_c.set_text(&format!("Erro ao copiar para cofre local: {err}")),
                },
                Err(err) => status_c.set_text(&format!("KWallet indisponível: {err}")),
            }
        });
    }

    let populate: Rc<dyn Fn(&str)> = {
        let state = state.clone();
        let list_box = list_box.clone();
        let status_banner = status_banner.clone();
        Rc::new(move |query: &str| {
            while let Some(child) = list_box.first_child() {
                list_box.remove(&child);
            }
            let mut st = state.borrow_mut();
            let clear_secs = st.config.clipboard_clear_seconds;
            match st.ensure_vault() {
                Err(err) => {
                    status_banner.set_text(&format!(
                        "KWallet / Secret Service indisponível: {err}"
                    ));
                    return;
                }
                Ok(vault) => {
                    let total = vault.entries().len();
                    status_banner.set_text(&format!(
                        "Protegido por XChaCha20-Poly1305 + KWallet ({total} credenciais)"
                    ));
                    let matches: Vec<_> = vault.search(query).into_iter().cloned().collect();
                    if matches.is_empty() {
                        let empty = adw::ActionRow::builder()
                            .title("Nenhuma senha encontrada")
                            .subtitle("Adicione uma nova ou importe direto do Firefox.")
                            .build();
                        list_box.append(&empty);
                        return;
                    }
                    for entry in matches {
                        let row = adw::ActionRow::builder()
                            .title(&entry.origin)
                            .subtitle(&entry.username)
                            .build();

                        let copy_user_btn = gtk::Button::from_icon_name("avatar-default-symbolic");
                        copy_user_btn.set_tooltip_text(Some("Copiar usuário"));
                        copy_user_btn.add_css_class("flat");
                        let user_val = entry.username.clone();
                        copy_user_btn.connect_clicked(move |btn| {
                            btn.clipboard().set_text(&user_val);
                        });

                        let copy_pw_btn = gtk::Button::from_icon_name("dialog-password-symbolic");
                        copy_pw_btn.set_tooltip_text(Some("Copiar senha (limpeza automática)"));
                        copy_pw_btn.add_css_class("flat");
                        let pw_val = entry.password.clone();
                        copy_pw_btn.connect_clicked(move |btn| {
                            copy_secret_with_auto_clear(btn, &pw_val, clear_secs);
                        });

                        let del_btn = gtk::Button::from_icon_name("user-trash-symbolic");
                        del_btn.set_tooltip_text(Some("Remover"));
                        del_btn.add_css_class("flat");
                        let id = entry.id.clone();
                        let state_del = state.clone();
                        let row_del = row.clone();
                        let list_del = list_box.clone();
                        del_btn.connect_clicked(move |_| {
                            if let Ok(v) = state_del.borrow_mut().ensure_vault() {
                                let _ = v.remove_by_id(&id);
                            }
                            list_del.remove(&row_del);
                        });

                        row.add_suffix(&copy_user_btn);
                        row.add_suffix(&copy_pw_btn);
                        row.add_suffix(&del_btn);
                        list_box.append(&row);
                    }
                }
            }
        })
    };

    populate("");

    {
        let populate = populate.clone();
        search_entry.connect_search_changed(move |entry| {
            populate(&entry.text());
        });
    }

    {
        let state = state.clone();
        let win_parent = win.clone();
        let populate = populate.clone();
        let search_entry = search_entry.clone();
        add_btn.connect_clicked(move |_| {
            let add_win = adw::Window::builder()
                .transient_for(&win_parent)
                .modal(true)
                .title("Nova credencial")
                .default_width(420)
                .default_height(300)
                .build();
            let vbox = gtk::Box::new(gtk::Orientation::Vertical, 0);
            vbox.append(&adw::HeaderBar::new());

            let form = gtk::Box::new(gtk::Orientation::Vertical, 10);
            form.set_margin_top(12);
            form.set_margin_bottom(12);
            form.set_margin_start(14);
            form.set_margin_end(14);

            let origin_entry = gtk::Entry::builder().placeholder_text("https://exemplo.com").build();
            if let Some(tab) = state.borrow().tabs.active_tab()
                && tab.url.starts_with("http")
            {
                origin_entry.set_text(&tab.url);
            }
            let user_entry = gtk::Entry::builder().placeholder_text("Usuário ou e-mail").build();
            let pw_row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
            let pw_entry = gtk::PasswordEntry::builder().show_peek_icon(true).hexpand(true).build();
            let gen_btn = gtk::Button::with_label("Gerar");
            pw_row.append(&pw_entry);
            pw_row.append(&gen_btn);

            let pw_clone = pw_entry.clone();
            gen_btn.connect_clicked(move |_| {
                pw_clone.set_text(&generate_password(20));
            });

            let save_btn = gtk::Button::with_label("Salvar no cofre");
            save_btn.add_css_class("suggested-action");

            form.append(&gtk::Label::builder().label("Site / Origem").xalign(0.0).build());
            form.append(&origin_entry);
            form.append(&gtk::Label::builder().label("Usuário").xalign(0.0).build());
            form.append(&user_entry);
            form.append(&gtk::Label::builder().label("Senha").xalign(0.0).build());
            form.append(&pw_row);
            form.append(&save_btn);
            vbox.append(&form);
            add_win.set_content(Some(&vbox));

            let state_save = state.clone();
            let populate_save = populate.clone();
            let search_save = search_entry.clone();
            let add_win_close = add_win.clone();
            save_btn.connect_clicked(move |_| {
                let origin = origin_entry.text().to_string();
                let user = user_entry.text().to_string();
                let pass = pw_entry.text().to_string();
                if origin.trim().is_empty() || pass.is_empty() {
                    return;
                }
                if let Ok(v) = state_save.borrow_mut().ensure_vault() {
                    let _ = v.upsert(&origin, &user, &pass, "");
                }
                populate_save(&search_save.text());
                add_win_close.close();
            });
            add_win.present();
        });
    }

    win.present();
}

/// Diálogo de importação do Firefox (perfil direto `logins.json`+`key4.db`+`places.sqlite` e CSV).
pub fn show_firefox_import_dialog(parent: &adw::ApplicationWindow, state: SharedState) {
    let win = make_dialog_window(parent, "Importar do Firefox", 560, 480);

    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
    root.append(&adw::HeaderBar::new());

    let content = gtk::Box::new(gtk::Orientation::Vertical, 12);
    content.set_margin_top(14);
    content.set_margin_bottom(14);
    content.set_margin_start(16);
    content.set_margin_end(16);

    let profiles = discover_firefox_profiles();

    let title = gtk::Label::builder()
        .label("Perfis do Firefox detectados")
        .xalign(0.0)
        .css_classes(["heading"])
        .build();
    content.append(&title);

    let profile_names: Vec<String> = if profiles.is_empty() {
        vec!["Nenhum perfil encontrado".into()]
    } else {
        profiles
            .iter()
            .map(|p| {
                let mut tags = Vec::new();
                if p.has_logins {
                    tags.push("senhas");
                }
                if p.has_places {
                    tags.push("favoritos/histórico");
                }
                format!("{} ({})", p.name, tags.join(", "))
            })
            .collect()
    };
    let model = gtk::StringList::new(&profile_names.iter().map(String::as_str).collect::<Vec<_>>());
    let dropdown = gtk::DropDown::new(Some(model), gtk::Expression::NONE);
    content.append(&dropdown);

    let chk_passwords = gtk::CheckButton::with_label("Importar senhas (via libnss3, seguro mesmo com Firefox aberto)");
    chk_passwords.set_active(true);
    let chk_bookmarks = gtk::CheckButton::with_label("Importar favoritos (places.sqlite)");
    chk_bookmarks.set_active(true);
    let chk_history = gtk::CheckButton::with_label("Importar histórico recente (últimos 500 sites)");
    chk_history.set_active(true);
    content.append(&chk_passwords);
    content.append(&chk_bookmarks);
    content.append(&chk_history);

    let primary_pw_label = gtk::Label::builder()
        .label("Senha principal do Firefox (deixe vazio se não usar):")
        .xalign(0.0)
        .build();
    let primary_pw_entry = gtk::PasswordEntry::builder().show_peek_icon(true).build();
    content.append(&primary_pw_label);
    content.append(&primary_pw_entry);

    let result_label = gtk::Label::builder().xalign(0.0).wrap(true).build();
    content.append(&result_label);

    let actions = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let import_profile_btn = gtk::Button::with_label("Importar perfil selecionado");
    import_profile_btn.add_css_class("suggested-action");
    import_profile_btn.set_sensitive(!profiles.is_empty());

    let import_csv_btn = gtk::Button::with_label("Importar CSV de senhas...");
    actions.append(&import_profile_btn);
    actions.append(&import_csv_btn);
    content.append(&actions);

    root.append(&content);
    win.set_content(Some(&root));

    {
        let state = state.clone();
        let profiles = profiles.clone();
        let dropdown = dropdown.clone();
        let chk_passwords = chk_passwords.clone();
        let chk_bookmarks = chk_bookmarks.clone();
        let chk_history = chk_history.clone();
        let primary_pw_entry = primary_pw_entry.clone();
        let result_label = result_label.clone();

        import_profile_btn.connect_clicked(move |_| {
            let idx = dropdown.selected() as usize;
            let Some(profile) = profiles.get(idx) else {
                return;
            };
            let pw_raw = primary_pw_entry.text().to_string();
            let pw_opt = (!pw_raw.is_empty()).then_some(pw_raw.as_str());
            let mut lines = Vec::new();
            let mut st = state.borrow_mut();

            if chk_passwords.is_active() && profile.has_logins {
                match st.ensure_vault() {
                    Ok(vault) => match import_passwords_from_profile_isolated(vault, &profile.path, pw_opt) {
                        Ok((added, skipped)) => lines.push(format!(
                            "Senhas: {added} importadas, {skipped} duplicadas/ignoradas."
                        )),
                        Err(err) => lines.push(format!("Senhas: erro — {err:#}")),
                    },
                    Err(err) => lines.push(format!("Senhas: KWallet indisponível — {err}")),
                }
            }
            if chk_bookmarks.is_active() && profile.has_places {
                match import_bookmarks_from_profile(&st.storage, &profile.path) {
                    Ok(n) => lines.push(format!("Favoritos: {n} importados.")),
                    Err(err) => lines.push(format!("Favoritos: erro — {err:#}")),
                }
            }
            if chk_history.is_active() && profile.has_places {
                match import_history_from_profile(&st.storage, &profile.path, 500) {
                    Ok(n) => lines.push(format!("Histórico: {n} entradas importadas.")),
                    Err(err) => lines.push(format!("Histórico: erro — {err:#}")),
                }
            }

            if lines.is_empty() {
                result_label.set_text("Nada selecionado para importar.");
            } else {
                result_label.set_text(&lines.join("\n"));
            }
        });
    }

    {
        let state = state.clone();
        let win_clone = win.clone();
        let result_label = result_label.clone();
        import_csv_btn.connect_clicked(move |_| {
            let dialog = gtk::FileDialog::builder()
                .title("Selecionar CSV exportado do Firefox")
                .build();
            let filter = gtk::FileFilter::new();
            filter.add_pattern("*.csv");
            filter.set_name(Some("Arquivos CSV"));
            let filters = gtk::gio::ListStore::new::<gtk::FileFilter>();
            filters.append(&filter);
            dialog.set_filters(Some(&filters));

            let state_cb = state.clone();
            let label_cb = result_label.clone();
            dialog.open(Some(&win_clone), gtk::gio::Cancellable::NONE, move |res| {
                let Ok(file) = res else { return };
                let Some(path) = file.path() else { return };
                let mut st = state_cb.borrow_mut();
                match st.ensure_vault() {
                    Ok(vault) => match import_passwords_from_csv(vault, &path) {
                        Ok((added, skipped)) => label_cb.set_text(&format!(
                            "CSV importado: {added} senhas adicionadas, {skipped} duplicadas/ignoradas."
                        )),
                        Err(err) => label_cb.set_text(&format!("Erro no CSV: {err:#}")),
                    },
                    Err(err) => label_cb.set_text(&format!("KWallet indisponível: {err}")),
                }
            });
        });
    }

    win.present();
}

/// Visão nativa completa de uma aba interna (`klyro://settings`) com sub-abas.
pub struct SettingsTabView {
    pub root: gtk::Widget,
    pub stack: adw::ViewStack,
    pub refresh_all: Rc<dyn Fn()>,
}

/// Constrói o conteúdo da sub-aba **Favoritos** (reutilizável na aba interna e em diálogos).
pub fn build_bookmarks_content(
    state: SharedState,
    open_url: Rc<dyn Fn(String)>,
    on_open_done: Option<Rc<dyn Fn()>>,
) -> (gtk::Widget, Rc<dyn Fn()>) {
    let bm_box = gtk::Box::new(gtk::Orientation::Vertical, 8);
    bm_box.set_margin_top(12);
    bm_box.set_margin_bottom(12);
    bm_box.set_margin_start(14);
    bm_box.set_margin_end(14);

    let bm_search = gtk::SearchEntry::builder()
        .placeholder_text("Buscar favoritos...")
        .build();
    let bm_scroll = gtk::ScrolledWindow::builder().vexpand(true).build();
    let bm_list = gtk::ListBox::new();
    bm_list.add_css_class("boxed-list");
    bm_list.set_selection_mode(gtk::SelectionMode::None);
    bm_scroll.set_child(Some(&bm_list));
    bm_box.append(&bm_search);
    bm_box.append(&bm_scroll);

    let fill_bookmarks: Rc<dyn Fn(&str)> = {
        let state = state.clone();
        let bm_list = bm_list.clone();
        let open_url = open_url.clone();
        let on_done = on_open_done.clone();
        Rc::new(move |q: &str| {
            while let Some(c) = bm_list.first_child() {
                bm_list.remove(&c);
            }
            let items = state.borrow().storage.list_bookmarks(q).unwrap_or_default();
            if items.is_empty() {
                bm_list.append(&adw::ActionRow::builder().title("Nenhum favorito ainda").build());
                return;
            }
            for item in items {
                let title_esc = gtk::glib::markup_escape_text(&item.title);
                let sub_esc =
                    gtk::glib::markup_escape_text(&format!("{} • {}", item.folder, item.url));
                let row = adw::ActionRow::builder()
                    .title(title_esc.as_str())
                    .subtitle(sub_esc.as_str())
                    .activatable(true)
                    .build();
                let url = item.url.clone();
                let open_cb = open_url.clone();
                let done_cb = on_done.clone();
                row.connect_activated(move |_| {
                    open_cb(url.clone());
                    if let Some(d) = done_cb.as_ref() {
                        d();
                    }
                });
                bm_list.append(&row);
            }
        })
    };

    fill_bookmarks("");
    {
        let f = fill_bookmarks.clone();
        bm_search.connect_search_changed(move |e| f(&e.text()));
    }
    let refresh: Rc<dyn Fn()> = {
        let f = fill_bookmarks.clone();
        let s = bm_search.clone();
        Rc::new(move || f(&s.text()))
    };
    (bm_box.upcast(), refresh)
}

fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.0} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

fn clear_dir_files_since(
    dir: &std::path::Path,
    cutoff: Option<std::time::SystemTime>,
    removed: &mut usize,
    freed: &mut u64,
) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if meta.is_dir() {
            clear_dir_files_since(&path, cutoff, removed, freed);
            continue;
        }
        if !meta.is_file() {
            continue;
        }
        if let Some(limit) = cutoff {
            let Ok(modified) = meta.modified() else {
                continue;
            };
            if modified < limit {
                continue;
            }
        }
        let len = meta.len();
        if std::fs::remove_file(&path).is_ok() {
            *removed += 1;
            *freed += len;
        }
    }
}

/// Remove apenas arquivos de cache (CEF/GPU/Service Worker/favicons) preservando cookies, logins e sessão.
fn clear_browser_cache(cache_dir: &std::path::Path, range: HistoryClearRange) -> (usize, u64) {
    let cutoff = match range {
        HistoryClearRange::LastHour => {
            std::time::SystemTime::now().checked_sub(std::time::Duration::from_secs(3600))
        }
        HistoryClearRange::LastWeek => {
            std::time::SystemTime::now().checked_sub(std::time::Duration::from_secs(7 * 86_400))
        }
        HistoryClearRange::AllTime => None,
    };

    let cef = cache_dir.join("cef-cache");
    let def = cef.join("Default");
    let targets = [
        def.join("Cache"),
        def.join("Code Cache"),
        def.join("GPUCache"),
        def.join("DawnGraphiteCache"),
        def.join("DawnWebGPUCache"),
        def.join("Service Worker").join("CacheStorage"),
        def.join("Service Worker").join("ScriptCache"),
        cef.join("GPUPersistentCache"),
        cache_dir.join("favicons"),
    ];

    let mut removed = 0usize;
    let mut freed = 0u64;
    for dir in targets {
        if dir.is_dir() {
            clear_dir_files_since(&dir, cutoff, &mut removed, &mut freed);
        }
    }
    (removed, freed)
}

/// Constrói o conteúdo da sub-aba **Histórico** (reutilizável na aba interna e em diálogos).
pub fn build_history_content(
    state: SharedState,
    open_url: Rc<dyn Fn(String)>,
    on_open_done: Option<Rc<dyn Fn()>>,
) -> (gtk::Widget, Rc<dyn Fn()>) {
    let hist_box = gtk::Box::new(gtk::Orientation::Vertical, 8);
    hist_box.set_margin_top(12);
    hist_box.set_margin_bottom(12);
    hist_box.set_margin_start(14);
    hist_box.set_margin_end(14);

    let hist_search = gtk::SearchEntry::builder()
        .placeholder_text("Buscar histórico...")
        .hexpand(true)
        .build();

    let clean_bar = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let range_lbl = gtk::Label::new(Some("Período:"));
    range_lbl.add_css_class("dim-label");
    let range_model = gtk::StringList::new(&["Última hora", "Última semana", "Desde o início"]);
    let range_dropdown = gtk::DropDown::new(Some(range_model), gtk::Expression::NONE);
    range_dropdown.set_selected(0);

    let clear_spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    clear_spacer.set_hexpand(true);

    let clear_cache_btn = gtk::Button::with_label("Limpar cache");
    clear_cache_btn.set_tooltip_text(Some(
        "Remove arquivos de cache e favicons do período selecionado (mantém cookies e logins)",
    ));
    let clear_hist_btn = gtk::Button::with_label("Limpar histórico");
    clear_hist_btn.add_css_class("destructive-action");
    clear_hist_btn.set_tooltip_text(Some("Apaga o histórico de navegação do período selecionado"));

    clean_bar.append(&range_lbl);
    clean_bar.append(&range_dropdown);
    clean_bar.append(&clear_spacer);
    clean_bar.append(&clear_cache_btn);
    clean_bar.append(&clear_hist_btn);

    let feedback_lbl = gtk::Label::builder()
        .xalign(0.0)
        .wrap(true)
        .visible(false)
        .css_classes(["dim-label"])
        .build();

    let hist_scroll = gtk::ScrolledWindow::builder().vexpand(true).build();
    let hist_list = gtk::ListBox::new();
    hist_list.add_css_class("boxed-list");
    hist_list.set_selection_mode(gtk::SelectionMode::None);
    hist_scroll.set_child(Some(&hist_list));
    hist_box.append(&hist_search);
    hist_box.append(&clean_bar);
    hist_box.append(&feedback_lbl);
    hist_box.append(&hist_scroll);

    let selected_range = |dd: &gtk::DropDown| -> HistoryClearRange {
        match dd.selected() {
            0 => HistoryClearRange::LastHour,
            1 => HistoryClearRange::LastWeek,
            _ => HistoryClearRange::AllTime,
        }
    };

    let fill_history: Rc<dyn Fn(&str)> = {
        let state = state.clone();
        let hist_list = hist_list.clone();
        let open_url = open_url.clone();
        let on_done = on_open_done.clone();
        Rc::new(move |q: &str| {
            while let Some(c) = hist_list.first_child() {
                hist_list.remove(&c);
            }
            let items = state.borrow().storage.list_history(q, 200).unwrap_or_default();
            if items.is_empty() {
                hist_list.append(&adw::ActionRow::builder().title("Histórico vazio").build());
                return;
            }
            for item in items {
                let title = if item.title.is_empty() {
                    &item.url
                } else {
                    &item.title
                };
                let title_esc = gtk::glib::markup_escape_text(title);
                let sub_esc =
                    gtk::glib::markup_escape_text(&format!("{} ({}x)", item.url, item.visit_count));
                let row = adw::ActionRow::builder()
                    .title(title_esc.as_str())
                    .subtitle(sub_esc.as_str())
                    .activatable(true)
                    .build();
                let url = item.url.clone();
                let open_cb = open_url.clone();
                let done_cb = on_done.clone();
                row.connect_activated(move |_| {
                    open_cb(url.clone());
                    if let Some(d) = done_cb.as_ref() {
                        d();
                    }
                });
                hist_list.append(&row);
            }
        })
    };

    fill_history("");
    {
        let f = fill_history.clone();
        hist_search.connect_search_changed(move |e| f(&e.text()));
    }
    {
        let state = state.clone();
        let f = fill_history.clone();
        let s = hist_search.clone();
        let dd = range_dropdown.clone();
        let fb = feedback_lbl.clone();
        clear_hist_btn.connect_clicked(move |_| {
            let range = selected_range(&dd);
            match state.borrow().storage.clear_history_range(range) {
                Ok(n) => {
                    fb.set_text(&format!(
                        "Histórico limpo ({}): {n} entrada(s) removida(s).",
                        range.label()
                    ));
                    fb.set_visible(true);
                }
                Err(err) => {
                    fb.set_text(&format!("Falha ao limpar histórico: {err}"));
                    fb.set_visible(true);
                }
            }
            f(&s.text());
        });
    }
    {
        let state = state.clone();
        let dd = range_dropdown.clone();
        let fb = feedback_lbl.clone();
        clear_cache_btn.connect_clicked(move |btn| {
            let range = selected_range(&dd);
            let cache_dir = state.borrow().paths.cache_dir.clone();
            btn.set_sensitive(false);
            fb.set_text(&format!("Limpando cache ({})...", range.label()));
            fb.set_visible(true);

            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let _ = tx.send(clear_browser_cache(&cache_dir, range));
            });

            let btn_c = btn.clone();
            let fb_c = fb.clone();
            gtk::glib::timeout_add_local(std::time::Duration::from_millis(80), move || {
                match rx.try_recv() {
                    Ok((removed, freed)) => {
                        btn_c.set_sensitive(true);
                        fb_c.set_text(&format!(
                            "Cache limpo ({}): {removed} arquivo(s), {} liberado(s). Cookies e logins foram mantidos.",
                            range.label(),
                            format_bytes(freed)
                        ));
                        fb_c.set_visible(true);
                        gtk::glib::ControlFlow::Break
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => {
                        gtk::glib::ControlFlow::Continue
                    }
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        btn_c.set_sensitive(true);
                        gtk::glib::ControlFlow::Break
                    }
                }
            });
        });
    }
    let refresh: Rc<dyn Fn()> = {
        let f = fill_history.clone();
        let s = hist_search.clone();
        Rc::new(move || f(&s.text()))
    };
    (hist_box.upcast(), refresh)
}

/// Constrói o conteúdo da sub-aba **Downloads**.
pub fn build_downloads_content(state: SharedState) -> (gtk::Widget, Rc<dyn Fn()>) {
    let dl_box = gtk::Box::new(gtk::Orientation::Vertical, 8);
    dl_box.set_margin_top(12);
    dl_box.set_margin_bottom(12);
    dl_box.set_margin_start(14);
    dl_box.set_margin_end(14);

    let top = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let info = gtk::Label::builder()
        .label("Arquivos baixados na pasta Downloads")
        .xalign(0.0)
        .hexpand(true)
        .css_classes(["dim-label"])
        .build();
    let clear_btn = gtk::Button::with_label("Limpar concluídos");
    top.append(&info);
    top.append(&clear_btn);
    dl_box.append(&top);

    let scroll = gtk::ScrolledWindow::builder().vexpand(true).build();
    let list = gtk::ListBox::new();
    list.add_css_class("boxed-list");
    list.set_selection_mode(gtk::SelectionMode::None);
    scroll.set_child(Some(&list));
    dl_box.append(&scroll);

    let fill: Rc<dyn Fn()> = {
        let state = state.clone();
        let list = list.clone();
        Rc::new(move || {
            while let Some(c) = list.first_child() {
                list.remove(&c);
            }
            let items = state.borrow().storage.list_downloads(100).unwrap_or_default();
            if items.is_empty() {
                list.append(
                    &adw::ActionRow::builder()
                        .title("Nenhum download ainda")
                        .subtitle("Os arquivos serão salvos na sua pasta Downloads.")
                        .build(),
                );
                return;
            }
            for item in items {
                let title_esc = gtk::glib::markup_escape_text(&item.file_path);
                let sub_esc = gtk::glib::markup_escape_text(&format!(
                    "{} — {}",
                    item.status.label(),
                    item.url
                ));
                let row = adw::ActionRow::builder()
                    .title(title_esc.as_str())
                    .subtitle(sub_esc.as_str())
                    .build();
                list.append(&row);
            }
        })
    };

    fill();
    {
        let state = state.clone();
        let fill_c = fill.clone();
        clear_btn.connect_clicked(move |_| {
            let _ = state.borrow().storage.clear_completed_downloads();
            fill_c();
        });
    }
    (dl_box.upcast(), fill)
}

/// Constrói o conteúdo da sub-aba **Configurações** (reutilizável na aba interna).
pub fn build_settings_content(
    state: SharedState,
    apply_theme: Rc<dyn Fn(ThemeMode)>,
    apply_block_shorts: Rc<dyn Fn(bool)>,
) -> gtk::Widget {
    let scroll = gtk::ScrolledWindow::builder()
        .vexpand(true)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .build();
    let page = gtk::Box::new(gtk::Orientation::Vertical, 14);
    page.set_margin_top(14);
    page.set_margin_bottom(24);
    page.set_margin_start(14);
    page.set_margin_end(14);

    let list = gtk::ListBox::new();
    list.add_css_class("boxed-list");
    list.set_selection_mode(gtk::SelectionMode::None);

    let cfg = state.borrow().config.clone();
    let rules = state.borrow().adblock.rule_count();

    // Tema
    let theme_row = adw::ComboRow::builder().title("Tema da interface").build();
    let themes = gtk::StringList::new(&["Escuro", "Claro", "Seguir sistema"]);
    theme_row.set_model(Some(&themes));
    theme_row.set_selected(match cfg.theme {
        ThemeMode::Dark => 0,
        ThemeMode::Light => 1,
        ThemeMode::System => 2,
    });
    list.append(&theme_row);

    // Modo escuro forçado em todos os sites (WebContentsForceDark)
    let force_dark_row = adw::SwitchRow::builder()
        .title("Forçar modo escuro em todos os sites")
        .subtitle("Inversão seletiva do Chromium (preserva fotos e vídeos; reinicie ao alterar)")
        .active(cfg.force_dark_web)
        .build();
    list.append(&force_dark_row);

    // Mecanismo de busca
    let search_row = adw::ComboRow::builder().title("Mecanismo de busca padrão").build();
    let engines = gtk::StringList::new(&["Bing", "Google", "DuckDuckGo", "Brave Search"]);
    search_row.set_model(Some(&engines));
    search_row.set_selected(match cfg.search_engine {
        SearchEngine::Bing => 0,
        SearchEngine::Google => 1,
        SearchEngine::DuckDuckGo => 2,
        SearchEngine::Brave => 3,
    });
    list.append(&search_row);

    // Adblock nativo
    let adblock_row = adw::SwitchRow::builder()
        .title("Adblock nativo (adblock-rust + CSS cosmético)")
        .subtitle(&format!("{rules} regras ativas (EasyList, EasyPrivacy, uBlock, Peter Lowe)"))
        .active(cfg.adblock_enabled)
        .build();
    let update_lists_btn = gtk::Button::with_label(if super::adblock_updater::is_updating() {
        "Atualizando..."
    } else {
        "Atualizar listas"
    });
    update_lists_btn.set_valign(gtk::Align::Center);
    update_lists_btn.set_sensitive(!super::adblock_updater::is_updating());
    adblock_row.add_suffix(&update_lists_btn);
    list.append(&adblock_row);

    // Bloqueador de YouTube Shorts
    let block_shorts_row = adw::SwitchRow::builder()
        .title("Bloquear YouTube Shorts")
        .subtitle("Esconde prateleiras, cards, aba do canal e menu Shorts (efeito imediato)")
        .active(cfg.block_youtube_shorts)
        .build();
    list.append(&block_shorts_row);

    // Hibernação de abas
    let hib_row = adw::SwitchRow::builder()
        .title("Hibernar abas inativas automaticamente")
        .subtitle("Nunca hiberna aba ativa, fixada, anônima ou com áudio")
        .active(cfg.hibernation_enabled)
        .build();
    list.append(&hib_row);

    let hib_min_row = adw::SpinRow::with_range(1.0, 120.0, 1.0);
    hib_min_row.set_title("Tempo para hibernar (minutos)");
    hib_min_row.set_value(cfg.hibernation_minutes as f64);
    list.append(&hib_min_row);

    // Sessão
    let restore_row = adw::SwitchRow::builder()
        .title("Restaurar abas ao reabrir")
        .active(cfg.restore_session)
        .build();
    list.append(&restore_row);

    // Hardware & performance
    let vaapi_row = adw::SwitchRow::builder()
        .title("Decode de vídeo por hardware (VA-API)")
        .subtitle("Recomendado para AMD RX 6700 XT e economia no power saver")
        .active(cfg.hardware_video_decode)
        .build();
    list.append(&vaapi_row);

    let quic_row = adw::SwitchRow::builder()
        .title("HTTP/3 (QUIC)")
        .active(cfg.enable_quic)
        .build();
    list.append(&quic_row);

    let low_ram_row = adw::SwitchRow::builder()
        .title("Modo RAM reduzida")
        .subtitle("Limita caches e processos renderer em segundo plano")
        .active(cfg.low_ram_mode)
        .build();
    list.append(&low_ram_row);

    page.append(&list);
    scroll.set_child(Some(&page));

    {
        let state = state.clone();
        theme_row.connect_selected_notify(move |r| {
            let mode = match r.selected() {
                1 => ThemeMode::Light,
                2 => ThemeMode::System,
                _ => ThemeMode::Dark,
            };
            {
                let mut st = state.borrow_mut();
                st.config.theme = mode;
                st.persist_config();
            }
            apply_theme(mode);
        });
    }
    {
        let state = state.clone();
        force_dark_row.connect_active_notify(move |r| {
            let mut st = state.borrow_mut();
            st.config.force_dark_web = r.is_active();
            st.persist_config();
        });
    }
    {
        let state = state.clone();
        search_row.connect_selected_notify(move |r| {
            let mut st = state.borrow_mut();
            st.config.search_engine = match r.selected() {
                1 => SearchEngine::Google,
                2 => SearchEngine::DuckDuckGo,
                3 => SearchEngine::Brave,
                _ => SearchEngine::Bing,
            };
            st.persist_config();
        });
    }
    {
        let state = state.clone();
        let adblock_row = adblock_row.clone();
        update_lists_btn.connect_clicked(move |btn| {
            btn.set_sensitive(false);
            btn.set_label("Atualizando...");
            let (lists_dir, adblock) = {
                let st = state.borrow();
                (st.paths.adblock_dir.clone(), st.adblock.clone())
            };
            let btn_c = btn.clone();
            let row_c = adblock_row.clone();
            super::adblock_updater::spawn_update(
                lists_dir,
                adblock,
                true,
                Some(Box::new(move |res| {
                    match res {
                        Ok((n, total)) => {
                            row_c.set_subtitle(&format!(
                                "{total} regras ativas ({n} listas atualizadas)"
                            ));
                            btn_c.set_label("Atualizar listas");
                        }
                        Err(err) => {
                            row_c.set_subtitle(&format!("Falha ao atualizar: {err}"));
                            btn_c.set_label("Tentar novamente");
                        }
                    }
                    btn_c.set_sensitive(true);
                })),
            );
        });
    }
    {
        let state = state.clone();
        adblock_row.connect_active_notify(move |r| {
            let mut st = state.borrow_mut();
            st.config.adblock_enabled = r.is_active();
            st.adblock.set_enabled(r.is_active());
            st.persist_config();
        });
    }
    {
        let state = state.clone();
        let apply_shorts = apply_block_shorts.clone();
        block_shorts_row.connect_active_notify(move |r| {
            let active = r.is_active();
            {
                let mut st = state.borrow_mut();
                st.config.block_youtube_shorts = active;
                st.persist_config();
            }
            apply_shorts(active);
        });
    }
    {
        let state = state.clone();
        hib_row.connect_active_notify(move |r| {
            let mut st = state.borrow_mut();
            st.config.hibernation_enabled = r.is_active();
            st.persist_config();
        });
    }
    {
        let state = state.clone();
        hib_min_row.connect_value_notify(move |r| {
            let mut st = state.borrow_mut();
            st.config.hibernation_minutes = r.value().round().max(1.0) as u64;
            st.persist_config();
        });
    }
    {
        let state = state.clone();
        restore_row.connect_active_notify(move |r| {
            let mut st = state.borrow_mut();
            st.config.restore_session = r.is_active();
            st.persist_config();
        });
    }
    {
        let state = state.clone();
        vaapi_row.connect_active_notify(move |r| {
            let mut st = state.borrow_mut();
            st.config.hardware_video_decode = r.is_active();
            st.persist_config();
        });
    }
    {
        let state = state.clone();
        quic_row.connect_active_notify(move |r| {
            let mut st = state.borrow_mut();
            st.config.enable_quic = r.is_active();
            st.persist_config();
        });
    }
    {
        let state = state.clone();
        low_ram_row.connect_active_notify(move |r| {
            let mut st = state.borrow_mut();
            st.config.low_ram_mode = r.is_active();
            st.persist_config();
        });
    }

    scroll.upcast()
}

/// Constrói a aba interna completa (`klyro://settings`) com sub-abas:
/// **Configurações**, **Histórico**, **Favoritos** e **Downloads**.
pub fn build_settings_tab_view(
    state: SharedState,
    apply_theme: Rc<dyn Fn(ThemeMode)>,
    apply_block_shorts: Rc<dyn Fn(bool)>,
    open_url: Rc<dyn Fn(String)>,
    on_subtab_changed: Rc<dyn Fn(&str)>,
    ui_scale: f64,
) -> SettingsTabView {
    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
    root.add_css_class("klyro-internal-page");
    root.set_hexpand(true);
    root.set_vexpand(true);

    let stack = adw::ViewStack::new();
    stack.set_vexpand(true);
    stack.set_hexpand(true);

    let settings_w = build_settings_content(state.clone(), apply_theme, apply_block_shorts);
    let (hist_w, refresh_hist) = build_history_content(state.clone(), open_url.clone(), None);
    let (bm_w, refresh_bm) = build_bookmarks_content(state.clone(), open_url, None);
    let (dl_w, refresh_dl) = build_downloads_content(state);

    let p_settings = stack.add_titled(&settings_w, Some("settings"), "Configurações");
    p_settings.set_icon_name(Some("configure-symbolic"));
    let p_history = stack.add_titled(&hist_w, Some("history"), "Histórico");
    p_history.set_icon_name(Some("view-history-symbolic"));
    let p_bookmarks = stack.add_titled(&bm_w, Some("bookmarks"), "Favoritos");
    p_bookmarks.set_icon_name(Some("user-bookmarks-symbolic"));
    let p_downloads = stack.add_titled(&dl_w, Some("downloads"), "Downloads");
    p_downloads.set_icon_name(Some("folder-download-symbolic"));

    let topbar = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    topbar.add_css_class("klyro-internal-topbar");
    topbar.set_halign(gtk::Align::Fill);

    let switcher = adw::ViewSwitcher::builder()
        .stack(&stack)
        .policy(adw::ViewSwitcherPolicy::Wide)
        .build();
    switcher.set_halign(gtk::Align::Center);
    switcher.set_hexpand(true);
    topbar.append(&switcher);
    root.append(&topbar);

    let clamp = adw::Clamp::builder()
        .maximum_size((820.0 * ui_scale).round() as i32)
        .tightening_threshold((520.0 * ui_scale).round() as i32)
        .unit(adw::LengthUnit::Px)
        .build();
    clamp.set_vexpand(true);
    clamp.set_hexpand(true);
    clamp.set_child(Some(&stack));
    root.append(&clamp);

    let refresh_all: Rc<dyn Fn()> = {
        let rh = refresh_hist.clone();
        let rb = refresh_bm.clone();
        let rd = refresh_dl.clone();
        Rc::new(move || {
            rh();
            rb();
            rd();
        })
    };

    {
        let ra = refresh_all.clone();
        let cb = on_subtab_changed.clone();
        stack.connect_visible_child_name_notify(move |s| {
            ra();
            if let Some(name) = s.visible_child_name() {
                cb(name.as_str());
            }
        });
    }

    SettingsTabView {
        root: root.upcast(),
        stack,
        refresh_all,
    }
}

/// Diálogo de Favoritos & Histórico.
#[allow(dead_code)]
pub fn show_library_dialog(
    parent: &adw::ApplicationWindow,
    state: SharedState,
    open_url: Rc<dyn Fn(String)>,
) {
    let win = make_dialog_window(parent, "Favoritos e Histórico", 640, 520);
    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let header = adw::HeaderBar::new();
    let stack = adw::ViewStack::new();
    let switcher = adw::ViewSwitcher::builder().stack(&stack).build();
    header.set_title_widget(Some(&switcher));
    root.append(&header);

    let close_cb: Rc<dyn Fn()> = {
        let ww = win.downgrade();
        Rc::new(move || {
            if let Some(w) = ww.upgrade() {
                w.close();
            }
        })
    };
    let (bm_w, _) = build_bookmarks_content(state.clone(), open_url.clone(), Some(close_cb.clone()));
    let (hist_w, _) = build_history_content(state, open_url, Some(close_cb));
    stack.add_titled(&bm_w, Some("bookmarks"), "Favoritos");
    stack.add_titled(&hist_w, Some("history"), "Histórico");
    root.append(&stack);
    win.set_content(Some(&root));
    win.present();
}

/// Diálogo do gerenciador de downloads.
#[allow(dead_code)]
pub fn show_downloads_dialog(parent: &adw::ApplicationWindow, state: SharedState) {
    let win = make_dialog_window(parent, "Downloads", 520, 420);
    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
    root.append(&adw::HeaderBar::new());
    let (dl_w, _) = build_downloads_content(state);
    root.append(&dl_w);
    win.set_content(Some(&root));
    win.present();
}

/// Diálogo de configurações do Klyro (mantido como wrapper fino sobre `build_settings_content`).
#[allow(dead_code)]
pub fn show_settings_dialog(
    parent: &adw::ApplicationWindow,
    state: SharedState,
    apply_theme: Rc<dyn Fn(ThemeMode)>,
    apply_block_shorts: Rc<dyn Fn(bool)>,
) {
    let win = make_dialog_window(parent, "Configurações — Klyro", 540, 520);
    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
    root.append(&adw::HeaderBar::new());
    root.append(&build_settings_content(state, apply_theme, apply_block_shorts));
    win.set_content(Some(&root));
    win.present();
}
