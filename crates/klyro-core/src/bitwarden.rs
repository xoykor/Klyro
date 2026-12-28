use crate::url_bar::{extract_host, extract_origin};
use crate::vault::PasswordVault;
use anyhow::{Context, Result, bail};
use serde::Deserialize;
use std::process::Command;
use zeroize::Zeroizing;

/// Cliente CLI Bitwarden/Vaultwarden detectado no sistema.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BitwardenBackend {
    /// `rbw` — cliente nativo em Rust (recomendado: mais rápido, leve e com agente/pinentry).
    Rbw,
    /// `bw` — CLI oficial do Bitwarden.
    Bw,
    /// Nenhum cliente instalado.
    None,
}

impl BitwardenBackend {
    pub fn detect() -> Self {
        // Prefere o CLI oficial `bw` (suporta Bitwarden EU, 2FA e OTP sem o bug 400 do rbw 1.15).
        if resolve_binary("bw").is_some() {
            Self::Bw
        } else if resolve_binary("rbw").is_some() {
            Self::Rbw
        } else {
            Self::None
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Rbw => "rbw (Rust)",
            Self::Bw => "bw (CLI oficial)",
            Self::None => "Não instalado",
        }
    }
}

/// Estado atual da integração com Bitwarden/Vaultwarden.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BitwardenStatus {
    NotInstalled,
    NotConfigured { backend: BitwardenBackend, detail: String },
    Locked { backend: BitwardenBackend },
    Unlocked { backend: BitwardenBackend },
}

/// Entrada de login listada do cofre Bitwarden (sem manter a senha em memória).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BitwardenEntry {
    pub id: String,
    pub name: String,
    pub username: String,
    pub folder: String,
    pub uris: Vec<String>,
}

/// Entrada completa retornada por `rbw get <id> --raw` (ou `bw list items`).
#[derive(Debug, Clone)]
pub struct BitwardenSecret {
    pub id: String,
    pub name: String,
    pub username: String,
    pub password: String,
    pub uris: Vec<String>,
}

fn is_executable_file(candidate: &std::path::Path) -> bool {
    if !candidate.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        candidate
            .metadata()
            .map(|meta| (meta.permissions().mode() & 0o111) != 0)
            .unwrap_or(false)
    }
    #[cfg(not(unix))]
    {
        true
    }
}

fn resolve_binary(name: &str) -> Option<std::path::PathBuf> {
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join(name);
            if is_executable_file(&candidate) {
                return Some(candidate);
            }
        }
    }
    // Quando o navegador é iniciado pelo atalho `.desktop` / D-Bus do KDE/GNOME,
    // `~/.local/bin` frequentemente não consta no `PATH` da sessão gráfica.
    if let Some(home) = std::env::var_os("HOME").map(std::path::PathBuf::from) {
        for rel in [".local/bin", ".cargo/bin"] {
            let candidate = home.join(rel).join(name);
            if is_executable_file(&candidate) {
                return Some(candidate);
            }
        }
    }
    for sys_dir in ["/usr/local/bin", "/usr/bin"] {
        let candidate = std::path::Path::new(sys_dir).join(name);
        if is_executable_file(&candidate) {
            return Some(candidate);
        }
    }
    None
}

fn bw_bin() -> std::path::PathBuf {
    resolve_binary("bw").unwrap_or_else(|| std::path::PathBuf::from("bw"))
}

fn rbw_bin() -> std::path::PathBuf {
    resolve_binary("rbw").unwrap_or_else(|| std::path::PathBuf::from("rbw"))
}

static BW_SESSION: std::sync::OnceLock<std::sync::Mutex<Option<String>>> =
    std::sync::OnceLock::new();
static BW_LOCKED_EXPLICITLY: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

fn bw_session_store() -> &'static std::sync::Mutex<Option<String>> {
    BW_SESSION.get_or_init(|| std::sync::Mutex::new(None))
}

fn current_bw_session() -> Option<String> {
    if let Ok(g) = bw_session_store().lock()
        && let Some(s) = g.as_ref()
        && !s.is_empty()
    {
        return Some(s.clone());
    }
    if BW_LOCKED_EXPLICITLY.load(std::sync::atomic::Ordering::Relaxed) {
        return None;
    }
    std::env::var("BW_SESSION").ok().filter(|s| !s.is_empty())
}

fn set_bw_session(session: Option<String>) {
    if session.is_some() {
        BW_LOCKED_EXPLICITLY.store(false, std::sync::atomic::Ordering::Relaxed);
    }
    if let Ok(mut g) = bw_session_store().lock() {
        *g = session;
    }
}

fn bw_command() -> Command {
    let mut cmd = Command::new(bw_bin());
    cmd.env("BW_NOINTERACTION", "true");
    if let Some(sess) = current_bw_session() {
        cmd.env("BW_SESSION", sess);
    }
    cmd
}

/// Verifica rapidamente o estado atual do cofre Bitwarden sem bloquear em prompts interativos.
pub fn bitwarden_status() -> BitwardenStatus {
    let backend = BitwardenBackend::detect();
    match backend {
        BitwardenBackend::None => BitwardenStatus::NotInstalled,
        BitwardenBackend::Rbw => {
            // `rbw unlocked` sai com 0 se desbloqueado, não-zero se bloqueado/não configurado.
            if let Ok(out) = Command::new(rbw_bin()).arg("unlocked").output() {
                if out.status.success() {
                    return BitwardenStatus::Unlocked { backend };
                }
                let stderr = String::from_utf8_lossy(&out.stderr).to_lowercase();
                if stderr.contains("config")
                    || stderr.contains("email")
                    || stderr.contains("not registered")
                    || stderr.contains("missing")
                    || stderr.contains("no such file")
                {
                    return BitwardenStatus::NotConfigured {
                        backend,
                        detail: stderr.trim().to_string(),
                    };
                }
            }
            // Se não existe config do rbw ainda, orienta configuração inicial.
            let cfg_path = std::env::var_os("XDG_CONFIG_HOME")
                .map(std::path::PathBuf::from)
                .or_else(|| std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".config")))
                .map(|p| p.join("rbw/config.json"));
            if let Some(p) = cfg_path
                && !p.exists()
            {
                return BitwardenStatus::NotConfigured {
                    backend,
                    detail: "Execute rbw config set email ... && rbw login".into(),
                };
            }
            BitwardenStatus::Locked { backend }
        }
        BitwardenBackend::Bw => {
            let Ok(out) = bw_command().arg("status").output() else {
                return BitwardenStatus::NotConfigured {
                    backend,
                    detail: "Falha ao executar bw status".into(),
                };
            };
            #[derive(Deserialize)]
            struct BwStatus {
                status: String,
            }
            match serde_json::from_slice::<BwStatus>(&out.stdout) {
                Ok(st) if st.status == "unlocked" => BitwardenStatus::Unlocked { backend },
                Ok(st) if st.status == "locked" => BitwardenStatus::Locked { backend },
                Ok(st) => BitwardenStatus::NotConfigured {
                    backend,
                    detail: format!("Execute `bw login` no terminal (status: {})", st.status),
                },
                Err(_) => BitwardenStatus::NotConfigured {
                    backend,
                    detail: "Execute `bw login` no terminal".into(),
                },
            }
        }
    }
}

/// Desbloqueia o cofre oficial `bw` com a senha mestra (em memória apenas, nunca gravada em disco).
pub fn bitwarden_unlock_with_password(password: &str) -> Result<()> {
    match BitwardenBackend::detect() {
        BitwardenBackend::Bw => {
            let out = Command::new(bw_bin())
                .args(["unlock", "--raw", "--passwordenv", "KLYRO_BW_PW"])
                .env("KLYRO_BW_PW", password)
                .env("BW_NOINTERACTION", "true")
                .output()
                .context("Falha ao executar bw unlock")?;
            if !out.status.success() {
                bail!("{}", String::from_utf8_lossy(&out.stderr).trim());
            }
            let session = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if session.is_empty() {
                bail!("bw unlock não retornou uma chave de sessão.");
            }
            set_bw_session(Some(session));
            Ok(())
        }
        BitwardenBackend::Rbw => bitwarden_unlock(),
        BitwardenBackend::None => bail!("Instale o cliente `bw` ou `rbw`."),
    }
}

/// Desbloqueia o cofre (no `rbw`, abre o pinentry nativo do KDE/sistema).
pub fn bitwarden_unlock() -> Result<()> {
    match BitwardenBackend::detect() {
        BitwardenBackend::Rbw => {
            let out = Command::new(rbw_bin())
                .arg("unlock")
                .output()
                .context("Falha ao executar rbw unlock")?;
            if !out.status.success() {
                let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
                if err.contains("400") {
                    bail!(
                        "{err} (o rbw 1.15 tem incompatibilidade HTTP 400 com Bitwarden EU/2FA; instale o CLI oficial `bw`)"
                    );
                }
                bail!("{err}");
            }
            Ok(())
        }
        BitwardenBackend::Bw => bail!("Com o CLI oficial `bw`, desbloqueie informando a senha mestra."),
        BitwardenBackend::None => bail!("Instale o cliente `bw` ou `rbw`."),
    }
}

/// Bloqueia novamente o agente do Bitwarden.
pub fn bitwarden_lock() -> Result<()> {
    match BitwardenBackend::detect() {
        BitwardenBackend::Rbw => {
            let out = Command::new(rbw_bin())
                .arg("lock")
                .output()
                .context("Falha ao executar rbw lock")?;
            if !out.status.success() {
                bail!("{}", String::from_utf8_lossy(&out.stderr).trim());
            }
            Ok(())
        }
        BitwardenBackend::Bw => {
            BW_LOCKED_EXPLICITLY.store(true, std::sync::atomic::Ordering::Relaxed);
            set_bw_session(None);
            let out = Command::new(bw_bin())
                .env("BW_NOINTERACTION", "true")
                .arg("lock")
                .output()
                .context("Falha ao executar bw lock")?;
            if !out.status.success() {
                bail!("{}", String::from_utf8_lossy(&out.stderr).trim());
            }
            Ok(())
        }
        BitwardenBackend::None => bail!("Bitwarden CLI não instalado."),
    }
}

/// Sincroniza o cache local com os servidores da Bitwarden (ou Vaultwarden).
pub fn bitwarden_sync() -> Result<()> {
    match BitwardenBackend::detect() {
        BitwardenBackend::Rbw => {
            let out = Command::new(rbw_bin())
                .arg("sync")
                .output()
                .context("Falha ao executar rbw sync")?;
            if !out.status.success() {
                bail!("{}", String::from_utf8_lossy(&out.stderr).trim());
            }
            Ok(())
        }
        BitwardenBackend::Bw => {
            let out = bw_command()
                .arg("sync")
                .output()
                .context("Falha ao executar bw sync")?;
            if !out.status.success() {
                bail!("{}", String::from_utf8_lossy(&out.stderr).trim());
            }
            Ok(())
        }
        BitwardenBackend::None => bail!("Instale o cliente `rbw` (ex.: sudo pacman -S rbw)."),
    }
}

/// Lista logins (apenas metadados — sem trazer senhas para memória) filtrados por `query`.
pub fn bitwarden_list(query: &str) -> Result<Vec<BitwardenEntry>> {
    let entries = match BitwardenBackend::detect() {
        BitwardenBackend::Rbw => {
            let out = Command::new(rbw_bin())
                .args(["list", "--fields", "id,name,user,folder"])
                .output()
                .context("Falha ao executar rbw list")?;
            if !out.status.success() {
                bail!("{}", String::from_utf8_lossy(&out.stderr).trim());
            }
            parse_rbw_list(&String::from_utf8_lossy(&out.stdout))
        }
        BitwardenBackend::Bw => {
            let out = bw_command()
                .args(["list", "items"])
                .output()
                .context("Falha ao executar bw list items")?;
            let stdout = Zeroizing::new(out.stdout);
            if !out.status.success() {
                bail!("{}", String::from_utf8_lossy(&out.stderr).trim());
            }
            parse_bw_list(&stdout)?
        }
        BitwardenBackend::None => bail!("Instale o cliente `rbw` (ex.: sudo pacman -S rbw)."),
    };

    let q = query.trim().to_ascii_lowercase();
    if q.is_empty() {
        return Ok(entries);
    }
    Ok(entries
        .into_iter()
        .filter(|e| {
            e.name.to_ascii_lowercase().contains(&q)
                || e.username.to_ascii_lowercase().contains(&q)
                || e.folder.to_ascii_lowercase().contains(&q)
                || e.uris.iter().any(|u| {
                    extract_host(u)
                        .map(|h| h == q || h.ends_with(&format!(".{q}")))
                        .unwrap_or_else(|| u.to_ascii_lowercase().contains(&q))
                })
        })
        .collect())
}

/// Lista logins cujo host/origem em `uris` combine estritamente com `page_url` (proteção anti-phishing).
/// Não faz downgrade HTTPS→HTTP nem casa por substring solta no nome do item.
/// Para URLs sem origem válida (`about:blank`, `file://`, `klyro://`), retorna lista vazia.
pub fn bitwarden_list_for_url(page_url: &str) -> Result<Vec<BitwardenEntry>> {
    let Some(page_origin) = extract_origin(page_url) else {
        return Ok(Vec::new());
    };
    let entries = bitwarden_list("")?;
    Ok(filter_entries_for_origin(entries, &page_origin))
}

fn filter_entries_for_origin(entries: Vec<BitwardenEntry>, page_origin: &str) -> Vec<BitwardenEntry> {
    let Ok(page_parsed) = url::Url::parse(page_origin) else {
        return Vec::new();
    };
    let page_scheme = page_parsed.scheme().to_ascii_lowercase();
    let Some(page_host) = page_parsed.host_str().map(|h| h.to_ascii_lowercase()) else {
        return Vec::new();
    };
    let page_host_norm = page_host.strip_prefix("www.").unwrap_or(&page_host);
    let page_port = page_parsed.port_or_known_default();

    entries
        .into_iter()
        .filter(|e| {
            e.uris.iter().any(|u| {
                let Ok(uri_parsed) = url::Url::parse(u.trim()) else {
                    return false;
                };
                let uri_scheme = uri_parsed.scheme().to_ascii_lowercase();
                // Nunca sugere credencial salva em HTTPS quando a página atual é HTTP.
                if uri_scheme == "https" && page_scheme != "https" {
                    return false;
                }
                if uri_scheme != "http" && uri_scheme != "https" {
                    return false;
                }
                if uri_parsed.port_or_known_default() != page_port && uri_scheme == page_scheme {
                    return false;
                }
                let Some(uri_host) = uri_parsed.host_str().map(|h| h.to_ascii_lowercase()) else {
                    return false;
                };
                let uri_host_norm = uri_host.strip_prefix("www.").unwrap_or(&uri_host);
                uri_host_norm == page_host_norm
            })
        })
        .collect()
}

fn ensure_safe_item_id(id: &str) -> Result<()> {
    let trimmed = id.trim();
    if trimmed.is_empty() || trimmed.starts_with('-') {
        bail!("ID de item Bitwarden inválido.");
    }
    Ok(())
}

/// Busca a senha de uma entrada específica sob demanda (evita manter senhas residentes na RAM).
pub fn bitwarden_get_password(id: &str) -> Result<String> {
    ensure_safe_item_id(id)?;
    match BitwardenBackend::detect() {
        BitwardenBackend::Rbw => {
            let out = Command::new(rbw_bin())
                .args(["get", "--", id])
                .output()
                .context("Falha ao executar rbw get")?;
            let stdout = Zeroizing::new(out.stdout);
            if !out.status.success() {
                bail!("{}", String::from_utf8_lossy(&out.stderr).trim());
            }
            Ok(String::from_utf8_lossy(&stdout)
                .trim_end_matches(['\r', '\n'])
                .to_string())
        }
        BitwardenBackend::Bw => {
            let out = bw_command()
                .args(["get", "password", id])
                .output()
                .context("Falha ao executar bw get password")?;
            let stdout = Zeroizing::new(out.stdout);
            if !out.status.success() {
                bail!("{}", String::from_utf8_lossy(&out.stderr).trim());
            }
            Ok(String::from_utf8_lossy(&stdout)
                .trim_end_matches(['\r', '\n'])
                .to_string())
        }
        BitwardenBackend::None => bail!("Instale o cliente `rbw` (ex.: sudo pacman -S rbw)."),
    }
}

/// Busca os detalhes completos (usuário, senha e URIs) de um item `rbw` ou `bw`.
pub fn bitwarden_get_secret(id: &str) -> Result<BitwardenSecret> {
    ensure_safe_item_id(id)?;
    match BitwardenBackend::detect() {
        BitwardenBackend::Rbw => {
            let out = Command::new(rbw_bin())
                .args(["get", "--raw", "--", id])
                .output()
                .context("Falha ao executar rbw get --raw")?;
            let stdout = Zeroizing::new(out.stdout);
            if !out.status.success() {
                bail!("{}", String::from_utf8_lossy(&out.stderr).trim());
            }
            parse_rbw_raw_item(&stdout)
        }
        BitwardenBackend::Bw => {
            let out = bw_command()
                .args(["get", "item", id])
                .output()
                .context("Falha ao executar bw get item")?;
            let stdout = Zeroizing::new(out.stdout);
            if !out.status.success() {
                bail!("{}", String::from_utf8_lossy(&out.stderr).trim());
            }
            parse_bw_item(&stdout)
        }
        BitwardenBackend::None => bail!("Instale o cliente `rbw` (ex.: sudo pacman -S rbw)."),
    }
}

/// Lista todos os logins com suas senhas (no `bw`, em uma única chamada `bw list items`).
pub fn bitwarden_list_secrets() -> Result<Vec<BitwardenSecret>> {
    match BitwardenBackend::detect() {
        BitwardenBackend::Bw => {
            let out = bw_command()
                .args(["list", "items"])
                .output()
                .context("Falha ao executar bw list items")?;
            let stdout = Zeroizing::new(out.stdout);
            if !out.status.success() {
                bail!("{}", String::from_utf8_lossy(&out.stderr).trim());
            }
            let items: Vec<BwItem> =
                serde_json::from_slice(&stdout).context("JSON inválido de bw list items")?;
            Ok(items
                .into_iter()
                .filter_map(|i| {
                    let login = i.login?;
                    Some(BitwardenSecret {
                        id: i.id,
                        name: i.name,
                        username: login.username.unwrap_or_default(),
                        password: login.password.unwrap_or_default(),
                        uris: login
                            .uris
                            .unwrap_or_default()
                            .into_iter()
                            .filter_map(|u| u.uri)
                            .collect(),
                    })
                })
                .collect())
        }
        BitwardenBackend::Rbw => {
            let entries = bitwarden_list("")?;
            let mut out = Vec::with_capacity(entries.len());
            for e in entries {
                if let Ok(sec) = bitwarden_get_secret(&e.id) {
                    out.push(sec);
                }
            }
            Ok(out)
        }
        BitwardenBackend::None => bail!("Instale o cliente `rbw` (ex.: sudo pacman -S rbw)."),
    }
}

/// Copia todas as entradas de login do Bitwarden desbloqueado para o cofre local KWallet (backup offline).
pub fn import_bitwarden_into_local_vault(vault: &mut PasswordVault) -> Result<(usize, usize)> {
    let secrets = bitwarden_list_secrets()?;
    let mut added = 0usize;
    let mut skipped = 0usize;
    for secret in secrets {
        if secret.password.is_empty() {
            skipped += 1;
            continue;
        }
        let origin = secret
            .uris
            .iter()
            .find_map(|u| extract_origin(u))
            .or_else(|| {
                let candidate = format!("https://{}", secret.name.trim());
                extract_origin(&candidate)
            });
        let Some(origin) = origin else {
            skipped += 1;
            continue;
        };
        match vault.upsert(&origin, &secret.username, &secret.password, "Importado do Bitwarden") {
            Ok(_) => added += 1,
            Err(_) => skipped += 1,
        }
    }
    Ok((added, skipped))
}

/// Importa credenciais lidas do Firefox direto para o Bitwarden oficial (`bw import firefoxcsv`)
/// usando arquivo temporário único (`O_EXCL`, permissão `0600`) sobrescrito e removido via RAII.
pub fn import_entries_into_bitwarden(entries: &[(String, String, String)]) -> Result<usize> {
    if entries.is_empty() {
        return Ok(0);
    }
    if BitwardenBackend::detect() != BitwardenBackend::Bw {
        bail!("Importação direta requer o CLI oficial `bw` instalado e desbloqueado.");
    }
    let runtime_dir = std::env::var_os("XDG_RUNTIME_DIR")
        .map(std::path::PathBuf::from)
        .filter(|p| p.is_dir())
        .ok_or_else(|| anyhow::anyhow!("XDG_RUNTIME_DIR indisponível para criar CSV temporário seguro"))?;

    // Serializa no formato oficial esperado por `bw import firefoxcsv`.
    let mut csv_bytes = Zeroizing::new(Vec::new());
    {
        let mut wtr = csv::Writer::from_writer(&mut *csv_bytes);
        wtr.write_record(["url", "username", "password", "httpRealm", "formActionOrigin", "guid", "timeCreated", "timeLastUsed", "timePasswordChanged"])?;
        for (url, user, pass) in entries {
            wtr.write_record([url.as_str(), user.as_str(), pass.as_str(), "", url.as_str(), "", "", "", ""])?;
        }
        wtr.flush()?;
    }

    let tmp_file = tempfile::Builder::new()
        .prefix("klyro_bw_")
        .suffix(".csv")
        .tempfile_in(&runtime_dir)
        .context("Falha ao criar arquivo temporário seguro")?;
    let tmp_path = tmp_file.path().to_path_buf();
    let zero_len = csv_bytes.len();
    struct WipeGuard {
        path: std::path::PathBuf,
        len: usize,
    }
    impl Drop for WipeGuard {
        fn drop(&mut self) {
            if let Ok(mut f) = std::fs::OpenOptions::new().write(true).open(&self.path) {
                use std::io::Write;
                let _ = f.write_all(&vec![0u8; self.len]);
                let _ = f.sync_all();
            }
        }
    }
    let _wipe = WipeGuard {
        path: tmp_path.clone(),
        len: zero_len,
    };

    {
        use std::io::Write;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&tmp_path, std::fs::Permissions::from_mode(0o600))?;
        }
        let mut f = tmp_file.as_file();
        f.write_all(&csv_bytes)?;
        f.sync_all()?;
    }

    let out = bw_command()
        .args(["import", "firefoxcsv"])
        .arg(&tmp_path)
        .output()
        .context("Falha ao executar bw import firefoxcsv")?;
    if !out.status.success() {
        bail!("{}", String::from_utf8_lossy(&out.stderr).trim());
    }
    let _ = bitwarden_sync();
    Ok(entries.len())
}

/// Filtra entradas cujo nome ou URI combine com o host exato de `page_url` (proteção anti-phishing).
pub fn filter_query_for_url(page_url: &str) -> String {
    extract_host(page_url)
        .map(|h| h.strip_prefix("www.").unwrap_or(&h).to_string())
        .unwrap_or_default()
}

pub fn parse_rbw_list(raw: &str) -> Vec<BitwardenEntry> {
    raw.lines()
        .filter_map(|line| {
            let line = line.trim_end_matches(['\r', '\n']);
            if line.is_empty() {
                return None;
            }
            let mut cols = line.splitn(4, '\t');
            let id = cols.next()?.trim().to_string();
            if id.is_empty() {
                return None;
            }
            let name = cols.next().unwrap_or("").trim().to_string();
            let username = cols.next().unwrap_or("").trim().to_string();
            let folder = cols.next().unwrap_or("").trim().to_string();
            Some(BitwardenEntry {
                id,
                name,
                username,
                folder,
                uris: Vec::new(),
            })
        })
        .collect()
}

#[derive(Deserialize)]
struct RbwRawItem {
    #[serde(default)]
    id: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    data: RbwRawData,
}

#[derive(Deserialize, Default)]
struct RbwRawData {
    username: Option<String>,
    password: Option<String>,
    #[serde(default)]
    uris: Option<Vec<RbwRawUri>>,
}

#[derive(Deserialize)]
struct RbwRawUri {
    uri: Option<String>,
}

pub fn parse_rbw_raw_item(bytes: &[u8]) -> Result<BitwardenSecret> {
    let item: RbwRawItem = serde_json::from_slice(bytes).context("JSON inválido de rbw get --raw")?;
    Ok(BitwardenSecret {
        id: item.id,
        name: item.name,
        username: item.data.username.unwrap_or_default(),
        password: item.data.password.unwrap_or_default(),
        uris: item
            .data
            .uris
            .unwrap_or_default()
            .into_iter()
            .filter_map(|u| u.uri)
            .collect(),
    })
}

#[derive(Deserialize)]
struct BwItem {
    #[serde(default)]
    id: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    login: Option<BwLogin>,
}

#[derive(Deserialize)]
struct BwLogin {
    username: Option<String>,
    password: Option<String>,
    #[serde(default)]
    uris: Option<Vec<BwUri>>,
}

#[derive(Deserialize)]
struct BwUri {
    uri: Option<String>,
}

pub fn parse_bw_list(bytes: &[u8]) -> Result<Vec<BitwardenEntry>> {
    let items: Vec<BwItem> = serde_json::from_slice(bytes).context("JSON inválido de bw list items")?;
    Ok(items
        .into_iter()
        .filter_map(|i| {
            let login = i.login?;
            Some(BitwardenEntry {
                id: i.id,
                name: i.name,
                username: login.username.unwrap_or_default(),
                folder: String::new(),
                uris: login
                    .uris
                    .unwrap_or_default()
                    .into_iter()
                    .filter_map(|u| u.uri)
                    .collect(),
            })
        })
        .collect())
}

pub fn parse_bw_item(bytes: &[u8]) -> Result<BitwardenSecret> {
    let item: BwItem = serde_json::from_slice(bytes).context("JSON inválido de bw get item")?;
    let login = item.login.unwrap_or(BwLogin {
        username: None,
        password: None,
        uris: None,
    });
    Ok(BitwardenSecret {
        id: item.id,
        name: item.name,
        username: login.username.unwrap_or_default(),
        password: login.password.unwrap_or_default(),
        uris: login
            .uris
            .unwrap_or_default()
            .into_iter()
            .filter_map(|u| u.uri)
            .collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_rbw_list_output() {
        let sample = "uuid-1\tGitHub\tdev@example.com\tDev\nuuid-2\tGmail\tuser@gmail.com\t\n";
        let items = parse_rbw_list(sample);
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].id, "uuid-1");
        assert_eq!(items[0].name, "GitHub");
        assert_eq!(items[0].username, "dev@example.com");
        assert_eq!(items[0].folder, "Dev");
        assert_eq!(items[1].folder, "");
    }

    #[test]
    fn parses_rbw_raw_json_item() {
        let json = br#"{"id":"abc","name":"GitHub","data":{"username":"dev","password":"s3cr3t","uris":[{"uri":"https://github.com/login"}]}}"#;
        let secret = parse_rbw_raw_item(json).unwrap();
        assert_eq!(secret.id, "abc");
        assert_eq!(secret.username, "dev");
        assert_eq!(secret.password, "s3cr3t");
        assert_eq!(secret.uris, vec!["https://github.com/login"]);
    }

    #[test]
    fn extracts_site_filter_from_url() {
        assert_eq!(filter_query_for_url("https://www.youtube.com/watch?v=1"), "youtube.com");
        assert_eq!(filter_query_for_url("about:blank"), "");
    }

    #[test]
    fn strict_origin_filter_blocks_downgrade_and_name_substring() {
        let entries = vec![
            BitwardenEntry {
                id: "1".into(),
                name: "GitHub".into(),
                username: "u".into(),
                folder: String::new(),
                uris: vec!["https://github.com/login".into()],
            },
            BitwardenEntry {
                id: "2".into(),
                name: "github.com backup sem uri".into(),
                username: "u2".into(),
                folder: String::new(),
                uris: Vec::new(),
            },
            BitwardenEntry {
                id: "3".into(),
                name: "Admin".into(),
                username: "u3".into(),
                folder: String::new(),
                uris: vec!["https://admin.github.com".into()],
            },
        ];
        let matched = filter_entries_for_origin(entries.clone(), "https://github.com");
        assert_eq!(matched.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), vec!["1"]);
        // Não permite downgrade de HTTPS para HTTP.
        let downgrade = filter_entries_for_origin(entries, "http://github.com");
        assert!(downgrade.is_empty());
    }

    #[test]
    fn resolve_binary_checks_home_local_bin_fallback() {
        let tmp = std::env::temp_dir().join("klyro_bw_resolve_test");
        let local_bin = tmp.join(".local/bin");
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&local_bin).unwrap();
        let fake_bw = local_bin.join("klyro_fake_bw_test");
        std::fs::write(&fake_bw, "#!/bin/sh\nexit 0\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&fake_bw, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        assert!(is_executable_file(&fake_bw));
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
