use crate::cef_host::CefHost;
use crate::platform::extract_xid;
use crate::ui::state::SharedState;
use adw::prelude::*;
use klyro_core::TabId;
use std::cell::RefCell;
use std::rc::Rc;

/// Popover do menu de contexto de abas atualmente aberto. Mantido em um
/// `thread_local` (tudo roda na thread da UI) para que (a) abrir um novo menu
/// feche o anterior (evita popovers duplicados) e (b) o pump de eventos possa
/// saber se um menu está aberto e não reconstruir as abas (destruindo o anchor
/// do popover) enquanto ele está visível.
thread_local! {
    static OPEN_TAB_MENU: RefCell<Option<gtk::Popover>> = const { RefCell::new(None) };
}

/// Fecha o menu de contexto de abas aberto, se houver.
pub fn dismiss_open_tab_menu() {
    OPEN_TAB_MENU.with(|cell| {
        if let Some(pop) = cell.borrow_mut().take() {
            pop.popdown();
        }
    });
}

/// Indica se há um menu de contexto de abas aberto. Quando verdadeiro,
/// `rebuild_tabs` não deve reconstruir as abas (destruiria o anchor do popover).
pub fn is_tab_menu_open() -> bool {
    OPEN_TAB_MENU
        .with(|cell| cell.borrow().as_ref().is_some_and(|p| p.property::<bool>("visible")))
}

/// Constrói e exibe o menu de contexto completo (botão direito) estilo Firefox para uma aba.
pub fn show_tab_context_menu(
    anchor: &impl IsA<gtk::Widget>,
    tab_id: TabId,
    state: SharedState,
    cef_host: Rc<RefCell<CefHost>>,
    viewport: gtk::Box,
    rebuild_tabs: Rc<dyn Fn()>,
    focus_url_bar: Rc<dyn Fn(bool)>,
) {
    // Evita dois menus empilhados: fecha qualquer menu anterior antes de abrir.
    dismiss_open_tab_menu();
    let (pinned, incognito, muted, hibernated, url, title, is_bookmarked, dup_count, can_reopen, has_below) = {
        let st = state.borrow();
        let Some(tab) = st.tabs.get(tab_id) else {
            return;
        };
        let has_below = st
            .tabs
            .tabs()
            .iter()
            .position(|t| t.id == tab_id)
            .is_some_and(|p| p + 1 < st.tabs.tabs().len());
        (
            tab.pinned,
            tab.incognito,
            tab.muted,
            tab.hibernated,
            tab.url.clone(),
            tab.display_title().to_string(),
            st.storage.is_bookmarked(&tab.url),
            st.tabs.count_duplicate_tabs(),
            st.tabs.can_reopen_closed(),
            has_below,
        )
    };

    // Garante que o popover receba eventos sem o Chromium filho segurar foco.
    // Chamado no gesto de `released` (antes disto), nunca durante o processamento
    // do clique, para não perturbar a entrega de eventos de ponteiro.
    cef_host
        .borrow()
        .release_focus_to_gtk(extract_xid(&viewport));

    let popover = gtk::Popover::builder()
        .has_arrow(false)
        .autohide(true)
        .position(gtk::PositionType::Right)
        .build();
    popover.add_css_class("klyro-ctx-menu");
    popover.set_parent(anchor);

    // Registra o popover aberto para que abrir um novo menu feche este e para que
    // `rebuild_tabs` saiba que não deve destruir o anchor enquanto o menu está visível.
    OPEN_TAB_MENU.with(|cell| {
        *cell.borrow_mut() = Some(popover.clone());
    });

    let pop_weak = popover.downgrade();
    popover.connect_closed(move |_| {
        // Limpa o registro apenas se este ainda for o popover aberto.
        OPEN_TAB_MENU.with(|cell| {
            let is_current = cell.borrow().as_ref().is_some_and(|p| {
                pop_weak
                    .upgrade()
                    .is_some_and(|w| w == *p)
            });
            if is_current {
                *cell.borrow_mut() = None;
            }
        });
        if let Some(p) = pop_weak.upgrade() {
            p.unparent();
        }
    });

    let menu = gtk::Box::new(gtk::Orientation::Vertical, 2);
    menu.set_size_request(236, -1);

    let add_sep = |m: &gtk::Box| {
        let sep = gtk::Separator::new(gtk::Orientation::Horizontal);
        sep.add_css_class("klyro-ctx-sep");
        m.append(&sep);
    };

    let add_item = |m: &gtk::Box,
                    label: &str,
                    enabled: bool,
                    danger: bool,
                    on_click: Box<dyn Fn()>| {
        let btn = gtk::Button::new();
        btn.add_css_class("flat");
        btn.add_css_class("klyro-ctx-item");
        if danger {
            btn.add_css_class("danger");
        }
        let lbl = gtk::Label::new(Some(label));
        lbl.set_xalign(0.0);
        btn.set_child(Some(&lbl));
        btn.set_sensitive(enabled);
        let pop = popover.downgrade();
        btn.connect_clicked(move |_| {
            if let Some(p) = pop.upgrade() {
                p.popdown();
            }
            on_click();
        });
        m.append(&btn);
    };

    // ---- Criação ----
    {
        let st = state.clone();
        let host = cef_host.clone();
        let vp = viewport.clone();
        let rb = rebuild_tabs.clone();
        let fu = focus_url_bar.clone();
        add_item(
            &menu,
            "Nova aba abaixo",
            true,
            false,
            Box::new(move || {
                let (id, home) = {
                    let mut s = st.borrow_mut();
                    let h = s.config.home_url.clone();
                    let id = s.tabs.create_tab_after(tab_id, h.clone(), false, true);
                    s.persist_session();
                    (id, h)
                };
                let xid = extract_xid(&vp);
                let mut h = host.borrow_mut();
                if !crate::ui::is_blank_or_internal(&home) {
                    h.ensure_browser(id, &home, false, xid);
                }
                h.set_active_tab(id);
                h.release_focus_to_gtk(xid);
                drop(h);
                rb();
                fu(true);
            }),
        );
    }
    {
        let st = state.clone();
        let host = cef_host.clone();
        let vp = viewport.clone();
        let rb = rebuild_tabs.clone();
        let fu = focus_url_bar.clone();
        add_item(
            &menu,
            "Nova aba anônima abaixo",
            true,
            false,
            Box::new(move || {
                let id = st
                    .borrow_mut()
                    .tabs
                    .create_tab_after(tab_id, "about:blank".into(), true, true);
                let xid = extract_xid(&vp);
                let mut h = host.borrow_mut();
                h.set_active_tab(id);
                h.release_focus_to_gtk(xid);
                drop(h);
                rb();
                fu(true);
            }),
        );
    }

    add_sep(&menu);

    // ---- Controle da aba ----
    {
        let host = cef_host.clone();
        add_item(
            &menu,
            "Recarregar aba",
            !hibernated,
            false,
            Box::new(move || {
                host.borrow().reload(tab_id);
            }),
        );
    }
    {
        let st = state.clone();
        let host = cef_host.clone();
        let rb = rebuild_tabs.clone();
        let label = if muted {
            "Reativar som da aba"
        } else {
            "Silenciar aba"
        };
        add_item(
            &menu,
            label,
            true,
            false,
            Box::new(move || {
                if let Some(new_muted) = st.borrow_mut().tabs.toggle_mute(tab_id) {
                    host.borrow().set_audio_muted(tab_id, new_muted);
                }
                rb();
            }),
        );
    }
    {
        let st = state.clone();
        let rb = rebuild_tabs.clone();
        let label = if pinned { "Desafixar aba" } else { "Fixar aba" };
        add_item(
            &menu,
            label,
            true,
            false,
            Box::new(move || {
                st.borrow_mut().tabs.toggle_pin(tab_id);
                st.borrow().persist_session();
                rb();
            }),
        );
    }
    {
        let st = state.clone();
        let host = cef_host.clone();
        let rb = rebuild_tabs.clone();
        let can_unload = !hibernated
            && !incognito
            && !pinned
            && state.borrow().tabs.active_id() != Some(tab_id);
        add_item(
            &menu,
            "Descarregar aba (liberar RAM)",
            can_unload,
            false,
            Box::new(move || {
                if st.borrow_mut().tabs.hibernate_tab(tab_id) {
                    host.borrow_mut().hibernate_tab(tab_id);
                    rb();
                }
            }),
        );
    }
    {
        let st = state.clone();
        let host = cef_host.clone();
        let vp = viewport.clone();
        let rb = rebuild_tabs.clone();
        add_item(
            &menu,
            "Duplicar aba",
            true,
            false,
            Box::new(move || {
                let created = {
                    let mut s = st.borrow_mut();
                    let new_id = s.tabs.duplicate_tab(tab_id);
                    s.persist_session();
                    new_id.and_then(|id| s.tabs.get(id).map(|t| (id, t.url.clone(), t.incognito)))
                };
                if let Some((id, u, incog)) = created {
                    let xid = extract_xid(&vp);
                    let mut h = host.borrow_mut();
                    if crate::ui::is_blank_or_internal(&u) {
                        h.set_active_tab(id);
                        h.release_focus_to_gtk(xid);
                    } else {
                        h.ensure_browser(id, &u, incog, xid);
                        h.set_active_tab(id);
                        h.focus_browser(id);
                    }
                }
                rb();
            }),
        );
    }

    add_sep(&menu);

    // ---- Organização e compartilhamento ----
    {
        let st = state.clone();
        let rb = rebuild_tabs.clone();
        let u = url.clone();
        let t = title.clone();
        let label = if is_bookmarked {
            "Remover dos favoritos"
        } else {
            "Adicionar aos favoritos..."
        };
        add_item(
            &menu,
            label,
            !crate::ui::is_blank_or_internal(&u),
            false,
            Box::new(move || {
                let s = st.borrow();
                if s.storage.is_bookmarked(&u) {
                    let _ = s.storage.remove_bookmark(&u);
                } else {
                    let _ = s.storage.add_bookmark(&u, &t, "Geral");
                }
                drop(s);
                rb();
            }),
        );
    }
    {
        let st = state.clone();
        let rb = rebuild_tabs.clone();
        add_item(
            &menu,
            "Mover para o início",
            true,
            false,
            Box::new(move || {
                st.borrow_mut().tabs.move_tab_to_start(tab_id);
                st.borrow().persist_session();
                rb();
            }),
        );
    }
    {
        let st = state.clone();
        let rb = rebuild_tabs.clone();
        add_item(
            &menu,
            "Mover para o final",
            true,
            false,
            Box::new(move || {
                st.borrow_mut().tabs.move_tab_to_end(tab_id);
                st.borrow().persist_session();
                rb();
            }),
        );
    }
    {
        let vp = viewport.clone();
        let u = url.clone();
        add_item(
            &menu,
            "Copiar link da aba",
            !u.is_empty(),
            false,
            Box::new(move || {
                vp.clipboard().set_text(&u);
            }),
        );
    }

    add_sep(&menu);

    // ---- Fechamento / restauração ----
    {
        let st = state.clone();
        let host = cef_host.clone();
        let vp = viewport.clone();
        let rb = rebuild_tabs.clone();
        add_item(
            &menu,
            "Fechar aba",
            true,
            true,
            Box::new(move || {
                {
                    let mut s = st.borrow_mut();
                    s.tabs.close_tab(tab_id);
                    if s.tabs.tabs().is_empty() {
                        let home = s.config.home_url.clone();
                        s.tabs.create_tab(home, false, false, true);
                    }
                    s.persist_session();
                }
                {
                    let mut h = host.borrow_mut();
                    h.close_tab(tab_id);
                    super::ensure_active_tab_browser(&st, &mut h, &vp);
                }
                rb();
            }),
        );
    }
    {
        let st = state.clone();
        let host = cef_host.clone();
        let vp = viewport.clone();
        let rb = rebuild_tabs.clone();
        let label = format!("Fechar abas duplicadas ({dup_count})");
        add_item(
            &menu,
            &label,
            dup_count > 0,
            false,
            Box::new(move || {
                let ids = {
                    let mut s = st.borrow_mut();
                    let ids = s.tabs.close_duplicate_tabs();
                    s.persist_session();
                    ids
                };
                let mut h = host.borrow_mut();
                for id in ids {
                    h.close_tab(id);
                }
                super::ensure_active_tab_browser(&st, &mut h, &vp);
                drop(h);
                rb();
            }),
        );
    }
    {
        let st = state.clone();
        let host = cef_host.clone();
        let vp = viewport.clone();
        let rb = rebuild_tabs.clone();
        add_item(
            &menu,
            "Fechar outras abas",
            state.borrow().tabs.tabs().len() > 1,
            false,
            Box::new(move || {
                let ids = {
                    let mut s = st.borrow_mut();
                    let ids = s.tabs.close_other_tabs(tab_id);
                    s.persist_session();
                    ids
                };
                let mut h = host.borrow_mut();
                for id in ids {
                    h.close_tab(id);
                }
                super::ensure_active_tab_browser(&st, &mut h, &vp);
                drop(h);
                rb();
            }),
        );
    }
    {
        let st = state.clone();
        let host = cef_host.clone();
        let vp = viewport.clone();
        let rb = rebuild_tabs.clone();
        add_item(
            &menu,
            "Fechar abas abaixo",
            has_below,
            false,
            Box::new(move || {
                let ids = {
                    let mut s = st.borrow_mut();
                    let ids = s.tabs.close_tabs_below(tab_id);
                    s.persist_session();
                    ids
                };
                let mut h = host.borrow_mut();
                for id in ids {
                    h.close_tab(id);
                }
                super::ensure_active_tab_browser(&st, &mut h, &vp);
                drop(h);
                rb();
            }),
        );
    }
    {
        let st = state.clone();
        let host = cef_host.clone();
        let vp = viewport.clone();
        let rb = rebuild_tabs.clone();
        add_item(
            &menu,
            "Reabrir aba fechada (Ctrl+Shift+T)",
            can_reopen,
            false,
            Box::new(move || {
                let reopened = {
                    let mut s = st.borrow_mut();
                    let id = s.tabs.reopen_last_closed();
                    s.persist_session();
                    id.and_then(|id| s.tabs.get(id).map(|t| (id, t.url.clone(), t.incognito)))
                };
                if let Some((id, u, incog)) = reopened {
                    let xid = extract_xid(&vp);
                    let mut h = host.borrow_mut();
                    if crate::ui::is_blank_or_internal(&u) {
                        h.set_active_tab(id);
                        h.release_focus_to_gtk(xid);
                    } else {
                        h.ensure_browser(id, &u, incog, xid);
                        h.set_active_tab(id);
                        h.focus_browser(id);
                    }
                }
                rb();
            }),
        );
    }

    popover.set_child(Some(&menu));
    popover.popup();
}
