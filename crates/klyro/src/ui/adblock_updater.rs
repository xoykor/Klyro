use klyro_core::{
    AdblockEngine, DEFAULT_FILTER_LISTS, DEFAULT_RESOURCES_FILENAME, DEFAULT_RESOURCES_URL,
};
use std::fs;
use std::io::Read;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock, mpsc};
use std::time::Duration;

static UPDATING: OnceLock<Arc<AtomicBool>> = OnceLock::new();

fn updating_flag() -> Arc<AtomicBool> {
    UPDATING
        .get_or_init(|| Arc::new(AtomicBool::new(false)))
        .clone()
}

pub fn is_updating() -> bool {
    updating_flag().load(Ordering::Relaxed)
}

type UpdateDoneCb = Box<dyn FnOnce(Result<(usize, u64), String>)>;

struct FlagGuard(Arc<AtomicBool>);
impl Drop for FlagGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

/// Baixa e atualiza listas públicas (EasyList, EasyPrivacy, uBlock Origin, Peter Lowe)
/// em thread separada e recarrega o `AdblockEngine` na thread principal GTK4 (pois `adblock::Engine` é `!Send`).
pub fn spawn_update(
    lists_dir: PathBuf,
    adblock: AdblockEngine,
    force: bool,
    on_done: Option<UpdateDoneCb>,
) {
    if !force && !AdblockEngine::needs_list_update(&lists_dir, 72) {
        if let Some(cb) = on_done {
            cb(Ok((0, adblock.rule_count())));
        }
        return;
    }
    let flag = updating_flag();
    if flag.swap(true, Ordering::SeqCst) {
        if let Some(cb) = on_done {
            cb(Err("Já existe uma atualização em andamento.".into()));
        }
        return;
    }

    let (tx, rx) = mpsc::channel();
    let dir_bg = lists_dir.clone();
    std::thread::spawn(move || {
        let _guard = FlagGuard(flag);
        let result = download_all_lists(&dir_bg);
        let _ = tx.send(result);
    });

    let mut on_done = on_done;
    gtk::glib::timeout_add_local(Duration::from_millis(250), move || match rx.try_recv() {
        Ok(Ok(downloaded)) => {
            adblock.reload_from_dir(&lists_dir);
            let total_rules = adblock.rule_count();
            tracing::info!("Adblock: motor recarregado com {total_rules} regras ativas.");
            if let Some(cb) = on_done.take() {
                cb(Ok((downloaded, total_rules)));
            }
            gtk::glib::ControlFlow::Break
        }
        Ok(Err(err)) => {
            if let Some(cb) = on_done.take() {
                cb(Err(err));
            }
            gtk::glib::ControlFlow::Break
        }
        Err(mpsc::TryRecvError::Empty) => gtk::glib::ControlFlow::Continue,
        Err(mpsc::TryRecvError::Disconnected) => {
            if let Some(cb) = on_done.take() {
                cb(Err("A atualização foi interrompida.".into()));
            }
            gtk::glib::ControlFlow::Break
        }
    });
}

fn download_all_lists(lists_dir: &PathBuf) -> Result<usize, String> {
    fs::create_dir_all(lists_dir).map_err(|e| format!("Falha ao criar pasta de listas: {e}"))?;

    let cfg = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(25)))
        .user_agent("KlyroBrowser/0.1 (adblock-rust)")
        .build();
    let agent = ureq::Agent::new_with_config(cfg);

    let mut downloaded = 0usize;
    let mut last_err = None;

    for (filename, url) in DEFAULT_FILTER_LISTS {
        let target = lists_dir.join(filename);
        let tmp = lists_dir.join(format!("{filename}.tmp"));
        match agent.get(*url).call() {
            Ok(resp) => {
                const MAX_LIST_BYTES: usize = 25 * 1024 * 1024;
                let mut raw = Vec::new();
                let mut reader = resp.into_body().into_reader().take(MAX_LIST_BYTES as u64 + 1);
                match reader.read_to_end(&mut raw) {
                    Ok(_) if raw.len() > MAX_LIST_BYTES => {
                        last_err = Some(format!("{filename}: arquivo excede 25 MB"));
                    }
                    Ok(_) if raw.len() > 256 => {
                        match String::from_utf8(raw) {
                            Ok(body) => {
                                if let Err(e) =
                                    fs::write(&tmp, &body).and_then(|_| fs::rename(&tmp, &target))
                                {
                                    let _ = fs::remove_file(&tmp);
                                    last_err = Some(format!("{filename}: {e}"));
                                } else {
                                    downloaded += 1;
                                    tracing::info!(
                                        "Adblock: lista {filename} atualizada ({} KB)",
                                        body.len() / 1024
                                    );
                                }
                            }
                            Err(_) => {
                                last_err = Some(format!("{filename}: codificação UTF-8 inválida"));
                            }
                        }
                    }
                    Ok(_) => {
                        last_err = Some(format!("{filename}: resposta vazia"));
                    }
                    Err(e) => {
                        last_err = Some(format!("{filename}: erro de leitura ({e})"));
                    }
                }
            }
            Err(e) => {
                tracing::warn!("Adblock: falha ao baixar {filename}: {e}");
                last_err = Some(format!("{filename}: {e}"));
            }
        }
    }

    // Mantém `resources.json` presente sem sobrescrever um bundle local mais completo
    // (ex.: Brave `resources.json` enriquecido com os scriptlets de `gorhill/uBlock`).
    let resources_target = lists_dir.join(DEFAULT_RESOURCES_FILENAME);
    let has_resources = fs::metadata(&resources_target).is_ok_and(|m| m.len() > 1024);
    if !has_resources {
        let tmp = lists_dir.join(format!("{DEFAULT_RESOURCES_FILENAME}.tmp"));
        if let Ok(resp) = agent.get(DEFAULT_RESOURCES_URL).call() {
            const MAX_RES_BYTES: usize = 20 * 1024 * 1024;
            let mut raw = Vec::new();
            let mut reader = resp.into_body().into_reader().take(MAX_RES_BYTES as u64 + 1);
            if reader.read_to_end(&mut raw).is_ok()
                && raw.len() > 1024
                && raw.len() <= MAX_RES_BYTES
                && serde_json::from_slice::<serde_json::Value>(&raw).is_ok_and(|v| v.is_array())
                && fs::write(&tmp, &raw).and_then(|_| fs::rename(&tmp, &resources_target)).is_ok()
            {
                downloaded += 1;
                tracing::info!(
                    "Adblock: {DEFAULT_RESOURCES_FILENAME} baixado ({} KB)",
                    raw.len() / 1024
                );
            } else {
                let _ = fs::remove_file(&tmp);
            }
        }
    }

    if downloaded == 0 {
        return Err(last_err.unwrap_or_else(|| "Nenhuma lista pôde ser baixada.".into()));
    }

    Ok(downloaded)
}
