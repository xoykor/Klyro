use crate::platform::copy_secret_with_auto_clear;
use crate::ui::state::SharedState;
use adw::prelude::*;
use klyro_core::{
    SearchEngine, ThemeMode, discover_firefox_profiles, generate_password,
    import_bookmarks_from_profile, import_history_from_profile, import_passwords_from_csv,
    import_passwords_from_profile,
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

/// Gerenciador de senhas integrado ao KWallet / Secret Service.
pub fn show_passwords_dialog(parent: &adw::ApplicationWindow, state: SharedState) {
    let win = make_dialog_window(parent, "Cofre de Senhas — Klyro", 640, 520);

    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let header = adw::HeaderBar::new();
    let add_btn = gtk::Button::from_icon_name("list-add-symbolic");
    add_btn.set_tooltip_text(Some("Adicionar credencial"));
    header.pack_end(&add_btn);
    root.append(&header);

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

    root.append(&content);
    win.set_content(Some(&root));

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
                    Ok(vault) => match import_passwords_from_profile(vault, &profile.path, pw_opt) {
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

/// Diálogo de Favoritos & Histórico.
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

    // Aba Favoritos
    let bm_box = gtk::Box::new(gtk::Orientation::Vertical, 8);
    bm_box.set_margin_top(10);
    bm_box.set_margin_bottom(10);
    bm_box.set_margin_start(12);
    bm_box.set_margin_end(12);
    let bm_search = gtk::SearchEntry::builder().placeholder_text("Buscar favoritos...").build();
    let bm_scroll = gtk::ScrolledWindow::builder().vexpand(true).build();
    let bm_list = gtk::ListBox::new();
    bm_list.add_css_class("boxed-list");
    bm_scroll.set_child(Some(&bm_list));
    bm_box.append(&bm_search);
    bm_box.append(&bm_scroll);
    stack.add_titled(&bm_box, Some("bookmarks"), "Favoritos");

    // Aba Histórico
    let hist_box = gtk::Box::new(gtk::Orientation::Vertical, 8);
    hist_box.set_margin_top(10);
    hist_box.set_margin_bottom(10);
    hist_box.set_margin_start(12);
    hist_box.set_margin_end(12);
    let hist_top = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let hist_search = gtk::SearchEntry::builder()
        .placeholder_text("Buscar histórico...")
        .hexpand(true)
        .build();
    let clear_hist_btn = gtk::Button::with_label("Limpar");
    hist_top.append(&hist_search);
    hist_top.append(&clear_hist_btn);
    let hist_scroll = gtk::ScrolledWindow::builder().vexpand(true).build();
    let hist_list = gtk::ListBox::new();
    hist_list.add_css_class("boxed-list");
    hist_scroll.set_child(Some(&hist_list));
    hist_box.append(&hist_top);
    hist_box.append(&hist_scroll);
    stack.add_titled(&hist_box, Some("history"), "Histórico");

    root.append(&stack);
    win.set_content(Some(&root));

    let fill_bookmarks: Rc<dyn Fn(&str)> = {
        let state = state.clone();
        let bm_list = bm_list.clone();
        let open_url = open_url.clone();
        let win_w = win.downgrade();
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
                let row = adw::ActionRow::builder()
                    .title(&item.title)
                    .subtitle(&format!("{} • {}", item.folder, item.url))
                    .activatable(true)
                    .build();
                let url = item.url.clone();
                let open_cb = open_url.clone();
                let ww = win_w.clone();
                row.connect_activated(move |_| {
                    open_cb(url.clone());
                    if let Some(w) = ww.upgrade() {
                        w.close();
                    }
                });
                bm_list.append(&row);
            }
        })
    };

    let fill_history: Rc<dyn Fn(&str)> = {
        let state = state.clone();
        let hist_list = hist_list.clone();
        let open_url = open_url.clone();
        let win_w = win.downgrade();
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
                let title = if item.title.is_empty() { &item.url } else { &item.title };
                let row = adw::ActionRow::builder()
                    .title(title)
                    .subtitle(&format!("{} ({}x)", item.url, item.visit_count))
                    .activatable(true)
                    .build();
                let url = item.url.clone();
                let open_cb = open_url.clone();
                let ww = win_w.clone();
                row.connect_activated(move |_| {
                    open_cb(url.clone());
                    if let Some(w) = ww.upgrade() {
                        w.close();
                    }
                });
                hist_list.append(&row);
            }
        })
    };

    fill_bookmarks("");
    fill_history("");

    {
        let f = fill_bookmarks.clone();
        bm_search.connect_search_changed(move |e| f(&e.text()));
    }
    {
        let f = fill_history.clone();
        hist_search.connect_search_changed(move |e| f(&e.text()));
    }
    {
        let state = state.clone();
        let f = fill_history.clone();
        clear_hist_btn.connect_clicked(move |_| {
            let _ = state.borrow().storage.clear_history();
            f("");
        });
    }

    win.present();
}

/// Diálogo do gerenciador de downloads.
pub fn show_downloads_dialog(parent: &adw::ApplicationWindow, state: SharedState) {
    let win = make_dialog_window(parent, "Downloads", 520, 420);
    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let header = adw::HeaderBar::new();
    let clear_btn = gtk::Button::with_label("Limpar concluídos");
    header.pack_end(&clear_btn);
    root.append(&header);

    let scroll = gtk::ScrolledWindow::builder().vexpand(true).build();
    let list = gtk::ListBox::new();
    list.add_css_class("boxed-list");
    list.set_margin_top(12);
    list.set_margin_bottom(12);
    list.set_margin_start(14);
    list.set_margin_end(14);
    scroll.set_child(Some(&list));
    root.append(&scroll);
    win.set_content(Some(&root));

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
                let row = adw::ActionRow::builder()
                    .title(&item.file_path)
                    .subtitle(&format!("{} — {}", item.status.label(), item.url))
                    .build();
                list.append(&row);
            }
        })
    };

    fill();
    clear_btn.connect_clicked(move |_| {
        let _ = state.borrow().storage.clear_completed_downloads();
        fill();
    });

    win.present();
}

/// Diálogo de configurações do Klyro.
pub fn show_settings_dialog(
    parent: &adw::ApplicationWindow,
    state: SharedState,
    apply_theme: Rc<dyn Fn(ThemeMode)>,
) {
    let win = make_dialog_window(parent, "Configurações — Klyro", 540, 520);
    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
    root.append(&adw::HeaderBar::new());

    let scroll = gtk::ScrolledWindow::builder().vexpand(true).build();
    let page = gtk::Box::new(gtk::Orientation::Vertical, 14);
    page.set_margin_top(14);
    page.set_margin_bottom(14);
    page.set_margin_start(16);
    page.set_margin_end(16);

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
    root.append(&scroll);
    win.set_content(Some(&root));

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

    win.present();
}
