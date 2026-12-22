use crate::storage::SessionTab;
use std::time::{Duration, Instant};

pub type TabId = u64;

/// Estado lógico de uma aba na barra vertical do Klyro.
#[derive(Debug, Clone)]
pub struct TabEntry {
    pub id: TabId,
    pub url: String,
    pub title: String,
    pub pinned: bool,
    pub incognito: bool,
    pub hibernated: bool,
    pub is_loading: bool,
    pub is_audible: bool,
    pub muted: bool,
    pub favicon_url: Option<String>,
    pub can_go_back: bool,
    pub can_go_forward: bool,
    pub blocked_count: u64,
    pub last_active: Instant,
}

impl TabEntry {
    pub fn display_title(&self) -> &str {
        if !self.title.trim().is_empty() && self.title != "about:blank" {
            &self.title
        } else if !self.url.is_empty() && self.url != "about:blank" {
            &self.url
        } else if self.incognito {
            "Nova aba anônima"
        } else {
            "Nova aba"
        }
    }

    /// Extrai o contador de notificações não lidas do início do título da aba
    /// (ex.: `"(3) WhatsApp"` → `Some(3)`, `"(99+) WhatsApp"` → `Some(100)`).
    pub fn unread_count(&self) -> Option<u32> {
        let s = self.title.trim_start();
        let rest = s.strip_prefix('(')?;
        let close = rest.find(')')?;
        let inner = rest[..close].trim();
        let (num_str, has_plus) = match inner.strip_suffix('+') {
            Some(n) => (n.trim(), true),
            None => (inner, false),
        };
        if num_str.is_empty() || !num_str.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let val = num_str.parse::<u32>().ok()?;
        if val == 0 {
            return None;
        }
        if has_plus && val >= 99 {
            Some(100)
        } else {
            Some(val)
        }
    }

    pub fn is_hibernation_eligible(&self, is_active: bool, timeout: Duration) -> bool {
        !is_active
            && !self.pinned
            && !self.incognito
            && !self.is_audible
            && !self.hibernated
            && self.last_active.elapsed() >= timeout
    }
}

/// Gerenciador de abas e agendador de hibernação automática.
#[derive(Debug)]
pub struct TabManager {
    tabs: Vec<TabEntry>,
    active_id: Option<TabId>,
    closed_tabs: Vec<TabEntry>,
    next_id: TabId,
}

impl Default for TabManager {
    fn default() -> Self {
        Self::new()
    }
}

impl TabManager {
    pub fn new() -> Self {
        Self {
            tabs: Vec::new(),
            active_id: None,
            closed_tabs: Vec::new(),
            next_id: 1,
        }
    }

    pub fn can_reopen_closed(&self) -> bool {
        !self.closed_tabs.is_empty()
    }

    pub fn tabs(&self) -> &[TabEntry] {
        &self.tabs
    }

    pub fn active_id(&self) -> Option<TabId> {
        self.active_id
    }

    pub fn active_tab(&self) -> Option<&TabEntry> {
        let id = self.active_id?;
        self.tabs.iter().find(|t| t.id == id)
    }

    pub fn get(&self, id: TabId) -> Option<&TabEntry> {
        self.tabs.iter().find(|t| t.id == id)
    }

    pub fn get_mut(&mut self, id: TabId) -> Option<&mut TabEntry> {
        self.tabs.iter_mut().find(|t| t.id == id)
    }

    pub fn create_tab(&mut self, url: String, pinned: bool, incognito: bool, activate: bool) -> TabId {
        let id = self.next_id;
        self.next_id += 1;
        let pinned = pinned && !incognito;
        let entry = TabEntry {
            id,
            url,
            title: if incognito {
                "Nova aba anônima".to_string()
            } else {
                "Nova aba".to_string()
            },
            pinned,
            incognito,
            hibernated: false,
            is_loading: false,
            is_audible: false,
            muted: false,
            favicon_url: None,
            can_go_back: false,
            can_go_forward: false,
            blocked_count: 0,
            last_active: Instant::now(),
        };
        if pinned {
            let insert_at = self.tabs.iter().take_while(|t| t.pinned).count();
            self.tabs.insert(insert_at, entry);
        } else {
            self.tabs.push(entry);
        }
        if activate || self.active_id.is_none() {
            self.set_active(id);
        }
        id
    }

    pub fn set_active(&mut self, id: TabId) -> bool {
        if !self.tabs.iter().any(|t| t.id == id) {
            return false;
        }
        let now = Instant::now();
        if let Some(prev) = self.active_id
            && let Some(tab) = self.get_mut(prev)
        {
            tab.last_active = now;
        }
        if let Some(tab) = self.get_mut(id) {
            tab.last_active = now;
            tab.hibernated = false;
            self.active_id = Some(id);
            true
        } else {
            false
        }
    }

    pub fn toggle_pin(&mut self, id: TabId) -> bool {
        let Some(pos) = self.tabs.iter().position(|t| t.id == id) else {
            return false;
        };
        let mut tab = self.tabs.remove(pos);
        tab.pinned = !tab.pinned;
        let insert_at = self.tabs.iter().take_while(|t| t.pinned).count();
        self.tabs.insert(insert_at, tab);
        true
    }

    pub fn close_tab(&mut self, id: TabId) -> Option<TabEntry> {
        let pos = self.tabs.iter().position(|t| t.id == id)?;
        let removed = self.tabs.remove(pos);
        if !removed.incognito && !removed.url.is_empty() && removed.url != "about:blank" {
            self.closed_tabs.push(removed.clone());
            if self.closed_tabs.len() > 25 {
                self.closed_tabs.remove(0);
            }
        }
        if self.active_id == Some(id) {
            self.active_id = if self.tabs.is_empty() {
                None
            } else {
                let next_pos = pos.min(self.tabs.len() - 1);
                let next_id = self.tabs[next_pos].id;
                self.tabs[next_pos].last_active = Instant::now();
                self.tabs[next_pos].hibernated = false;
                Some(next_id)
            };
        }
        Some(removed)
    }

    pub fn create_tab_after(&mut self, after_id: TabId, url: String, incognito: bool, activate: bool) -> TabId {
        let id = self.next_id;
        self.next_id += 1;
        let pinned = self.get(after_id).map(|t| t.pinned).unwrap_or(false) && !incognito;
        let entry = TabEntry {
            id,
            url,
            title: if incognito {
                "Nova aba anônima".to_string()
            } else {
                "Nova aba".to_string()
            },
            pinned,
            incognito,
            hibernated: false,
            is_loading: false,
            is_audible: false,
            muted: false,
            favicon_url: None,
            can_go_back: false,
            can_go_forward: false,
            blocked_count: 0,
            last_active: Instant::now(),
        };
        let pinned_count = self.tabs.iter().take_while(|t| t.pinned).count();
        if let Some(pos) = self.tabs.iter().position(|t| t.id == after_id) {
            let mut insert_at = (pos + 1).min(self.tabs.len());
            if !pinned && insert_at < pinned_count {
                insert_at = pinned_count;
            }
            self.tabs.insert(insert_at, entry);
        } else {
            self.tabs.push(entry);
        }
        if activate || self.active_id.is_none() {
            self.set_active(id);
        }
        id
    }

    pub fn duplicate_tab(&mut self, id: TabId) -> Option<TabId> {
        let src = self.get(id)?.clone();
        let new_id = self.create_tab_after(id, src.url, src.incognito, true);
        if let Some(dst) = self.get_mut(new_id) {
            dst.title = src.title;
            dst.favicon_url = src.favicon_url;
        }
        Some(new_id)
    }

    pub fn toggle_mute(&mut self, id: TabId) -> Option<bool> {
        let tab = self.get_mut(id)?;
        tab.muted = !tab.muted;
        Some(tab.muted)
    }

    pub fn move_tab_to_start(&mut self, id: TabId) -> bool {
        let Some(pos) = self.tabs.iter().position(|t| t.id == id) else {
            return false;
        };
        let tab = self.tabs.remove(pos);
        let insert_at = if tab.pinned {
            0
        } else {
            self.tabs.iter().take_while(|t| t.pinned).count()
        };
        self.tabs.insert(insert_at, tab);
        true
    }

    pub fn move_tab_to_end(&mut self, id: TabId) -> bool {
        let Some(pos) = self.tabs.iter().position(|t| t.id == id) else {
            return false;
        };
        let tab = self.tabs.remove(pos);
        let insert_at = if tab.pinned {
            self.tabs.iter().take_while(|t| t.pinned).count()
        } else {
            self.tabs.len()
        };
        self.tabs.insert(insert_at, tab);
        true
    }

    fn dedup_key(tab: &TabEntry) -> Option<(bool, String)> {
        let u = tab.url.trim();
        if u.is_empty() || u == "about:blank" || u.starts_with("klyro://") {
            return None;
        }
        let normalized = if let Ok(parsed) = url::Url::parse(u) {
            let mut s = format!("{}://{}", parsed.scheme().to_ascii_lowercase(), parsed.host_str().unwrap_or("").to_ascii_lowercase());
            if let Some(port) = parsed.port() {
                s.push_str(&format!(":{port}"));
            }
            let path = parsed.path();
            if path != "/" || parsed.query().is_some() {
                s.push_str(path);
            }
            if let Some(q) = parsed.query() {
                s.push('?');
                s.push_str(q);
            }
            s
        } else {
            u.to_string()
        };
        Some((tab.incognito, normalized))
    }

    fn collect_duplicate_ids(&self) -> Vec<TabId> {
        let active = self.active_id;
        let mut by_key: std::collections::HashMap<(bool, String), Vec<TabId>> =
            std::collections::HashMap::new();
        let mut order: Vec<(bool, String)> = Vec::new();
        for t in &self.tabs {
            let Some(key) = Self::dedup_key(t) else {
                continue;
            };
            let list = by_key.entry(key.clone()).or_insert_with(|| {
                order.push(key);
                Vec::new()
            });
            list.push(t.id);
        }
        let mut to_close = Vec::new();
        for key in order {
            let ids = &by_key[&key];
            if ids.len() <= 1 {
                continue;
            }
            // Preserva preferencialmente aba fixada, com áudio ou ativa.
            let keep = ids
                .iter()
                .copied()
                .find(|&id| self.get(id).is_some_and(|t| t.pinned))
                .or_else(|| {
                    ids.iter()
                        .copied()
                        .find(|&id| self.get(id).is_some_and(|t| t.is_audible))
                })
                .or_else(|| ids.iter().copied().find(|&id| active == Some(id)))
                .unwrap_or(ids[0]);
            for &id in ids {
                if id != keep && self.get(id).is_some_and(|t| !t.pinned) {
                    to_close.push(id);
                }
            }
        }
        to_close
    }

    fn close_batch(&mut self, to_close: &[TabId]) {
        if to_close.is_empty() {
            return;
        }
        let close_set: std::collections::HashSet<TabId> = to_close.iter().copied().collect();
        let prev_active_pos = self
            .active_id
            .and_then(|aid| self.tabs.iter().position(|t| t.id == aid));
        let active_removed = self.active_id.is_some_and(|aid| close_set.contains(&aid));

        let mut remaining = Vec::with_capacity(self.tabs.len());
        for tab in self.tabs.drain(..) {
            if close_set.contains(&tab.id) {
                if !tab.incognito && !tab.url.is_empty() && tab.url != "about:blank" {
                    self.closed_tabs.push(tab);
                    if self.closed_tabs.len() > 25 {
                        self.closed_tabs.remove(0);
                    }
                }
            } else {
                remaining.push(tab);
            }
        }
        self.tabs = remaining;

        if active_removed {
            self.active_id = if self.tabs.is_empty() {
                None
            } else {
                let idx = prev_active_pos.unwrap_or(0).min(self.tabs.len() - 1);
                self.tabs[idx].last_active = Instant::now();
                self.tabs[idx].hibernated = false;
                Some(self.tabs[idx].id)
            };
        }
    }

    pub fn count_duplicate_tabs(&self) -> usize {
        self.collect_duplicate_ids().len()
    }

    pub fn close_duplicate_tabs(&mut self) -> Vec<TabId> {
        let to_close = self.collect_duplicate_ids();
        self.close_batch(&to_close);
        to_close
    }

    pub fn close_other_tabs(&mut self, keep_id: TabId) -> Vec<TabId> {
        if !self.tabs.iter().any(|t| t.id == keep_id) {
            return Vec::new();
        }
        let to_close: Vec<TabId> = self
            .tabs
            .iter()
            .filter(|t| t.id != keep_id && !t.pinned)
            .map(|t| t.id)
            .collect();
        self.close_batch(&to_close);
        to_close
    }

    pub fn close_tabs_below(&mut self, after_id: TabId) -> Vec<TabId> {
        let Some(pos) = self.tabs.iter().position(|t| t.id == after_id) else {
            return Vec::new();
        };
        let to_close: Vec<TabId> = self.tabs[pos + 1..]
            .iter()
            .filter(|t| !t.pinned)
            .map(|t| t.id)
            .collect();
        self.close_batch(&to_close);
        to_close
    }

    pub fn reopen_last_closed(&mut self) -> Option<TabId> {
        let entry = self.closed_tabs.pop()?;
        let new_id = self.create_tab(entry.url, entry.pinned, false, true);
        if let Some(tab) = self.get_mut(new_id) {
            tab.title = entry.title;
            tab.favicon_url = entry.favicon_url;
        }
        Some(new_id)
    }

    pub fn hibernate_tab(&mut self, id: TabId) -> bool {
        if self.active_id == Some(id) {
            return false;
        }
        if let Some(tab) = self.get_mut(id)
            && !tab.hibernated
            && !tab.is_audible
            && !tab.incognito
            && !tab.pinned
        {
            tab.hibernated = true;
            tab.is_loading = false;
            return true;
        }
        false
    }

    /// Retorna e marca como hibernadas todas as abas inativas há pelo menos `timeout`.
    /// Nunca hiberna a aba ativa, abas fixadas, abas anônimas ou abas reproduzindo áudio.
    pub fn collect_hibernations(&mut self, timeout: Duration) -> Vec<TabId> {
        self.collect_hibernations_with_cap(timeout, None)
    }

    /// Retorna e marca como hibernadas as abas inativas há pelo menos `timeout`.
    /// Se `max_warm_inactive` for `Some(cap)`, também hiberna abas elegíveis excedentes
    /// (inativas há >= 60s), preservando as `cap` usadas mais recentemente em memória.
    /// Nunca hiberna a aba ativa, fixadas, anônimas, com áudio ou páginas vazias/internas.
    pub fn collect_hibernations_with_cap(
        &mut self,
        timeout: Duration,
        max_warm_inactive: Option<usize>,
    ) -> Vec<TabId> {
        let active = self.active_id;
        let mut hibernated_ids = Vec::new();
        for tab in &mut self.tabs {
            if tab.is_hibernation_eligible(active == Some(tab.id), timeout) {
                tab.hibernated = true;
                tab.is_loading = false;
                hibernated_ids.push(tab.id);
            }
        }
        if let Some(cap) = max_warm_inactive {
            let min_idle = Duration::from_secs(60);
            let mut candidates: Vec<(Instant, TabId)> = self
                .tabs
                .iter()
                .filter(|t| {
                    active != Some(t.id)
                        && !t.pinned
                        && !t.incognito
                        && !t.is_audible
                        && !t.hibernated
                        && !t.url.is_empty()
                        && t.url != "about:blank"
                        && !t.url.starts_with("klyro://")
                })
                .map(|t| (t.last_active, t.id))
                .collect();
            // Mais recentes primeiro; tudo além de `cap` (e ocioso >= 60s) hiberna.
            candidates.sort_by(|a, b| b.0.cmp(&a.0));
            for (last_active, id) in candidates.into_iter().skip(cap) {
                if last_active.elapsed() >= min_idle
                    && let Some(tab) = self.get_mut(id)
                {
                    tab.hibernated = true;
                    tab.is_loading = false;
                    hibernated_ids.push(id);
                }
            }
        }
        hibernated_ids
    }

    /// Exporta apenas abas normais (nunca anônimas) para restauração automática de sessão.
    pub fn export_session(&self) -> Vec<SessionTab> {
        let active = self.active_id;
        self.tabs
            .iter()
            .filter(|t| !t.incognito)
            .enumerate()
            .map(|(idx, t)| SessionTab {
                position: idx as i64,
                url: t.url.clone(),
                title: t.title.clone(),
                pinned: t.pinned,
                active: active == Some(t.id),
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn never_hibernates_active_pinned_or_audible() {
        let mut mgr = TabManager::new();
        let active = mgr.create_tab("https://a.test".into(), false, false, true);
        let pinned = mgr.create_tab("https://b.test".into(), true, false, false);
        let audible = mgr.create_tab("https://youtube.com".into(), false, false, false);
        let idle = mgr.create_tab("https://docs.rs".into(), false, false, false);
        let incog = mgr.create_tab("https://private.test".into(), false, true, false);

        mgr.get_mut(audible).unwrap().is_audible = true;
        let old = Instant::now() - Duration::from_secs(601);
        for id in [active, pinned, audible, idle, incog] {
            mgr.get_mut(id).unwrap().last_active = old;
        }

        let hib = mgr.collect_hibernations(Duration::from_secs(600));
        assert_eq!(hib, vec![idle]);
    }

    #[test]
    fn excludes_incognito_from_session_export() {
        let mut mgr = TabManager::new();
        mgr.create_tab("https://normal.test".into(), false, false, true);
        mgr.create_tab("https://secret.test".into(), false, true, false);
        let exported = mgr.export_session();
        assert_eq!(exported.len(), 1);
        assert_eq!(exported[0].url, "https://normal.test");
    }

    #[test]
    fn cap_keeps_most_recent_background_tabs_warm() {
        let mut mgr = TabManager::new();
        let active = mgr.create_tab("https://active.test".into(), false, false, true);
        let recent1 = mgr.create_tab("https://r1.test".into(), false, false, false);
        let recent2 = mgr.create_tab("https://r2.test".into(), false, false, false);
        let old1 = mgr.create_tab("https://old1.test".into(), false, false, false);
        let blank = mgr.create_tab("about:blank".into(), false, false, false);

        let now = Instant::now();
        mgr.get_mut(active).unwrap().last_active = now;
        mgr.get_mut(recent1).unwrap().last_active = now - Duration::from_secs(70);
        mgr.get_mut(recent2).unwrap().last_active = now - Duration::from_secs(80);
        mgr.get_mut(old1).unwrap().last_active = now - Duration::from_secs(120);
        mgr.get_mut(blank).unwrap().last_active = now - Duration::from_secs(200);

        let hib = mgr.collect_hibernations_with_cap(Duration::from_secs(600), Some(2));
        assert_eq!(hib, vec![old1]);
    }

    #[test]
    fn extracts_unread_count_from_tab_title() {
        let mut mgr = TabManager::new();
        let id = mgr.create_tab("https://web.whatsapp.com/".into(), true, false, false);
        let tab = mgr.get_mut(id).unwrap();

        tab.title = "(3) WhatsApp".into();
        assert_eq!(tab.unread_count(), Some(3));

        tab.title = "(99+) WhatsApp".into();
        assert_eq!(tab.unread_count(), Some(100));

        tab.title = "(0) WhatsApp".into();
        assert_eq!(tab.unread_count(), None);

        tab.title = "WhatsApp".into();
        assert_eq!(tab.unread_count(), None);

        tab.title = "(Hibernada) YouTube".into();
        assert_eq!(tab.unread_count(), None);

        tab.title = "Video (2)".into();
        assert_eq!(tab.unread_count(), None);
    }
}
