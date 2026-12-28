use crate::platform::copy_secret_with_auto_clear;
use crate::ui::state::SharedState;
use adw::prelude::*;
use klyro_core::{
    BitwardenBackend, BitwardenStatus, HistoryClearRange, KlyroTheme, SearchEngine, ThemeMode,
    bitwarden_get_password, bitwarden_get_secret, bitwarden_list, bitwarden_list_for_url,
    bitwarden_lock, bitwarden_status, bitwarden_sync, bitwarden_unlock,
    bitwarden_unlock_with_password, delete_installed_theme, discover_firefox_profiles,
    filter_query_for_url, generate_password, import_bookmarks_from_profile,
    import_entries_into_bitwarden, import_history_from_profile, import_passwords_from_csv,
    import_passwords_from_profile_isolated, list_installed_themes, parse_hex_color,
    read_passwords_from_profile_isolated,
};
use std::cell::Cell;
use std::rc::Rc;

fn fmt_pt_num(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, c) in s.chars().rev().enumerate() {
        if i > 0 && i % 3 == 0 {
            out.push('.');
        }
        out.push(c);
    }
    out.chars().rev().collect()
}

fn make_dialog_window(parent: &adw::ApplicationWindow, title: &str, width: i32, height: i32) -> adw::Window {
    adw::Window::builder()
        .transient_for(parent)
        .modal(true)
        .title(title)
        .default_width(width)
        .default_height(height)
        .build()
}

/// Gerenciador de senhas integrado ao Bitwarden (`rbw`/`bw`) + cofre local KWallet.
pub fn show_passwords_dialog(
    parent: &adw::ApplicationWindow,
    state: SharedState,
    on_autofill: Rc<dyn Fn(String, String)>,
) {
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
    let (active_page_url, active_site_filter) = state
        .borrow()
        .tabs
        .active_tab()
        .map(|t| (t.url.clone(), filter_query_for_url(&t.url)))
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

    let bw_gen = Rc::new(Cell::new(0u64));
    let bw_site_mode = Rc::new(Cell::new(false));
    let refresh_bitwarden: Rc<dyn Fn(&str)> = {
        let bw_list = bw_list.clone();
        let bw_status_label = bw_status_label.clone();
        let bw_unlock_btn = bw_unlock_btn.clone();
        let bw_lock_btn = bw_lock_btn.clone();
        let bw_sync_btn = bw_sync_btn.clone();
        let bw_from_ff_btn = bw_from_ff_btn.clone();
        let bw_mirror_btn = bw_mirror_btn.clone();
        let bw_gen = bw_gen.clone();
        let bw_site_mode = bw_site_mode.clone();
        let active_url = active_page_url.clone();
        let autofill_bw = on_autofill.clone();
        let win_bw = win.clone();
        Rc::new(move |query: &str| {
            let my_gen = bw_gen.get().wrapping_add(1);
            bw_gen.set(my_gen);
            let q_owned = query.to_string();
            let site_mode = bw_site_mode.get();
            let url_owned = active_url.clone();

            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let st = bitwarden_status();
                let list_res = match &st {
                    BitwardenStatus::Unlocked { .. } => {
                        if site_mode && !url_owned.is_empty() {
                            Some(bitwarden_list_for_url(&url_owned))
                        } else {
                            Some(bitwarden_list(&q_owned))
                        }
                    }
                    _ => None,
                };
                let _ = tx.send((st, list_res));
            });

            let bw_gen_c = bw_gen.clone();
            let bw_list = bw_list.clone();
            let status_c = bw_status_label.clone();
            let bw_unlock_btn = bw_unlock_btn.clone();
            let bw_lock_btn = bw_lock_btn.clone();
            let bw_sync_btn = bw_sync_btn.clone();
            let bw_from_ff_btn = bw_from_ff_btn.clone();
            let bw_mirror_btn = bw_mirror_btn.clone();
            let autofill_bw_inner = autofill_bw.clone();
            let win_bw_inner = win_bw.clone();
            gtk::glib::timeout_add_local(std::time::Duration::from_millis(60), move || {
                if bw_gen_c.get() != my_gen {
                    return gtk::glib::ControlFlow::Break;
                }
                match rx.try_recv() {
                    Ok((st, list_res)) => {
                        while let Some(child) = bw_list.first_child() {
                            bw_list.remove(&child);
                        }
                        match st {
                            BitwardenStatus::NotInstalled => {
                                status_c.set_text("Cliente Bitwarden (`rbw`) ainda não está instalado neste PC.");
                                bw_unlock_btn.set_sensitive(false);
                                bw_lock_btn.set_sensitive(false);
                                bw_sync_btn.set_sensitive(false);
                                bw_from_ff_btn.set_sensitive(false);
                                bw_mirror_btn.set_sensitive(false);

                                let row1 = adw::ActionRow::builder()
                                    .title("1. Instalar o cliente Rust `rbw`")
                                    .subtitle("sudo pacman -S rbw")
                                    .use_markup(false)
                                    .build();
                                let cp1 = gtk::Button::from_icon_name("edit-copy-symbolic");
                                cp1.add_css_class("flat");
                                cp1.set_tooltip_text(Some("Copiar comando"));
                                cp1.connect_clicked(|b| b.clipboard().set_text("sudo pacman -S rbw"));
                                row1.add_suffix(&cp1);

                                let cmd2 = "rbw config set email SEU_EMAIL && rbw config set pinentry pinentry-qt && rbw login";
                                let row2 = adw::ActionRow::builder()
                                    .title("2. Conectar na sua conta Bitwarden grátis")
                                    .subtitle(cmd2)
                                    .use_markup(false)
                                    .build();
                                let cp2 = gtk::Button::from_icon_name("edit-copy-symbolic");
                                cp2.add_css_class("flat");
                                cp2.set_tooltip_text(Some("Copiar comando"));
                                cp2.connect_clicked(move |b| b.clipboard().set_text(cmd2));
                                row2.add_suffix(&cp2);

                                let row3 = adw::ActionRow::builder()
                                    .title("3. Reabrir este cofre")
                                    .subtitle("As mesmas senhas do celular, Firefox e PC aparecerão aqui automaticamente.")
                                    .use_markup(false)
                                    .build();
                                bw_list.append(&row1);
                                bw_list.append(&row2);
                                bw_list.append(&row3);
                            }
                            BitwardenStatus::NotConfigured { backend, detail } => {
                                status_c.set_text(&format!(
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
                                    .use_markup(false)
                                    .build();
                                let cp = gtk::Button::from_icon_name("edit-copy-symbolic");
                                cp.add_css_class("flat");
                                cp.connect_clicked(move |b| b.clipboard().set_text(cmd_hint));
                                row.add_suffix(&cp);
                                bw_list.append(&row);
                            }
                            BitwardenStatus::Locked { backend } => {
                                status_c.set_text(&format!(
                                    "Bitwarden ({}) está bloqueado — clique em Desbloquear para acessar suas senhas.",
                                    backend.label()
                                ));
                                bw_unlock_btn.set_sensitive(true);
                                bw_lock_btn.set_sensitive(false);
                                bw_sync_btn.set_sensitive(false);
                                bw_from_ff_btn.set_sensitive(false);
                                bw_mirror_btn.set_sensitive(false);
                                let locked_hint = match backend {
                                    BitwardenBackend::Bw => {
                                        "Clique em Desbloquear para digitar sua senha mestra (sessão apenas em memória)."
                                    }
                                    _ => "A janela nativa de senha (pinentry) será aberta ao desbloquear.",
                                };
                                bw_list.append(
                                    &adw::ActionRow::builder()
                                        .title("Cofre bloqueado")
                                        .subtitle(locked_hint)
                                        .use_markup(false)
                                        .build(),
                                );
                            }
                            BitwardenStatus::Unlocked { backend } => {
                                bw_unlock_btn.set_sensitive(false);
                                bw_lock_btn.set_sensitive(true);
                                bw_sync_btn.set_sensitive(true);
                                bw_from_ff_btn.set_sensitive(true);
                                bw_mirror_btn.set_sensitive(true);
                                match list_res {
                                    Some(Ok(entries)) => {
                                        status_c.set_text(&format!(
                                            "Bitwarden ({}) desbloqueado — {} itens encontrados",
                                            backend.label(),
                                            entries.len()
                                        ));
                                        if entries.is_empty() {
                                            bw_list.append(
                                                &adw::ActionRow::builder()
                                                    .title("Nenhum item encontrado")
                                                    .subtitle("Tente outro filtro ou clique em Sincronizar.")
                                                    .use_markup(false)
                                                    .build(),
                                            );
                                        } else {
                                            for entry in entries.into_iter().take(200) {
                                                let subtitle = if entry.folder.is_empty() {
                                                    entry.username.clone()
                                                } else {
                                                    format!("{} • {}", entry.username, entry.folder)
                                                };
                                                let row = adw::ActionRow::builder()
                                                    .title(&entry.name)
                                                    .subtitle(&subtitle)
                                                    .use_markup(false)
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

                                                let fill_bw = gtk::Button::with_label("Preencher");
                                                fill_bw.add_css_class("suggested-action");
                                                fill_bw.set_valign(gtk::Align::Center);
                                                fill_bw.set_tooltip_text(Some("Preencher usuário e senha na aba ativa"));
                                                {
                                                    let id = entry.id.clone();
                                                    let status_f = status_c.clone();
                                                    let af = autofill_bw_inner.clone();
                                                    let wc = win_bw_inner.clone();
                                                    fill_bw.connect_clicked(move |btn| {
                                                        btn.set_sensitive(false);
                                                        let (ptx, prx) = std::sync::mpsc::channel();
                                                        let id_bg = id.clone();
                                                        std::thread::spawn(move || {
                                                            let _ = ptx.send(bitwarden_get_secret(&id_bg));
                                                        });
                                                        let btn_cb = btn.clone();
                                                        let st_cb = status_f.clone();
                                                        let af_cb = af.clone();
                                                        let wc_cb = wc.clone();
                                                        gtk::glib::timeout_add_local(
                                                            std::time::Duration::from_millis(60),
                                                            move || match prx.try_recv() {
                                                                Ok(Ok(secret)) => {
                                                                    btn_cb.set_sensitive(true);
                                                                    af_cb(secret.username, secret.password);
                                                                    wc_cb.close();
                                                                    gtk::glib::ControlFlow::Break
                                                                }
                                                                Ok(Err(err)) => {
                                                                    btn_cb.set_sensitive(true);
                                                                    st_cb.set_text(&format!("Erro ao preencher: {err}"));
                                                                    gtk::glib::ControlFlow::Break
                                                                }
                                                                Err(std::sync::mpsc::TryRecvError::Empty) => {
                                                                    gtk::glib::ControlFlow::Continue
                                                                }
                                                                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                                                                    btn_cb.set_sensitive(true);
                                                                    gtk::glib::ControlFlow::Break
                                                                }
                                                            },
                                                        );
                                                    });
                                                }

                                                row.add_suffix(&fill_bw);
                                                row.add_suffix(&copy_user);
                                                row.add_suffix(&copy_pw);
                                                bw_list.append(&row);
                                            }
                                        }
                                    }
                                    Some(Err(err)) => {
                                        status_c.set_text(&format!("Erro ao listar Bitwarden: {err}"));
                                    }
                                    None => {}
                                }
                            }
                        }
                        gtk::glib::ControlFlow::Break
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => gtk::glib::ControlFlow::Continue,
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => gtk::glib::ControlFlow::Break,
                }
            });
        })
    };

    refresh_bitwarden("");

    {
        let rf = refresh_bitwarden.clone();
        let sm = bw_site_mode.clone();
        bw_search.connect_search_changed(move |e| {
            sm.set(false);
            rf(&e.text());
        });
    }
    {
        let bw_search = bw_search.clone();
        let site = active_site_filter.clone();
        let sm = bw_site_mode.clone();
        let rf = refresh_bitwarden.clone();
        bw_site_btn.connect_clicked(move |_| {
            sm.set(true);
            bw_search.set_text(&site);
            sm.set(true);
            rf(&site);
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
    let populate_slot: Rc<std::cell::RefCell<Option<Rc<dyn Fn(&str)>>>> =
        Rc::new(std::cell::RefCell::new(None));
    {
        let state_m = state.clone();
        let status_c = bw_status_label.clone();
        let populate_cb = populate_slot.clone();
        bw_mirror_btn.connect_clicked(move |btn| {
            btn.set_sensitive(false);
            status_c.set_text("Copiando entradas do Bitwarden para o cofre local...");
            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let res = (|| -> anyhow::Result<Vec<(String, String, String)>> {
                    let secrets = klyro_core::bitwarden_list_secrets()?;
                    let mut batch = Vec::new();
                    for sec in secrets {
                        if !sec.password.is_empty() {
                            let origin = sec
                                .uris
                                .iter()
                                .find_map(|u| klyro_core::extract_origin(u))
                                .or_else(|| {
                                    klyro_core::extract_origin(&format!("https://{}", sec.name.trim()))
                                });
                            if let Some(o) = origin {
                                batch.push((o, sec.username, sec.password));
                            }
                        }
                    }
                    Ok(batch)
                })();
                let _ = tx.send(res);
            });
            let st_m = state_m.clone();
            let status_cb = status_c.clone();
            let btn_cb = btn.clone();
            let pop_cb = populate_cb.clone();
            gtk::glib::timeout_add_local(std::time::Duration::from_millis(80), move || {
                match rx.try_recv() {
                    Ok(Ok(batch)) => {
                        btn_cb.set_sensitive(true);
                        let msg = {
                            let mut st = st_m.borrow_mut();
                            match st.ensure_vault() {
                                Ok(vault) => match vault.merge_batch(batch) {
                                    Ok((added, skipped)) => Some(format!(
                                        "Backup offline concluído: {added} credenciais copiadas ({skipped} ignoradas)."
                                    )),
                                    Err(err) => {
                                        status_cb.set_text(&format!("Erro ao salvar no cofre local: {err}"));
                                        None
                                    }
                                },
                                Err(err) => {
                                    status_cb.set_text(&format!("KWallet indisponível: {err}"));
                                    None
                                }
                            }
                        };
                        if let Some(text) = msg {
                            status_cb.set_text(&text);
                            if let Some(pop) = pop_cb.borrow().as_ref() {
                                pop("");
                            }
                        }
                        gtk::glib::ControlFlow::Break
                    }
                    Ok(Err(err)) => {
                        btn_cb.set_sensitive(true);
                        status_cb.set_text(&format!("Erro ao ler Bitwarden: {err}"));
                        gtk::glib::ControlFlow::Break
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => gtk::glib::ControlFlow::Continue,
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        btn_cb.set_sensitive(true);
                        gtk::glib::ControlFlow::Break
                    }
                }
            });
        });
    }

    let populate: Rc<dyn Fn(&str)> = {
        let state = state.clone();
        let list_box = list_box.clone();
        let status_banner = status_banner.clone();
        let search_ref = search_entry.clone();
        let autofill_local = on_autofill.clone();
        let win_local = win.clone();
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
                            .use_markup(false)
                            .build();
                        list_box.append(&empty);
                        return;
                    }
                    for entry in matches {
                        let row = adw::ActionRow::builder()
                            .title(&entry.origin)
                            .subtitle(&entry.username)
                            .use_markup(false)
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
                        let banner_del = status_banner.clone();
                        let _sr = search_ref.clone();
                        del_btn.connect_clicked(move |_| {
                            let new_total = match state_del.borrow_mut().ensure_vault() {
                                Ok(v) => {
                                    let _ = v.remove_by_id(&id);
                                    Some(v.entries().len())
                                }
                                Err(_) => None,
                            };
                            list_del.remove(&row_del);
                            if let Some(t) = new_total {
                                banner_del.set_text(&format!(
                                    "Protegido por XChaCha20-Poly1305 + KWallet ({t} credenciais)"
                                ));
                                if t == 0 {
                                    list_del.append(
                                        &adw::ActionRow::builder()
                                            .title("Nenhuma senha encontrada")
                                            .subtitle("Adicione uma nova ou importe direto do Firefox.")
                                            .use_markup(false)
                                            .build(),
                                    );
                                }
                            }
                        });

                        let fill_btn = gtk::Button::with_label("Preencher");
                        fill_btn.add_css_class("suggested-action");
                        fill_btn.set_valign(gtk::Align::Center);
                        fill_btn.set_tooltip_text(Some("Preencher usuário e senha na aba ativa"));
                        {
                            let u_val = entry.username.clone();
                            let p_val = entry.password.clone();
                            let af = autofill_local.clone();
                            let wc = win_local.clone();
                            fill_btn.connect_clicked(move |_| {
                                af(u_val.clone(), p_val.clone());
                                wc.close();
                            });
                        }

                        row.add_suffix(&fill_btn);
                        row.add_suffix(&copy_user_btn);
                        row.add_suffix(&copy_pw_btn);
                        row.add_suffix(&del_btn);
                        list_box.append(&row);
                    }
                }
            }
        })
    };

    *populate_slot.borrow_mut() = Some(populate.clone());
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

            let err_lbl = gtk::Label::builder()
                .xalign(0.0)
                .wrap(true)
                .visible(false)
                .css_classes(["error"])
                .build();
            let save_btn = gtk::Button::with_label("Salvar no cofre");
            save_btn.add_css_class("suggested-action");

            form.append(&gtk::Label::builder().label("Site / Origem").xalign(0.0).build());
            form.append(&origin_entry);
            form.append(&gtk::Label::builder().label("Usuário").xalign(0.0).build());
            form.append(&user_entry);
            form.append(&gtk::Label::builder().label("Senha").xalign(0.0).build());
            form.append(&pw_row);
            form.append(&err_lbl);
            form.append(&save_btn);
            vbox.append(&form);
            add_win.set_content(Some(&vbox));

            let state_save = state.clone();
            let populate_save = populate.clone();
            let search_save = search_entry.clone();
            let add_win_close = add_win.clone();
            let err_c = err_lbl.clone();
            save_btn.connect_clicked(move |_| {
                let origin = origin_entry.text().to_string();
                let user = user_entry.text().to_string();
                let pass = pw_entry.text().to_string();
                if origin.trim().is_empty() || pass.is_empty() {
                    err_c.set_text("Preencha o site e a senha.");
                    err_c.set_visible(true);
                    return;
                }
                let res = state_save
                    .borrow_mut()
                    .ensure_vault()
                    .and_then(|v| v.upsert(&origin, &user, &pass, "").map_err(|e| format!("{e:#}")));
                match res {
                    Ok(_) => {
                        populate_save(&search_save.text());
                        add_win_close.close();
                    }
                    Err(e) => {
                        err_c.set_text(&format!("Falha ao salvar no cofre: {e}"));
                        err_c.set_visible(true);
                    }
                }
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
    pub refresh_downloads: Rc<dyn Fn()>,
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
    on_cache_cleared: Option<Rc<dyn Fn()>>,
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
        let on_cc = on_cache_cleared.clone();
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
            let on_cc_c = on_cc.clone();
            gtk::glib::timeout_add_local(std::time::Duration::from_millis(80), move || {
                match rx.try_recv() {
                    Ok((removed, freed)) => {
                        btn_c.set_sensitive(true);
                        if let Some(cb) = on_cc_c.as_ref() {
                            cb();
                        }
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

fn icon_for_download_path(path: &str) -> &'static str {
    let ext = std::path::Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "jpg" | "jpeg" | "png" | "gif" | "webp" | "avif" | "svg" | "bmp" | "ico" => {
            "image-x-generic-symbolic"
        }
        "mp4" | "mkv" | "webm" | "avi" | "mov" | "m4v" => "video-x-generic-symbolic",
        "mp3" | "flac" | "ogg" | "opus" | "wav" | "m4a" | "aac" => "audio-x-generic-symbolic",
        "pdf" | "doc" | "docx" | "odt" | "rtf" | "txt" | "md" | "csv" | "xls" | "xlsx" | "ods"
        | "ppt" | "pptx" => "x-office-document-symbolic",
        "zip" | "tar" | "gz" | "xz" | "bz2" | "zst" | "7z" | "rar" | "deb" | "rpm" | "crx"
        | "xpi" | "torrent" | "iso" => "package-x-generic-symbolic",
        "sh" | "bash" | "zsh" | "run" | "appimage" | "bin" | "exe" | "msi" => {
            "application-x-executable-symbolic"
        }
        _ => "folder-download-symbolic",
    }
}

fn format_download_timestamp(ts: i64) -> String {
    chrono::DateTime::from_timestamp(ts, 0)
        .map(|dt| {
            dt.with_timezone(&chrono::Local)
                .format("%d/%m %H:%M")
                .to_string()
        })
        .unwrap_or_default()
}

pub fn reveal_in_file_manager(file_path: &std::path::Path) {
    let parent_dir = file_path
        .parent()
        .filter(|p| p.exists())
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| {
            std::env::var_os("HOME")
                .map(|h| std::path::PathBuf::from(h).join("Downloads"))
                .unwrap_or_else(|| std::path::PathBuf::from("."))
        });
    if file_path.exists() {
        let file_uri = gtk::gio::File::for_path(file_path).uri().to_string();
        std::thread::spawn(move || {
            let status = std::process::Command::new("dbus-send")
                .args([
                    "--session",
                    "--print-reply",
                    "--dest=org.freedesktop.FileManager1",
                    "/org/freedesktop/FileManager1",
                    "org.freedesktop.FileManager1.ShowItems",
                    &format!("array:string:{file_uri}"),
                    "string:",
                ])
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status();
            let shown = status.map(|s| s.success()).unwrap_or(false);
            if !shown {
                let _ = std::process::Command::new("xdg-open")
                    .arg(&parent_dir)
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .spawn();
            }
        });
    } else {
        let _ = std::process::Command::new("xdg-open")
            .arg(&parent_dir)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
    }
}

pub fn open_downloaded_file(
    file_path: &std::path::Path,
    open_in_tab: Option<&Rc<dyn Fn(String)>>,
) {
    let is_pdf = file_path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("pdf"));
    if is_pdf && let Some(cb) = open_in_tab {
        let uri = gtk::gio::File::for_path(file_path).uri().to_string();
        cb(uri);
        return;
    }
    let _ = std::process::Command::new("xdg-open")
        .arg(file_path)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
}

pub struct DownloadPromptInfo {
    pub url: String,
    pub suggested_name: String,
    pub default_dir: std::path::PathBuf,
    pub mime_type: String,
    pub total_bytes: i64,
    pub is_dangerous: bool,
}

pub struct DownloadDecision {
    pub target_path: String,
    pub open_pdf_in_tab: bool,
}

/// Janela nativa para confirmar se o usuário deseja baixar o arquivo e escolher nome/pasta.
pub fn show_download_confirm_dialog(
    parent: &adw::ApplicationWindow,
    state: SharedState,
    info: DownloadPromptInfo,
    on_ask_setting_changed: Rc<dyn Fn(bool)>,
    on_decide: Rc<dyn Fn(Option<DownloadDecision>)>,
) {
    let win = make_dialog_window(parent, "Confirmar download", 500, 340);
    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
    root.append(&adw::HeaderBar::new());

    let body = gtk::Box::new(gtk::Orientation::Vertical, 12);
    body.set_margin_top(14);
    body.set_margin_bottom(14);
    body.set_margin_start(16);
    body.set_margin_end(16);

    // Cabeçalho com ícone, origem, tipo e tamanho.
    let head = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    let icon = gtk::Image::from_icon_name(icon_for_download_path(&info.suggested_name));
    icon.set_pixel_size(32);
    icon.set_valign(gtk::Align::Center);
    head.append(&icon);

    let head_text = gtk::Box::new(gtk::Orientation::Vertical, 2);
    head_text.set_hexpand(true);
    let title_lbl = gtk::Label::builder()
        .label("Deseja baixar este arquivo?")
        .xalign(0.0)
        .css_classes(["title-4"])
        .build();
    let origin = klyro_core::extract_host(&info.url).unwrap_or_else(|| info.url.clone());
    let size_txt = if info.total_bytes > 0 {
        format_bytes(info.total_bytes as u64)
    } else {
        "Tamanho desconhecido".to_string()
    };
    let meta = if !info.mime_type.trim().is_empty() {
        format!("{origin} • {} • {size_txt}", info.mime_type.trim())
    } else {
        format!("{origin} • {size_txt}")
    };
    let meta_lbl = gtk::Label::builder()
        .label(&meta)
        .xalign(0.0)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .tooltip_text(&info.url)
        .css_classes(["dim-label"])
        .build();
    head_text.append(&title_lbl);
    head_text.append(&meta_lbl);
    head.append(&head_text);
    body.append(&head);

    if info.is_dangerous {
        let warn = gtk::Label::builder()
            .label("Atenção: este arquivo é executável ou script. Só baixe se confiar totalmente na origem.")
            .xalign(0.0)
            .wrap(true)
            .css_classes(["error"])
            .build();
        body.append(&warn);
    }

    // Nome do arquivo.
    let name_box = gtk::Box::new(gtk::Orientation::Vertical, 4);
    name_box.append(
        &gtk::Label::builder()
            .label("Nome do arquivo")
            .xalign(0.0)
            .css_classes(["caption-heading"])
            .build(),
    );
    let name_entry = gtk::Entry::builder()
        .text(&info.suggested_name)
        .hexpand(true)
        .build();
    name_box.append(&name_entry);
    body.append(&name_box);

    // Pasta de destino + Salvar como…
    let chosen_dir = Rc::new(std::cell::RefCell::new(info.default_dir.clone()));
    let exact_override: Rc<std::cell::RefCell<Option<std::path::PathBuf>>> =
        Rc::new(std::cell::RefCell::new(None));
    let updating_from_dialog = Rc::new(Cell::new(false));

    let dir_box = gtk::Box::new(gtk::Orientation::Vertical, 4);
    dir_box.append(
        &gtk::Label::builder()
            .label("Salvar em")
            .xalign(0.0)
            .css_classes(["caption-heading"])
            .build(),
    );
    let dir_row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    let dir_entry = gtk::Entry::builder()
        .text(info.default_dir.display().to_string())
        .editable(false)
        .can_focus(false)
        .hexpand(true)
        .build();
    let pick_folder_btn = gtk::Button::builder()
        .icon_name("folder-open-symbolic")
        .label("Pasta…")
        .tooltip_text("Escolher pasta de destino")
        .build();
    let save_as_btn = gtk::Button::builder()
        .icon_name("document-save-as-symbolic")
        .tooltip_text("Salvar como… (escolher pasta e nome)")
        .build();
    dir_row.append(&dir_entry);
    dir_row.append(&pick_folder_btn);
    dir_row.append(&save_as_btn);
    dir_box.append(&dir_row);
    body.append(&dir_box);

    {
        let exact_c = exact_override.clone();
        let upd_c = updating_from_dialog.clone();
        name_entry.connect_changed(move |_| {
            if !upd_c.get() {
                *exact_c.borrow_mut() = None;
            }
        });
    }

    {
        let win_p = win.clone();
        let chosen_c = chosen_dir.clone();
        let exact_c = exact_override.clone();
        let dir_e = dir_entry.clone();
        pick_folder_btn.connect_clicked(move |_| {
            let dlg = gtk::FileDialog::builder()
                .title("Escolher pasta de destino")
                .modal(true)
                .initial_folder(&gtk::gio::File::for_path(&*chosen_c.borrow()))
                .build();
            let chosen_cb = chosen_c.clone();
            let exact_cb = exact_c.clone();
            let dir_cb = dir_e.clone();
            dlg.select_folder(Some(&win_p), gtk::gio::Cancellable::NONE, move |res| {
                if let Ok(folder) = res
                    && let Some(path) = folder.path()
                {
                    dir_cb.set_text(&path.display().to_string());
                    *chosen_cb.borrow_mut() = path;
                    *exact_cb.borrow_mut() = None;
                }
            });
        });
    }

    {
        let win_p = win.clone();
        let chosen_c = chosen_dir.clone();
        let exact_c = exact_override.clone();
        let dir_e = dir_entry.clone();
        let name_e = name_entry.clone();
        let upd_c = updating_from_dialog.clone();
        save_as_btn.connect_clicked(move |_| {
            let cur_name = name_e.text().to_string();
            let dlg = gtk::FileDialog::builder()
                .title("Salvar arquivo como")
                .modal(true)
                .initial_folder(&gtk::gio::File::for_path(&*chosen_c.borrow()))
                .initial_name(if cur_name.trim().is_empty() {
                    "download"
                } else {
                    cur_name.trim()
                })
                .build();
            let chosen_cb = chosen_c.clone();
            let exact_cb = exact_c.clone();
            let dir_cb = dir_e.clone();
            let name_cb = name_e.clone();
            let upd_cb = upd_c.clone();
            dlg.save(Some(&win_p), gtk::gio::Cancellable::NONE, move |res| {
                if let Ok(file) = res
                    && let Some(path) = file.path()
                {
                    if let Some(parent) = path.parent() {
                        dir_cb.set_text(&parent.display().to_string());
                        *chosen_cb.borrow_mut() = parent.to_path_buf();
                    }
                    if let Some(fname) = path.file_name().and_then(|n| n.to_str()) {
                        upd_cb.set(true);
                        name_cb.set_text(fname);
                        upd_cb.set(false);
                    }
                    *exact_cb.borrow_mut() = Some(path);
                }
            });
        });
    }

    // Opções.
    let is_pdf = info.mime_type.eq_ignore_ascii_case("application/pdf")
        || info.suggested_name.to_ascii_lowercase().ends_with(".pdf");
    let open_pdf_check = if is_pdf {
        let cb = gtk::CheckButton::builder()
            .label("Abrir PDF em nova aba ao concluir")
            .active(true)
            .build();
        body.append(&cb);
        Some(cb)
    } else {
        None
    };

    let ask_check = gtk::CheckButton::builder()
        .label("Sempre perguntar antes de baixar")
        .active(state.borrow().config.ask_before_download)
        .build();
    body.append(&ask_check);
    {
        let st_c = state.clone();
        let on_ask = on_ask_setting_changed.clone();
        ask_check.connect_toggled(move |cb| {
            let active = cb.is_active();
            {
                let mut st = st_c.borrow_mut();
                st.config.ask_before_download = active;
                st.persist_config();
            }
            on_ask(active);
        });
    }

    // Botões de ação.
    let actions = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    actions.set_halign(gtk::Align::End);
    actions.set_margin_top(6);
    let cancel_btn = gtk::Button::with_label("Cancelar");
    let download_btn = gtk::Button::with_label("Baixar");
    download_btn.add_css_class("suggested-action");
    actions.append(&cancel_btn);
    actions.append(&download_btn);
    body.append(&actions);

    root.append(&body);
    win.set_content(Some(&root));

    let decided = Rc::new(Cell::new(false));
    let confirm_fn: Rc<dyn Fn()> = {
        let decided = decided.clone();
        let on_decide = on_decide.clone();
        let exact_c = exact_override.clone();
        let chosen_c = chosen_dir.clone();
        let name_e = name_entry.clone();
        let pdf_cb = open_pdf_check.clone();
        let w = win.clone();
        Rc::new(move || {
            if decided.replace(true) {
                return;
            }
            let target_path = if let Some(exact) = exact_c.borrow().clone() {
                if let Some(parent) = exact.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                exact.display().to_string()
            } else {
                let dir = chosen_c.borrow().clone();
                let _ = std::fs::create_dir_all(&dir);
                let typed = name_e.text().to_string();
                let (_, full) = crate::cef_host::sanitize_download_path(&dir, &typed);
                full.display().to_string()
            };
            let open_pdf_in_tab = pdf_cb.as_ref().is_some_and(|c| c.is_active());
            on_decide(Some(DownloadDecision {
                target_path,
                open_pdf_in_tab,
            }));
            w.close();
        })
    };

    {
        let f = confirm_fn.clone();
        download_btn.connect_clicked(move |_| f());
    }
    {
        let f = confirm_fn;
        name_entry.connect_activate(move |_| f());
    }
    {
        let decided = decided.clone();
        let on_decide = on_decide.clone();
        let w = win.clone();
        cancel_btn.connect_clicked(move |_| {
            if !decided.replace(true) {
                on_decide(None);
            }
            w.close();
        });
    }
    {
        let decided = decided.clone();
        let on_decide = on_decide.clone();
        win.connect_close_request(move |_| {
            if !decided.replace(true) {
                on_decide(None);
            }
            gtk::glib::Propagation::Proceed
        });
    }
    let key_ctrl = gtk::EventControllerKey::new();
    {
        let decided = decided;
        let on_decide = on_decide;
        let w = win.clone();
        key_ctrl.connect_key_pressed(move |_, key, _, _| {
            if key == gtk::gdk::Key::Escape {
                if !decided.replace(true) {
                    on_decide(None);
                }
                w.close();
                return gtk::glib::Propagation::Stop;
            }
            gtk::glib::Propagation::Proceed
        });
    }
    win.add_controller(key_ctrl);

    win.present();
    download_btn.grab_focus();
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DownloadFilter {
    All,
    InProgress,
    Completed,
    Failed,
}

/// Constrói o conteúdo da sub-aba **Downloads** com busca, filtros, barra de progresso,
/// botões **Abrir**, **Ver na pasta**, **Cancelar**, **Baixar novamente**, **Copiar link** e **Remover**.
pub fn build_downloads_content(
    state: SharedState,
    open_url: Option<Rc<dyn Fn(String)>>,
    cancel_download: Option<Rc<dyn Fn(i64)>>,
    retry_download: Option<Rc<dyn Fn(String)>>,
) -> (gtk::Widget, Rc<dyn Fn()>) {
    let dl_box = gtk::Box::new(gtk::Orientation::Vertical, 10);
    dl_box.set_margin_top(12);
    dl_box.set_margin_bottom(12);
    dl_box.set_margin_start(14);
    dl_box.set_margin_end(14);

    // Linha superior: busca + abrir pasta + limpar histórico.
    let top = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let search_entry = gtk::SearchEntry::builder()
        .placeholder_text("Buscar nos downloads por nome ou site...")
        .hexpand(true)
        .build();
    let open_dir_btn = gtk::Button::builder()
        .icon_name("folder-open-symbolic")
        .label("Pasta Downloads")
        .tooltip_text("Abrir pasta padrão de downloads")
        .build();
    let clear_btn = gtk::Button::with_label("Limpar histórico");
    clear_btn.set_tooltip_text(Some(
        "Remover da lista todos os downloads concluídos, cancelados ou com falha",
    ));
    top.append(&search_entry);
    top.append(&open_dir_btn);
    top.append(&clear_btn);
    dl_box.append(&top);

    // Linha de filtros + contador.
    let filter_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let chip_box = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    chip_box.add_css_class("linked");
    let f_all = gtk::ToggleButton::with_label("Todos");
    f_all.set_active(true);
    let f_prog = gtk::ToggleButton::with_label("Em andamento");
    f_prog.set_group(Some(&f_all));
    let f_done = gtk::ToggleButton::with_label("Concluídos");
    f_done.set_group(Some(&f_all));
    let f_fail = gtk::ToggleButton::with_label("Falhas");
    f_fail.set_group(Some(&f_all));
    chip_box.append(&f_all);
    chip_box.append(&f_prog);
    chip_box.append(&f_done);
    chip_box.append(&f_fail);

    let count_lbl = gtk::Label::builder()
        .label("")
        .xalign(1.0)
        .hexpand(true)
        .css_classes(["dim-label"])
        .build();
    filter_row.append(&chip_box);
    filter_row.append(&count_lbl);
    dl_box.append(&filter_row);

    let scroll = gtk::ScrolledWindow::builder().vexpand(true).build();
    let list = gtk::ListBox::new();
    list.add_css_class("boxed-list");
    list.set_selection_mode(gtk::SelectionMode::None);
    scroll.set_child(Some(&list));
    dl_box.append(&scroll);

    let active_filter = Rc::new(Cell::new(DownloadFilter::All));
    let fill_slot: Rc<std::cell::RefCell<Option<Rc<dyn Fn()>>>> =
        Rc::new(std::cell::RefCell::new(None));
    let fill: Rc<dyn Fn()> = {
        let state = state.clone();
        let list = list.clone();
        let fill_slot = fill_slot.clone();
        let search_entry = search_entry.clone();
        let active_filter = active_filter.clone();
        let count_lbl = count_lbl.clone();
        let open_url = open_url.clone();
        let cancel_download = cancel_download.clone();
        let retry_download = retry_download.clone();
        Rc::new(move || {
            while let Some(c) = list.first_child() {
                list.remove(&c);
            }
            let query = search_entry.text().trim().to_ascii_lowercase();
            let flt = active_filter.get();
            let all_items = state.borrow().storage.list_downloads(200).unwrap_or_default();
            let items: Vec<_> = all_items
                .into_iter()
                .filter(|item| {
                    let status_ok = match flt {
                        DownloadFilter::All => true,
                        DownloadFilter::InProgress => {
                            item.status == klyro_core::DownloadStatus::InProgress
                        }
                        DownloadFilter::Completed => {
                            item.status == klyro_core::DownloadStatus::Completed
                        }
                        DownloadFilter::Failed => matches!(
                            item.status,
                            klyro_core::DownloadStatus::Failed
                                | klyro_core::DownloadStatus::Cancelled
                        ),
                    };
                    if !status_ok {
                        return false;
                    }
                    if query.is_empty() {
                        return true;
                    }
                    item.file_path.to_ascii_lowercase().contains(&query)
                        || item.url.to_ascii_lowercase().contains(&query)
                })
                .collect();

            count_lbl.set_text(&match items.len() {
                0 => "0 itens".to_string(),
                1 => "1 item".to_string(),
                n => format!("{n} itens"),
            });

            if items.is_empty() {
                let (empty_title, empty_sub) = if query.is_empty() && flt == DownloadFilter::All {
                    (
                        "Nenhum download ainda",
                        "Os arquivos baixados aparecerão aqui com opções para abrir ou ver na pasta.",
                    )
                } else {
                    (
                        "Nenhum download encontrado",
                        "Tente limpar a busca ou mudar o filtro acima.",
                    )
                };
                list.append(
                    &adw::ActionRow::builder()
                        .title(empty_title)
                        .subtitle(empty_sub)
                        .use_markup(false)
                        .build(),
                );
                return;
            }

            for item in items {
                let path = std::path::Path::new(&item.file_path);
                let title = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .filter(|s| !s.is_empty())
                    .unwrap_or(&item.file_path);
                let host =
                    klyro_core::extract_host(&item.url).unwrap_or_else(|| item.url.clone());
                let when = format_download_timestamp(item.started_at);
                let exists = path.exists();
                let subtitle = match item.status {
                    klyro_core::DownloadStatus::InProgress => {
                        if item.total_bytes > 0 {
                            let pct = (item.received_bytes.max(0) as f64
                                / item.total_bytes as f64
                                * 100.0)
                                .clamp(0.0, 100.0)
                                .round() as u32;
                            format!(
                                "Baixando • {} / {} ({pct}%) • {host}",
                                format_bytes(item.received_bytes.max(0) as u64),
                                format_bytes(item.total_bytes.max(0) as u64),
                            )
                        } else if item.received_bytes > 0 {
                            format!(
                                "Baixando • {} recebidos • {host}",
                                format_bytes(item.received_bytes.max(0) as u64),
                            )
                        } else {
                            format!("Baixando • {host}")
                        }
                    }
                    klyro_core::DownloadStatus::Completed => {
                        if exists {
                            let size = if item.received_bytes > 0 {
                                item.received_bytes
                            } else {
                                std::fs::metadata(path)
                                    .map(|m| m.len() as i64)
                                    .unwrap_or(0)
                            };
                            if size > 0 {
                                format!(
                                    "Concluído • {} • {host} • {when}",
                                    format_bytes(size as u64)
                                )
                            } else {
                                format!("Concluído • {host} • {when}")
                            }
                        } else {
                            format!("Arquivo movido ou excluído • {host} • {when}")
                        }
                    }
                    klyro_core::DownloadStatus::Failed => format!("Falhou • {host} • {when}"),
                    klyro_core::DownloadStatus::Cancelled => {
                        format!("Cancelado • {host} • {when}")
                    }
                };

                let row = adw::ActionRow::builder()
                    .title(title)
                    .subtitle(&subtitle)
                    .use_markup(false)
                    .build();
                row.set_tooltip_text(Some(&format!("{}\n{}", item.file_path, item.url)));
                let icon = gtk::Image::from_icon_name(icon_for_download_path(&item.file_path));
                icon.set_valign(gtk::Align::Center);
                row.add_prefix(&icon);

                if item.status == klyro_core::DownloadStatus::InProgress {
                    let bar = gtk::ProgressBar::new();
                    bar.set_valign(gtk::Align::Center);
                    bar.set_width_request(110);
                    if item.total_bytes > 0 {
                        let frac = (item.received_bytes.max(0) as f64 / item.total_bytes as f64)
                            .clamp(0.0, 1.0);
                        bar.set_fraction(frac);
                    } else {
                        bar.set_pulse_step(0.25);
                        bar.pulse();
                    }
                    row.add_suffix(&bar);

                    if let Some(cancel_cb) = &cancel_download {
                        let cancel_btn = gtk::Button::from_icon_name("process-stop-symbolic");
                        cancel_btn.add_css_class("flat");
                        cancel_btn.set_valign(gtk::Align::Center);
                        cancel_btn.set_tooltip_text(Some("Cancelar download"));
                        let cb = cancel_cb.clone();
                        let slot_c = fill_slot.clone();
                        let item_id = item.id;
                        cancel_btn.connect_clicked(move |_| {
                            cb(item_id);
                            if let Some(f) = slot_c.borrow().as_ref() {
                                f();
                            }
                        });
                        row.add_suffix(&cancel_btn);
                    }
                }

                if item.status == klyro_core::DownloadStatus::Completed && exists {
                    let open_file_btn = gtk::Button::with_label("Abrir");
                    open_file_btn.add_css_class("suggested-action");
                    open_file_btn.set_valign(gtk::Align::Center);
                    open_file_btn.set_tooltip_text(Some("Abrir arquivo"));
                    let fp_open = item.file_path.clone();
                    let open_url_c = open_url.clone();
                    open_file_btn.connect_clicked(move |_| {
                        open_downloaded_file(std::path::Path::new(&fp_open), open_url_c.as_ref());
                    });
                    row.add_suffix(&open_file_btn);

                    let reveal_btn = gtk::Button::from_icon_name("folder-open-symbolic");
                    reveal_btn.add_css_class("flat");
                    reveal_btn.set_valign(gtk::Align::Center);
                    reveal_btn.set_tooltip_text(Some("Ver na pasta (destacar arquivo)"));
                    let fp_rev = item.file_path.clone();
                    reveal_btn.connect_clicked(move |_| {
                        reveal_in_file_manager(std::path::Path::new(&fp_rev));
                    });
                    row.add_suffix(&reveal_btn);
                }

                if matches!(
                    item.status,
                    klyro_core::DownloadStatus::Failed | klyro_core::DownloadStatus::Cancelled
                ) && (item.url.starts_with("http://") || item.url.starts_with("https://"))
                    && let Some(retry_cb) = retry_download.clone().or_else(|| open_url.clone())
                {
                    let retry_btn = gtk::Button::from_icon_name("view-refresh-symbolic");
                    retry_btn.add_css_class("flat");
                    retry_btn.set_valign(gtk::Align::Center);
                    retry_btn.set_tooltip_text(Some("Baixar novamente"));
                    let url_r = item.url.clone();
                    retry_btn.connect_clicked(move |_| {
                        retry_cb(url_r.clone());
                    });
                    row.add_suffix(&retry_btn);
                }

                if !item.url.is_empty() {
                    let copy_btn = gtk::Button::from_icon_name("edit-copy-symbolic");
                    copy_btn.add_css_class("flat");
                    copy_btn.set_valign(gtk::Align::Center);
                    copy_btn.set_tooltip_text(Some("Copiar link de download"));
                    let url_copy = item.url.clone();
                    copy_btn.connect_clicked(move |btn| {
                        btn.clipboard().set_text(&url_copy);
                    });
                    row.add_suffix(&copy_btn);
                }

                if item.status != klyro_core::DownloadStatus::InProgress {
                    let del_btn = gtk::Button::from_icon_name("user-trash-symbolic");
                    del_btn.add_css_class("flat");
                    del_btn.set_valign(gtk::Align::Center);
                    del_btn.set_tooltip_text(Some("Remover da lista"));
                    let state_del = state.clone();
                    let slot_del = fill_slot.clone();
                    let item_id = item.id;
                    del_btn.connect_clicked(move |_| {
                        let _ = state_del.borrow().storage.remove_download(item_id);
                        if let Some(f) = slot_del.borrow().as_ref() {
                            f();
                        }
                    });
                    row.add_suffix(&del_btn);
                }

                list.append(&row);
            }
        })
    };
    *fill_slot.borrow_mut() = Some(fill.clone());

    fill();
    {
        let fill_c = fill.clone();
        search_entry.connect_search_changed(move |_| fill_c());
    }
    for (btn, mode) in [
        (&f_all, DownloadFilter::All),
        (&f_prog, DownloadFilter::InProgress),
        (&f_done, DownloadFilter::Completed),
        (&f_fail, DownloadFilter::Failed),
    ] {
        let flt_c = active_filter.clone();
        let fill_c = fill.clone();
        btn.connect_toggled(move |b| {
            if b.is_active() {
                flt_c.set(mode);
                fill_c();
            }
        });
    }
    {
        let state_o = state.clone();
        open_dir_btn.connect_clicked(move |_| {
            let dir = state_o.borrow().config.resolved_download_dir();
            let _ = std::fs::create_dir_all(&dir);
            let _ = std::process::Command::new("xdg-open")
                .arg(&dir)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn();
        });
    }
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

/// Constrói o conteúdo da sub-aba **Configurações** organizada em seções,
/// incluindo suporte a temas da loja do Firefox (`.xpi`) e da Chrome Web Store (`.crx`).
pub fn build_settings_content(
    state: SharedState,
    apply_theme: Rc<dyn Fn(ThemeMode)>,
    apply_block_shorts: Rc<dyn Fn(bool)>,
    refresh_visual_theme: Rc<dyn Fn()>,
    apply_ask_download: Rc<dyn Fn(bool)>,
    apply_download_dir: Rc<dyn Fn(std::path::PathBuf)>,
) -> gtk::Widget {
    let scroll = gtk::ScrolledWindow::builder()
        .vexpand(true)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .build();
    let page = gtk::Box::new(gtk::Orientation::Vertical, 18);
    page.add_css_class("klyro-settings-page");
    page.set_margin_top(16);
    page.set_margin_bottom(28);
    page.set_margin_start(16);
    page.set_margin_end(16);

    let cfg = state.borrow().config.clone();
    let rules = state.borrow().adblock.rule_count();
    let themes_dir = state.borrow().paths.themes_dir.clone();

    // ==================== 1. Aparência & Temas (Firefox / Chrome) ====================
    let appearance_group = adw::PreferencesGroup::builder()
        .title("Aparência e temas")
        .description("Use temas integrados ou importe direto da loja do Firefox (.xpi) e da Chrome Web Store (.crx)")
        .build();

    let theme_row = adw::ComboRow::builder().title("Modo base da interface").build();
    let themes = gtk::StringList::new(&["Escuro", "Claro", "Seguir sistema"]);
    theme_row.set_model(Some(&themes));
    theme_row.set_selected(match cfg.theme {
        ThemeMode::Dark => 0,
        ThemeMode::Light => 1,
        ThemeMode::System => 2,
    });
    appearance_group.add(&theme_row);

    // Preset / tema instalado
    let theme_ids: std::rc::Rc<std::cell::RefCell<Vec<Option<String>>>> =
        std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let preset_row = adw::ComboRow::builder()
        .title("Tema ativo")
        .subtitle("Aplica na hora, sem reiniciar")
        .build();
    let remove_theme_btn = gtk::Button::from_icon_name("user-trash-symbolic");
    remove_theme_btn.set_valign(gtk::Align::Center);
    remove_theme_btn.add_css_class("flat");
    remove_theme_btn.set_tooltip_text(Some("Remover tema instalado"));
    preset_row.add_suffix(&remove_theme_btn);

    let suppressing_preset = Rc::new(Cell::new(false));
    let rebuild_theme_model: Rc<dyn Fn(Option<&str>)> = {
        let preset_row = preset_row.clone();
        let theme_ids = theme_ids.clone();
        let themes_dir = themes_dir.clone();
        let remove_btn = remove_theme_btn.clone();
        let sup = suppressing_preset.clone();
        Rc::new(move |selected_id: Option<&str>| {
            sup.set(true);
            let mut labels: Vec<String> = vec!["Padrão do sistema Klyro".to_string()];
            let mut ids: Vec<Option<String>> = vec![None];
            for t in KlyroTheme::builtins() {
                labels.push(format!("{} (Integrado)", t.name));
                ids.push(Some(t.id));
            }
            for t in list_installed_themes(&themes_dir) {
                labels.push(format!("{} ({})", t.name, t.source.label()));
                ids.push(Some(t.id));
            }
            let str_refs: Vec<&str> = labels.iter().map(String::as_str).collect();
            let model = gtk::StringList::new(&str_refs);
            preset_row.set_model(Some(&model));
            let sel_idx = ids
                .iter()
                .position(|id| id.as_deref() == selected_id)
                .unwrap_or(0);
            preset_row.set_selected(sel_idx as u32);
            let is_installed = selected_id.is_some_and(|id| {
                !KlyroTheme::builtins().iter().any(|b| b.id == id)
            });
            remove_btn.set_sensitive(is_installed);
            *theme_ids.borrow_mut() = ids;
            sup.set(false);
        })
    };
    rebuild_theme_model(cfg.theme_id.as_deref());
    appearance_group.add(&preset_row);

    // Cor de destaque opcional
    let accent_presets: &[(&str, Option<&str>)] = &[
        ("Padrão do tema", None),
        ("Esmeralda", Some("#34d399")),
        ("Azul", Some("#60a5fa")),
        ("Violeta", Some("#a78bfa")),
        ("Rosa", Some("#f472b6")),
        ("Âmbar", Some("#fbbf24")),
        ("Vermelho", Some("#f87171")),
    ];
    let accent_labels: Vec<&str> = accent_presets.iter().map(|(l, _)| *l).collect();
    let accent_row = adw::ComboRow::builder()
        .title("Cor de destaque")
        .build();
    accent_row.set_model(Some(&gtk::StringList::new(&accent_labels)));
    let cur_accent_idx = cfg
        .accent_color
        .as_deref()
        .and_then(|c| parse_hex_color(c))
        .and_then(|hex| accent_presets.iter().position(|(_, v)| *v == Some(hex.as_str())))
        .unwrap_or(0);
    accent_row.set_selected(cur_accent_idx as u32);
    appearance_group.add(&accent_row);

    // Instalar tema da loja do Firefox ou Chrome
    let store_row = adw::ActionRow::builder()
        .title("Instalar da loja do Firefox ou Chrome")
        .subtitle("Cole a URL do tema (addons.mozilla.org ou chromewebstore.google.com)")
        .use_markup(false)
        .build();
    let store_entry = gtk::Entry::builder()
        .placeholder_text("https://addons.mozilla.org/... ou chromewebstore...")
        .hexpand(true)
        .valign(gtk::Align::Center)
        .build();
    let store_install_btn = gtk::Button::with_label("Instalar");
    store_install_btn.add_css_class("suggested-action");
    store_install_btn.set_valign(gtk::Align::Center);
    let store_file_btn = gtk::Button::with_label(".xpi/.crx");
    store_file_btn.set_valign(gtk::Align::Center);
    store_file_btn.set_tooltip_text(Some("Importar arquivo de tema .xpi, .crx ou .zip"));
    let store_box = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    store_box.set_margin_top(6);
    store_box.set_margin_bottom(6);
    store_box.set_margin_start(12);
    store_box.set_margin_end(12);
    store_box.append(&store_entry);
    store_box.append(&store_install_btn);
    store_box.append(&store_file_btn);
    appearance_group.add(&store_row);
    appearance_group.add(&store_box);

    // Buscar direto na loja do Firefox (AMO API v5)
    let ff_search_box = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    ff_search_box.set_margin_top(4);
    ff_search_box.set_margin_bottom(4);
    ff_search_box.set_margin_start(12);
    ff_search_box.set_margin_end(12);
    let ff_search_entry = gtk::SearchEntry::builder()
        .placeholder_text("Buscar temas na loja do Firefox (ex.: dark, nord, catppuccin)...")
        .hexpand(true)
        .build();
    let ff_search_btn = gtk::Button::with_label("Buscar");
    ff_search_box.append(&ff_search_entry);
    ff_search_box.append(&ff_search_btn);
    appearance_group.add(&ff_search_box);

    let theme_feedback = gtk::Label::builder()
        .xalign(0.0)
        .wrap(true)
        .visible(false)
        .margin_start(12)
        .margin_end(12)
        .css_classes(["dim-label"])
        .build();
    appearance_group.add(&theme_feedback);

    let ff_results_list = gtk::ListBox::new();
    ff_results_list.add_css_class("boxed-list");
    ff_results_list.set_selection_mode(gtk::SelectionMode::None);
    ff_results_list.set_visible(false);
    appearance_group.add(&ff_results_list);

    let force_dark_row = adw::SwitchRow::builder()
        .title("Forçar modo escuro em todos os sites")
        .subtitle("Inversão seletiva do Chromium (preserva fotos e vídeos; reinicie ao alterar)")
        .active(cfg.force_dark_web)
        .build();
    appearance_group.add(&force_dark_row);

    page.append(&appearance_group);

    // ==================== 2. Navegação & Busca ====================
    let nav_group = adw::PreferencesGroup::builder()
        .title("Navegação e busca")
        .build();
    let search_row = adw::ComboRow::builder().title("Mecanismo de busca padrão").build();
    let engines = gtk::StringList::new(&["Bing", "Google", "DuckDuckGo", "Brave Search"]);
    search_row.set_model(Some(&engines));
    search_row.set_selected(match cfg.search_engine {
        SearchEngine::Bing => 0,
        SearchEngine::Google => 1,
        SearchEngine::DuckDuckGo => 2,
        SearchEngine::Brave => 3,
    });
    nav_group.add(&search_row);

    let ask_dl_row = adw::SwitchRow::builder()
        .title("Perguntar antes de baixar")
        .subtitle("Abre janela para confirmar o download e escolher onde salvar")
        .active(cfg.ask_before_download)
        .build();
    nav_group.add(&ask_dl_row);

    let dl_dir_row = adw::ActionRow::builder()
        .title("Pasta padrão de downloads")
        .subtitle(cfg.resolved_download_dir().display().to_string())
        .use_markup(false)
        .build();
    let change_dl_dir_btn = gtk::Button::with_label("Alterar…");
    change_dl_dir_btn.set_valign(gtk::Align::Center);
    dl_dir_row.add_suffix(&change_dl_dir_btn);
    nav_group.add(&dl_dir_row);

    page.append(&nav_group);

    // ==================== 3. Privacidade & Adblock ====================
    let priv_group = adw::PreferencesGroup::builder()
        .title("Privacidade e bloqueio")
        .build();
    let adblock_row = adw::SwitchRow::builder()
        .title("Adblock nativo (adblock-rust + CSS cosmético)")
        .subtitle(format!(
            "{} regras ativas (EasyList, EasyPrivacy, uBlock, Peter Lowe)",
            fmt_pt_num(rules)
        ))
        .use_markup(false)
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
    priv_group.add(&adblock_row);

    let block_shorts_row = adw::SwitchRow::builder()
        .title("Bloquear YouTube Shorts")
        .subtitle("Esconde prateleiras, cards, aba do canal e menu Shorts (efeito imediato)")
        .active(cfg.block_youtube_shorts)
        .build();
    priv_group.add(&block_shorts_row);

    let secure_dns_row = adw::SwitchRow::builder()
        .title("DNS seguro: Cloudflare 1.1.1.1 + Google 8.8.8.8")
        .subtitle("Usa 1.1.1.1 como DNS principal e 8.8.8.8 como fallback automático via DoH")
        .active(cfg.secure_dns_enabled)
        .build();
    priv_group.add(&secure_dns_row);
    page.append(&priv_group);

    // ==================== 4. Desempenho & Sessão ====================
    let perf_group = adw::PreferencesGroup::builder()
        .title("Desempenho e sessão")
        .build();
    let hib_row = adw::SwitchRow::builder()
        .title("Hibernar abas inativas automaticamente")
        .subtitle("Nunca hiberna aba ativa, fixada, anônima ou com áudio")
        .active(cfg.hibernation_enabled)
        .build();
    perf_group.add(&hib_row);

    let hib_min_row = adw::SpinRow::with_range(1.0, 120.0, 1.0);
    hib_min_row.set_title("Tempo para hibernar (minutos)");
    hib_min_row.set_value(cfg.hibernation_minutes as f64);
    perf_group.add(&hib_min_row);

    let restore_row = adw::SwitchRow::builder()
        .title("Restaurar abas ao reabrir")
        .active(cfg.restore_session)
        .build();
    perf_group.add(&restore_row);

    let vaapi_row = adw::SwitchRow::builder()
        .title("Decode de vídeo por hardware (VA-API)")
        .subtitle("Recomendado para GPUs AMD/Intel e economia no modo power saver")
        .active(cfg.hardware_video_decode)
        .build();
    perf_group.add(&vaapi_row);

    let quic_row = adw::SwitchRow::builder()
        .title("HTTP/3 (QUIC)")
        .active(cfg.enable_quic)
        .build();
    perf_group.add(&quic_row);

    let low_ram_row = adw::SwitchRow::builder()
        .title("Modo RAM reduzida")
        .subtitle("Limita caches e processos renderer em segundo plano")
        .active(cfg.low_ram_mode)
        .build();
    perf_group.add(&low_ram_row);
    page.append(&perf_group);

    scroll.set_child(Some(&page));

    // Helper para instalar e aplicar um tema após download/arquivo.
    let apply_installed_theme: Rc<dyn Fn(KlyroTheme)> = {
        let state = state.clone();
        let rebuild = rebuild_theme_model.clone();
        let rvt = refresh_visual_theme.clone();
        let fb = theme_feedback.clone();
        let theme_row = theme_row.clone();
        let apply_theme_cb = apply_theme.clone();
        Rc::new(move |t: KlyroTheme| {
            let mode = if t.is_dark {
                ThemeMode::Dark
            } else {
                ThemeMode::Light
            };
            let id = t.id.clone();
            {
                let mut st = state.borrow_mut();
                st.config.theme_id = Some(id.clone());
                st.config.theme = mode;
                st.persist_config();
            }
            theme_row.set_selected(match mode {
                ThemeMode::Dark => 0,
                ThemeMode::Light => 1,
                ThemeMode::System => 2,
            });
            rebuild(Some(&id));
            apply_theme_cb(mode);
            rvt();
            fb.set_text(&format!("Tema \"{}\" ({}) aplicado!", t.name, t.source.label()));
            fb.set_visible(true);
        })
    };

    // ---- Sinais de aparência & temas ----
    {
        let state = state.clone();
        let rvt = refresh_visual_theme.clone();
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
            rvt();
        });
    }
    {
        let state = state.clone();
        let theme_ids = theme_ids.clone();
        let rvt = refresh_visual_theme.clone();
        let remove_btn = remove_theme_btn.clone();
        let sup = suppressing_preset.clone();
        preset_row.connect_selected_notify(move |r| {
            if sup.get() {
                return;
            }
            let sel = r.selected() as usize;
            let chosen = theme_ids.borrow().get(sel).cloned().flatten();
            {
                let mut st = state.borrow_mut();
                st.config.theme_id = chosen.clone();
                st.persist_config();
            }
            let is_installed = chosen.as_deref().is_some_and(|id| {
                !KlyroTheme::builtins().iter().any(|b| b.id == id)
            });
            remove_btn.set_sensitive(is_installed);
            rvt();
        });
    }
    {
        let state = state.clone();
        let rebuild = rebuild_theme_model.clone();
        let rvt = refresh_visual_theme.clone();
        let fb = theme_feedback.clone();
        remove_theme_btn.connect_clicked(move |_| {
            let cur = state.borrow().config.theme_id.clone();
            if let Some(id) = cur {
                let dir = state.borrow().paths.themes_dir.clone();
                match delete_installed_theme(&dir, &id) {
                    Ok(_) => {
                        {
                            let mut st = state.borrow_mut();
                            st.config.theme_id = None;
                            st.persist_config();
                        }
                        rebuild(None);
                        rvt();
                        fb.set_text("Tema removido.");
                        fb.set_visible(true);
                    }
                    Err(e) => {
                        fb.set_text(&format!("Falha ao remover tema: {e}"));
                        fb.set_visible(true);
                    }
                }
            }
        });
    }
    {
        let state = state.clone();
        let rvt = refresh_visual_theme.clone();
        accent_row.connect_selected_notify(move |r| {
            let hex = match r.selected() {
                1 => Some("#34d399"),
                2 => Some("#60a5fa"),
                3 => Some("#a78bfa"),
                4 => Some("#f472b6"),
                5 => Some("#fbbf24"),
                6 => Some("#f87171"),
                _ => None,
            };
            {
                let mut st = state.borrow_mut();
                st.config.accent_color = hex.map(ToString::to_string);
                st.persist_config();
            }
            rvt();
        });
    }
    {
        let state = state.clone();
        let entry = store_entry.clone();
        let fb = theme_feedback.clone();
        let apply_it = apply_installed_theme.clone();
        store_install_btn.connect_clicked(move |btn| {
            let input = entry.text().to_string();
            if input.trim().is_empty() {
                fb.set_text("Cole um link da loja do Firefox ou da Chrome Web Store.");
                fb.set_visible(true);
                return;
            }
            let dir = state.borrow().paths.themes_dir.clone();
            btn.set_sensitive(false);
            fb.set_text("Baixando e instalando tema...");
            fb.set_visible(true);

            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let _ = tx.send(super::theme_store::install_from_store(&dir, &input));
            });

            let btn_c = btn.clone();
            let fb_c = fb.clone();
            let apply_c = apply_it.clone();
            gtk::glib::timeout_add_local(std::time::Duration::from_millis(80), move || {
                match rx.try_recv() {
                    Ok(Ok(theme)) => {
                        btn_c.set_sensitive(true);
                        apply_c(theme);
                        gtk::glib::ControlFlow::Break
                    }
                    Ok(Err(err)) => {
                        btn_c.set_sensitive(true);
                        fb_c.set_text(&format!("Falha ao instalar tema: {err}"));
                        fb_c.set_visible(true);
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
        let state = state.clone();
        let fb = theme_feedback.clone();
        let apply_it = apply_installed_theme.clone();
        store_file_btn.connect_clicked(move |btn| {
            let filter = gtk::FileFilter::new();
            filter.set_name(Some("Temas Firefox / Chrome (*.xpi, *.crx, *.zip)"));
            filter.add_pattern("*.xpi");
            filter.add_pattern("*.crx");
            filter.add_pattern("*.zip");
            let filters = gtk::gio::ListStore::new::<gtk::FileFilter>();
            filters.append(&filter);
            let dialog = gtk::FileDialog::builder()
                .title("Importar tema (.xpi / .crx / .zip)")
                .filters(&filters)
                .build();
            let parent = btn.root().and_then(|r| r.downcast::<gtk::Window>().ok());
            let dir = state.borrow().paths.themes_dir.clone();
            let fb_c = fb.clone();
            let apply_c = apply_it.clone();
            dialog.open(parent.as_ref(), gtk::gio::Cancellable::NONE, move |res| {
                if let Ok(file) = res
                    && let Some(path) = file.path()
                {
                    match super::theme_store::install_from_local_file(&dir, &path) {
                        Ok(theme) => apply_c(theme),
                        Err(err) => {
                            fb_c.set_text(&format!("Falha ao importar tema: {err}"));
                            fb_c.set_visible(true);
                        }
                    }
                }
            });
        });
    }
    {
        let state = state.clone();
        let entry = ff_search_entry.clone();
        let results_list = ff_results_list.clone();
        let fb = theme_feedback.clone();
        let apply_it = apply_installed_theme.clone();
        let run_search: Rc<dyn Fn()> = Rc::new(move || {
            let q = entry.text().to_string();
            fb.set_text("Buscando temas na loja do Firefox...");
            fb.set_visible(true);
            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let _ = tx.send(super::theme_store::search_firefox_themes(&q));
            });
            let list_c = results_list.clone();
            let fb_c = fb.clone();
            let st_c = state.clone();
            let apply_c = apply_it.clone();
            gtk::glib::timeout_add_local(std::time::Duration::from_millis(80), move || {
                match rx.try_recv() {
                    Ok(Ok(items)) => {
                        while let Some(c) = list_c.first_child() {
                            list_c.remove(&c);
                        }
                        if items.is_empty() {
                            fb_c.set_text("Nenhum tema encontrado na loja do Firefox.");
                            list_c.set_visible(false);
                            return gtk::glib::ControlFlow::Break;
                        }
                        fb_c.set_text(&format!("{} temas encontrados na loja do Firefox.", items.len()));
                        list_c.set_visible(true);
                        for item in items {
                            let row = adw::ActionRow::builder()
                                .title(&item.name)
                                .subtitle(&item.summary)
                                .use_markup(false)
                                .build();
                            let inst_btn = gtk::Button::with_label("Usar");
                            inst_btn.set_valign(gtk::Align::Center);
                            let slug = item.slug.clone();
                            let dir = st_c.borrow().paths.themes_dir.clone();
                            let fb_i = fb_c.clone();
                            let apply_i = apply_c.clone();
                            inst_btn.connect_clicked(move |b| {
                                b.set_sensitive(false);
                                fb_i.set_text("Instalando tema do Firefox...");
                                fb_i.set_visible(true);
                                let (itx, irx) = std::sync::mpsc::channel();
                                let dir_bg = dir.clone();
                                let slug_bg = slug.clone();
                                std::thread::spawn(move || {
                                    let _ = itx.send(super::theme_store::install_from_store(&dir_bg, &slug_bg));
                                });
                                let b_c = b.clone();
                                let fb_i2 = fb_i.clone();
                                let apply_i2 = apply_i.clone();
                                gtk::glib::timeout_add_local(std::time::Duration::from_millis(80), move || {
                                    match irx.try_recv() {
                                        Ok(Ok(t)) => {
                                            b_c.set_sensitive(true);
                                            apply_i2(t);
                                            gtk::glib::ControlFlow::Break
                                        }
                                        Ok(Err(e)) => {
                                            b_c.set_sensitive(true);
                                            fb_i2.set_text(&format!("Erro ao instalar: {e}"));
                                            gtk::glib::ControlFlow::Break
                                        }
                                        Err(std::sync::mpsc::TryRecvError::Empty) => gtk::glib::ControlFlow::Continue,
                                        Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                                            b_c.set_sensitive(true);
                                            gtk::glib::ControlFlow::Break
                                        }
                                    }
                                });
                            });
                            row.add_suffix(&inst_btn);
                            list_c.append(&row);
                        }
                        gtk::glib::ControlFlow::Break
                    }
                    Ok(Err(err)) => {
                        fb_c.set_text(&format!("Erro ao buscar na loja do Firefox: {err}"));
                        gtk::glib::ControlFlow::Break
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => gtk::glib::ControlFlow::Continue,
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => gtk::glib::ControlFlow::Break,
                }
            });
        });
        let rs = run_search.clone();
        ff_search_btn.connect_clicked(move |_| rs());
        ff_search_entry.connect_activate(move |_| run_search());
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
        let apply_ask = apply_ask_download.clone();
        ask_dl_row.connect_active_notify(move |r| {
            let active = r.is_active();
            {
                let mut st = state.borrow_mut();
                st.config.ask_before_download = active;
                st.persist_config();
            }
            apply_ask(active);
        });
    }
    {
        let state = state.clone();
        let dl_dir_row = dl_dir_row.clone();
        let apply_dir = apply_download_dir.clone();
        change_dl_dir_btn.connect_clicked(move |btn| {
            let cur_dir = state.borrow().config.resolved_download_dir();
            let dlg = gtk::FileDialog::builder()
                .title("Selecionar pasta padrão de downloads")
                .modal(true)
                .initial_folder(&gtk::gio::File::for_path(&cur_dir))
                .build();
            let parent_win = btn.root().and_then(|r| r.downcast::<gtk::Window>().ok());
            let st_cb = state.clone();
            let row_cb = dl_dir_row.clone();
            let apply_cb = apply_dir.clone();
            dlg.select_folder(parent_win.as_ref(), gtk::gio::Cancellable::NONE, move |res| {
                if let Ok(folder) = res
                    && let Some(path) = folder.path()
                {
                    row_cb.set_subtitle(&path.display().to_string());
                    {
                        let mut st = st_cb.borrow_mut();
                        st.config.download_dir = Some(path.clone());
                        st.persist_config();
                    }
                    apply_cb(path);
                }
            });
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
                                "{} regras ativas ({n} listas atualizadas)",
                                fmt_pt_num(total)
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
        secure_dns_row.connect_active_notify(move |r| {
            let active = r.is_active();
            let cef_cache_dir = {
                let mut st = state.borrow_mut();
                st.config.secure_dns_enabled = active;
                st.persist_config();
                st.paths.cef_cache_dir.clone()
            };
            klyro_core::sync_cef_local_state_dns(&cef_cache_dir, active);
            crate::cef_host::apply_secure_dns_live(active);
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
            st.persist_session();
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
    refresh_visual_theme: Rc<dyn Fn()>,
    on_cache_cleared: Rc<dyn Fn()>,
    open_url: Rc<dyn Fn(String)>,
    on_subtab_changed: Rc<dyn Fn(&str)>,
    apply_ask_download: Rc<dyn Fn(bool)>,
    apply_download_dir: Rc<dyn Fn(std::path::PathBuf)>,
    cancel_download: Rc<dyn Fn(i64)>,
    retry_download: Rc<dyn Fn(String)>,
    ui_scale: f64,
) -> SettingsTabView {
    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
    root.add_css_class("klyro-internal-page");
    root.set_hexpand(true);
    root.set_vexpand(true);

    let stack = adw::ViewStack::new();
    stack.set_vexpand(true);
    stack.set_hexpand(true);

    let settings_w = build_settings_content(
        state.clone(),
        apply_theme,
        apply_block_shorts,
        refresh_visual_theme,
        apply_ask_download,
        apply_download_dir,
    );
    let (hist_w, refresh_hist) =
        build_history_content(state.clone(), open_url.clone(), None, Some(on_cache_cleared));
    let (bm_w, refresh_bm) = build_bookmarks_content(state.clone(), open_url.clone(), None);
    let (dl_w, refresh_dl) = build_downloads_content(
        state,
        Some(open_url),
        Some(cancel_download),
        Some(retry_download),
    );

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
        refresh_downloads: refresh_dl,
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
    let (hist_w, _) = build_history_content(state, open_url, Some(close_cb), None);
    stack.add_titled(&bm_w, Some("bookmarks"), "Favoritos");
    stack.add_titled(&hist_w, Some("history"), "Histórico");
    root.append(&stack);
    win.set_content(Some(&root));
    win.present();
}

/// Diálogo do gerenciador de downloads.
#[allow(dead_code)]
pub fn show_downloads_dialog(parent: &adw::ApplicationWindow, state: SharedState) {
    let win = make_dialog_window(parent, "Downloads", 600, 460);
    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
    root.append(&adw::HeaderBar::new());
    let (dl_w, _) = build_downloads_content(state, None, None, None);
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
    refresh_visual_theme: Rc<dyn Fn()>,
) {
    let win = make_dialog_window(parent, "Configurações — Klyro", 540, 520);
    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
    root.append(&adw::HeaderBar::new());
    root.append(&build_settings_content(
        state,
        apply_theme,
        apply_block_shorts,
        refresh_visual_theme,
        Rc::new(|_| {}),
        Rc::new(|_| {}),
    ));
    win.set_content(Some(&root));
    win.present();
}
