use crate::url_bar::extract_host;
use crate::vault::PasswordVault;
use anyhow::{Context, Result, bail};
use serde::Deserialize;
use std::process::Command;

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
        if has_binary("bw") {
            Self::Bw
        } else if has_binary("rbw") {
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

fn has_binary(name: &str) -> bool {
    Command::new("sh")
        .arg("-c")
        .arg(format!("command -v {name} >/dev/null 2>&1"))
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

static BW_SESSION: std::sync::OnceLock<std::sync::Mutex<Option<String>>> =
    std::sync::OnceLock::new();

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
    std::env::var("BW_SESSION").ok().filter(|s| !s.is_empty())
}

fn set_bw_session(session: Option<String>) {
    if let Ok(mut g) = bw_session_store().lock() {
        *g = session;
    }
}

fn bw_command() -> Command {
    let mut cmd = Command::new("bw");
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
            if let Ok(out) = Command::new("rbw").arg("unlocked").output() {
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
            let out = Command::new("bw")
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
            let out = Command::new("rbw")
                .arg("unlock")
                .output()
                .context("Falha ao executar rbw unlock")?;
            if !out.status.success() {
                bail!("{}", String::from_utf8_lossy(&out.stderr).trim());
            }
            Ok(())
        }
        BitwardenBackend::Bw => bail!("Com o CLI oficial `bw`, desbloqueie no terminal e exporte BW_SESSION."),
        BitwardenBackend::None => bail!("Instale o cliente `rbw` (ex.: sudo pacman -S rbw)."),
    }
}

/// Bloqueia novamente o agente do Bitwarden.
pub fn bitwarden_lock() -> Result<()> {
    match BitwardenBackend::detect() {
        BitwardenBackend::Rbw => {
            let _ = Command::new("rbw").arg("lock").output();
            Ok(())
        }
        BitwardenBackend::Bw => {
            set_bw_session(None);
            let _ = bw_command().arg("lock").output();
            Ok(())
        }
        BitwardenBackend::None => bail!("Bitwarden CLI não instalado."),
    }
}

/// Sincroniza o cache local com os servidores da Bitwarden (ou Vaultwarden).
pub fn bitwarden_sync() -> Result<()> {
    match BitwardenBackend::detect() {
        BitwardenBackend::Rbw => {
            let out = Command::new("rbw")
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
            let out = Command::new("rbw")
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
            if !out.status.success() {
                bail!("{}", String::from_utf8_lossy(&out.stderr).trim());
            }
            parse_bw_list(&out.stdout)?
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
        })
        .collect())
}

/// Busca a senha de uma entrada específica sob demanda (evita manter senhas residentes na RAM).
pub fn bitwarden_get_password(id: &str) -> Result<String> {
    match BitwardenBackend::detect() {
        BitwardenBackend::Rbw => {
            let out = Command::new("rbw")
                .args(["get", id])
                .output()
                .context("Falha ao executar rbw get")?;
            if !out.status.success() {
                bail!("{}", String::from_utf8_lossy(&out.stderr).trim());
            }
            Ok(String::from_utf8_lossy(&out.stdout).trim_end_matches(['\r', '\n']).to_string())
        }
        BitwardenBackend::Bw => {
            let out = bw_command()
                .args(["get", "password", id])
                .output()
                .context("Falha ao executar bw get password")?;
            if !out.status.success() {
                bail!("{}", String::from_utf8_lossy(&out.stderr).trim());
            }
            Ok(String::from_utf8_lossy(&out.stdout).trim_end_matches(['\r', '\n']).to_string())
        }
        BitwardenBackend::None => bail!("Instale o cliente `rbw` (ex.: sudo pacman -S rbw)."),
    }
}

/// Busca os detalhes completos (usuário, senha e URIs) de um item `rbw` via JSON (`--raw`).
pub fn bitwarden_get_secret(id: &str) -> Result<BitwardenSecret> {
    match BitwardenBackend::detect() {
        BitwardenBackend::Rbw => {
            let out = Command::new("rbw")
                .args(["get", "--raw", id])
                .output()
                .context("Falha ao executar rbw get --raw")?;
            if !out.status.success() {
                bail!("{}", String::from_utf8_lossy(&out.stderr).trim());
            }
            parse_rbw_raw_item(&out.stdout)
        }
        BitwardenBackend::Bw => {
            let out = bw_command()
                .args(["get", "item", id])
                .output()
                .context("Falha ao executar bw get item")?;
            if !out.status.success() {
                bail!("{}", String::from_utf8_lossy(&out.stderr).trim());
            }
            parse_bw_item(&out.stdout)
        }
        BitwardenBackend::None => bail!("Instale o cliente `rbw` (ex.: sudo pacman -S rbw)."),
    }
}

/// Copia todas as entradas de login do Bitwarden desbloqueado para o cofre local KWallet (backup offline).
pub fn import_bitwarden_into_local_vault(vault: &mut PasswordVault) -> Result<(usize, usize)> {
    let entries = bitwarden_list("")?;
    let mut added = 0usize;
    let mut skipped = 0usize;
    for entry in entries {
        let Ok(secret) = bitwarden_get_secret(&entry.id) else {
            skipped += 1;
            continue;
        };
        if secret.password.is_empty() {
            skipped += 1;
            continue;
        }
        let origin = secret
            .uris
            .iter()
            .find(|u| u.starts_with("http://") || u.starts_with("https://"))
            .cloned()
            .unwrap_or_else(|| {
                if secret.name.contains('.') {
                    format!("https://{}", secret.name.trim())
                } else {
                    secret.name.clone()
                }
            });
        match vault.upsert(&origin, &secret.username, &secret.password, "Importado do Bitwarden") {
            Ok(_) => added += 1,
            Err(_) => skipped += 1,
        }
    }
    Ok((added, skipped))
}

/// Importa credenciais lidas do Firefox direto para o Bitwarden oficial (`bw import firefoxcsv`)
/// usando arquivo temporário em RAM (`$XDG_RUNTIME_DIR`, permissão `0600`) sobrescrito e apagado logo em seguida.
pub fn import_entries_into_bitwarden(entries: &[(String, String, String)]) -> Result<usize> {
    if entries.is_empty() {
        return Ok(0);
    }
    if BitwardenBackend::detect() != BitwardenBackend::Bw {
        bail!("Importação direta requer o CLI oficial `bw` instalado e desbloqueado.");
    }
    let runtime_dir = std::env::var_os("XDG_RUNTIME_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    let tmp_csv = runtime_dir.join(format!("klyro_bw_import_{}.csv", std::process::id()));

    // Serializa no formato oficial esperado por `bw import firefoxcsv`.
    let mut csv_bytes = Vec::new();
    {
        let mut wtr = csv::Writer::from_writer(&mut csv_bytes);
        wtr.write_record(["url", "username", "password", "httpRealm", "formActionOrigin", "guid", "timeCreated", "timeLastUsed", "timePasswordChanged"])?;
        for (url, user, pass) in entries {
            wtr.write_record([url.as_str(), user.as_str(), pass.as_str(), "", url.as_str(), "", "", "", ""])?;
        }
        wtr.flush()?;
    }

    // Cria com permissão 0600 apenas para o usuário atual.
    {
        use std::io::Write;
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts.open(&tmp_csv)?;
        f.write_all(&csv_bytes)?;
        f.sync_all()?;
    }

    let import_res = bw_command()
        .args(["import", "firefoxcsv"])
        .arg(&tmp_csv)
        .output()
        .context("Falha ao executar bw import firefoxcsv");

    // Sobrescreve com zeros e remove o arquivo temporário imediatamente.
    let zero_len = csv_bytes.len();
    let _ = std::fs::write(&tmp_csv, vec![0u8; zero_len]);
    let _ = std::fs::remove_file(&tmp_csv);

    let out = import_res?;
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
    uris: Vec<RbwRawUri>,
}

#[derive(Deserialize)]
struct RbwRawUri {
    uri: String,
}

pub fn parse_rbw_raw_item(bytes: &[u8]) -> Result<BitwardenSecret> {
    let item: RbwRawItem = serde_json::from_slice(bytes).context("JSON inválido de rbw get --raw")?;
    Ok(BitwardenSecret {
        id: item.id,
        name: item.name,
        username: item.data.username.unwrap_or_default(),
        password: item.data.password.unwrap_or_default(),
        uris: item.data.uris.into_iter().map(|u| u.uri).collect(),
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
    uris: Vec<BwUri>,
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
            })
        })
        .collect())
}

pub fn parse_bw_item(bytes: &[u8]) -> Result<BitwardenSecret> {
    let item: BwItem = serde_json::from_slice(bytes).context("JSON inválido de bw get item")?;
    let login = item.login.unwrap_or(BwLogin {
        username: None,
        password: None,
        uris: Vec::new(),
    });
    Ok(BitwardenSecret {
        id: item.id,
        name: item.name,
        username: login.username.unwrap_or_default(),
        password: login.password.unwrap_or_default(),
        uris: login.uris.into_iter().filter_map(|u| u.uri).collect(),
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
}
