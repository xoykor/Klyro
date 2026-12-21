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
        if let Some(prev) = self.active_id
            && let Some(tab) = self.get_mut(prev)
        {
            tab.last_active = Instant::now();
        }
        if let Some(tab) = self.get_mut(id) {
            tab.last_active = Instant::now();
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
        if !removed.incognito && !removed.url.is_empty() {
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
        if let Some(pos) = self.tabs.iter().position(|t| t.id == after_id) {
            let insert_at = (pos + 1).min(self.tabs.len());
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

    pub fn count_duplicate_tabs(&self) -> usize {
        let mut seen = std::collections::HashSet::new();
        let mut dupes = 0usize;
        for t in &self.tabs {
            let key = t.url.trim_end_matches('/').to_ascii_lowercase();
            if !key.is_empty() && !seen.insert(key) {
                dupes += 1;
            }
        }
        dupes
    }

    pub fn close_duplicate_tabs(&mut self) -> Vec<TabId> {
        let mut seen = std::collections::HashSet::new();
        let mut to_close = Vec::new();
        for t in &self.tabs {
            let key = t.url.trim_end_matches('/').to_ascii_lowercase();
            if !key.is_empty() && !seen.insert(key) {
                to_close.push(t.id);
            }
        }
        for &id in &to_close {
            self.close_tab(id);
        }
        to_close
    }

    pub fn close_other_tabs(&mut self, keep_id: TabId) -> Vec<TabId> {
        let to_close: Vec<TabId> = self
            .tabs
            .iter()
            .filter(|t| t.id != keep_id && !t.pinned)
            .map(|t| t.id)
            .collect();
        for &id in &to_close {
            self.close_tab(id);
        }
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
        for &id in &to_close {
            self.close_tab(id);
        }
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
        let active = self.active_id;
        let mut hibernated_ids = Vec::new();
        for tab in &mut self.tabs {
            if tab.is_hibernation_eligible(active == Some(tab.id), timeout) {
                tab.hibernated = true;
                tab.is_loading = false;
                hibernated_ids.push(tab.id);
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
}
