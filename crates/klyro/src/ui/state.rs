use klyro_core::{
    AdblockEngine, KlyroConfig, KlyroPaths, PasswordVault, Storage, TabManager,
};
use std::cell::RefCell;
use std::rc::Rc;

/// Estado compartilhado da janela principal na thread da UI GTK4.
pub struct AppState {
    pub paths: KlyroPaths,
    pub config: KlyroConfig,
    pub storage: Storage,
    pub adblock: AdblockEngine,
    pub tabs: TabManager,
    pub vault: Option<PasswordVault>,
    pub vault_error: Option<String>,
    pub sidebar_collapsed: bool,
}

impl AppState {
    pub fn load() -> anyhow::Result<Self> {
        let paths = KlyroPaths::discover()?;
        let config = KlyroConfig::load(&paths)?;
        let storage = Storage::open(&paths.db_file)?;
        let adblock = AdblockEngine::new(
            &paths.adblock_dir,
            config.adblock_enabled,
            config.adblock_allowlist.clone(),
        );

        let (vault, vault_error) = match PasswordVault::open_with_kwallet(paths.vault_file.clone()) {
            Ok(v) => (Some(v), None),
            Err(err) => {
                tracing::warn!("Cofre KWallet indisponível: {err:#}");
                (None, Some(format!("{err:#}")))
            }
        };

        let mut tabs = TabManager::new();
        if config.restore_session
            && let Ok(session) = storage.load_session()
            && !session.is_empty()
        {
            for item in session {
                let id = tabs.create_tab(item.url, item.pinned, false, item.active);
                if let Some(tab) = tabs.get_mut(id)
                    && !item.title.is_empty()
                {
                    tab.title = item.title;
                }
            }
        }
        if tabs.tabs().is_empty() {
            tabs.create_tab(config.home_url.clone(), false, false, true);
        }

        let sidebar_collapsed = config.sidebar_collapsed;

        Ok(Self {
            paths,
            config,
            storage,
            adblock,
            tabs,
            vault,
            vault_error,
            sidebar_collapsed,
        })
    }

    pub fn ensure_vault(&mut self) -> Result<&mut PasswordVault, String> {
        if self.vault.is_none() {
            match PasswordVault::open_with_kwallet(self.paths.vault_file.clone()) {
                Ok(v) => {
                    self.vault = Some(v);
                    self.vault_error = None;
                }
                Err(err) => {
                    let msg = format!("{err:#}");
                    self.vault_error = Some(msg.clone());
                    return Err(msg);
                }
            }
        }
        Ok(self.vault.as_mut().unwrap())
    }

    pub fn persist_session(&self) {
        if self.config.restore_session {
            let exported = self.tabs.export_session();
            if let Err(err) = self.storage.save_session(&exported) {
                tracing::warn!("Falha ao salvar sessão: {err}");
            }
        } else {
            let _ = self.storage.save_session(&[]);
        }
    }

    pub fn persist_config(&self) {
        if let Err(err) = self.config.save(&self.paths) {
            tracing::warn!("Falha ao salvar config: {err}");
        }
    }
}

pub type SharedState = Rc<RefCell<AppState>>;
