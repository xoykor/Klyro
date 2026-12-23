use crate::storage::Storage;
use crate::vault::PasswordVault;
use anyhow::{Context, Result, anyhow};
use base64::Engine as _;
use libloading::{Library, Symbol};
use rusqlite::Connection;
use serde::Deserialize;
use std::ffi::{CStr, CString, c_char, c_int, c_uchar, c_uint, c_void};
use std::fs;
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use zeroize::Zeroizing;

/// Flag interna usada para executar a leitura `libnss3` do Firefox em subprocesso isolado,
/// evitando colisão com o `TrustStoreNSS` global do CEF/Chromium.
pub const HELPER_FLAG_READ_FF_LOGINS: &str = "--klyro-read-ff-logins";

/// Perfil do Firefox descoberto em `~/.mozilla/firefox`.
#[derive(Debug, Clone)]
pub struct FirefoxProfile {
    pub name: String,
    pub path: PathBuf,
    pub has_logins: bool,
    pub has_places: bool,
}

/// Resumo retornado após uma operação de importação.
#[derive(Debug, Clone, Default)]
pub struct FirefoxImportSummary {
    pub passwords_added: usize,
    pub passwords_skipped: usize,
    pub bookmarks_added: usize,
    pub history_added: usize,
}

/// Descobre perfis locais do Firefox sem ler nenhuma senha.
pub fn discover_firefox_profiles() -> Vec<FirefoxProfile> {
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
        return Vec::new();
    };
    let base = home.join(".mozilla/firefox");
    if !base.is_dir() {
        return Vec::new();
    }

    let mut profiles = Vec::new();
    if let Ok(entries) = fs::read_dir(&base) {
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            let has_logins = path.join("logins.json").is_file() && path.join("key4.db").is_file();
            let has_places = path.join("places.sqlite").is_file();
            if has_logins || has_places {
                profiles.push(FirefoxProfile {
                    name,
                    path,
                    has_logins,
                    has_places,
                });
            }
        }
    }
    profiles.sort_by(|a, b| b.has_logins.cmp(&a.has_logins).then(a.name.cmp(&b.name)));
    profiles
}

/// Importa senhas de um arquivo CSV exportado pelo Firefox (`url,username,password,...`).
pub fn import_passwords_from_csv(vault: &mut PasswordVault, csv_path: &Path) -> Result<(usize, usize)> {
    let mut reader = csv::ReaderBuilder::new()
        .flexible(true)
        .from_path(csv_path)
        .with_context(|| format!("Falha ao abrir CSV {}", csv_path.display()))?;

    let headers = reader
        .headers()
        .context("CSV sem cabeçalho válido")?
        .iter()
        .enumerate()
        .map(|(i, h)| {
            let clean = if i == 0 {
                h.trim_start_matches('\u{feff}')
            } else {
                h
            };
            clean.trim().to_ascii_lowercase()
        })
        .collect::<Vec<_>>();

    let idx_url = headers
        .iter()
        .position(|h| h == "url" || h == "origin" || h == "hostname")
        .ok_or_else(|| anyhow!("Coluna 'url' não encontrada no CSV"))?;
    let idx_user = headers
        .iter()
        .position(|h| h == "username" || h == "user");
    let idx_pass = headers
        .iter()
        .position(|h| h == "password")
        .ok_or_else(|| anyhow!("Coluna 'password' não encontrada no CSV"))?;

    let mut batch = Vec::new();
    for row in reader.records() {
        let rec = row?;
        let url = rec.get(idx_url).unwrap_or("").trim().to_string();
        let user = idx_user
            .and_then(|i| rec.get(i))
            .unwrap_or("")
            .trim()
            .to_string();
        let pass = rec.get(idx_pass).unwrap_or("").to_string();
        // Ignora entradas internas do próprio Firefox Sync.
        if url.is_empty() || url.starts_with("chrome://") || url.starts_with("about:") {
            continue;
        }
        batch.push((url, user, pass));
    }

    vault.merge_batch(batch)
}

#[derive(Deserialize)]
struct FirefoxLoginsFile {
    #[serde(default)]
    logins: Vec<FirefoxLoginEntry>,
}

#[derive(Deserialize)]
struct FirefoxLoginEntry {
    #[serde(default)]
    hostname: String,
    #[serde(default, rename = "encryptedUsername")]
    encrypted_username: String,
    #[serde(default, rename = "encryptedPassword")]
    encrypted_password: String,
}

#[repr(C)]
struct SecItem {
    item_type: c_uint,
    data: *mut c_uchar,
    len: c_uint,
}

/// Importa senhas DIRETAMENTE do perfil do Firefox (`logins.json` + `key4.db`) usando `libnss3.so`
/// em um subprocesso isolado (seguro para chamar dentro de um processo com CEF/Chromium ativo).
pub fn import_passwords_from_profile_isolated(
    vault: &mut PasswordVault,
    profile_dir: &Path,
    primary_password: Option<&str>,
) -> Result<(usize, usize)> {
    let decrypted = read_passwords_from_profile_isolated(profile_dir, primary_password)?;
    vault.merge_batch(decrypted)
}

/// Importa senhas DIRETAMENTE do perfil do Firefox (`logins.json` + `key4.db`) usando `libnss3.so`.
/// Funciona mesmo se o Firefox estiver aberto (copia os arquivos para um diretório temporário)
/// e suporta perfis protegidos por senha principal.
///
/// ATENÇÃO: não chame diretamente em um processo que já inicializou CEF/Chromium — prefira
/// [`import_passwords_from_profile_isolated`] para evitar `SIGSEGV` no `TrustStoreNSS`.
pub fn import_passwords_from_profile(
    vault: &mut PasswordVault,
    profile_dir: &Path,
    primary_password: Option<&str>,
) -> Result<(usize, usize)> {
    let decrypted = read_passwords_from_profile(profile_dir, primary_password)?;
    vault.merge_batch(decrypted)
}

/// Executa [`read_passwords_from_profile`] em um subprocesso isolado do próprio executável
/// (`--klyro-read-ff-logins`), garantindo que `NSS_Init`/`NSS_Shutdown` nunca interfiram no
/// estado global de `libnss3.so` usado pelo `net::TrustStoreNSS` do CEF/Chromium.
pub fn read_passwords_from_profile_isolated(
    profile_dir: &Path,
    primary_password: Option<&str>,
) -> Result<Vec<(String, String, String)>> {
    let exe = std::env::current_exe()
        .context("Não foi possível localizar o executável do Klyro para o helper NSS")?;
    let mut child = Command::new(exe)
        .arg(HELPER_FLAG_READ_FF_LOGINS)
        .arg(profile_dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("Falha ao iniciar subprocesso isolado para leitura do Firefox")?;

    if let Some(mut stdin) = child.stdin.take() {
        if let Some(pw) = primary_password
            && !pw.is_empty()
        {
            let _ = stdin.write_all(pw.as_bytes());
        }
        // Fecha stdin imediatamente para sinalizar EOF ao subprocesso.
    }

    let output = child
        .wait_with_output()
        .context("Falha ao aguardar subprocesso de leitura do Firefox")?;
    let stdout = Zeroizing::new(output.stdout);

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        if !stderr.is_empty() {
            return Err(anyhow!("{stderr}"));
        }
        return Err(anyhow!(
            "Subprocesso NSS encerrou com status {}",
            output.status
        ));
    }

    serde_json::from_slice(&stdout)
        .context("Falha ao interpretar resposta JSON do subprocesso de leitura do Firefox")
}

/// Ponto de entrada do subprocesso interno (`--klyro-read-ff-logins <profile_dir>`).
/// Lê a senha principal opcional via `stdin`, grava o JSON em `stdout` e retorna o exit code.
pub fn run_firefox_logins_helper_from_stdin(profile_dir: &Path) -> i32 {
    let mut pw_buf = Zeroizing::new(String::new());
    let _ = std::io::stdin().read_to_string(&mut pw_buf);
    let pw_opt = (!pw_buf.is_empty()).then_some(pw_buf.as_str());

    let entries = match read_passwords_from_profile(profile_dir, pw_opt) {
        Ok(list) => list,
        Err(err) => {
            eprintln!("{err:#}");
            return 1;
        }
    };

    let json = match serde_json::to_string(&entries) {
        Ok(s) => Zeroizing::new(s),
        Err(err) => {
            eprintln!("Falha ao serializar credenciais: {err}");
            return 1;
        }
    };

    let mut stdout = std::io::stdout();
    if stdout.write_all(json.as_bytes()).is_err() || stdout.flush().is_err() {
        return 1;
    }
    0
}

/// Lê e descriptografa senhas de um perfil local do Firefox via `libnss3` (em memória,
/// usando cópia temporária `0700` para funcionar mesmo com o Firefox aberto).
///
/// ATENÇÃO: não chame diretamente em um processo que já inicializou CEF/Chromium — prefira
/// [`read_passwords_from_profile_isolated`].
pub fn read_passwords_from_profile(
    profile_dir: &Path,
    primary_password: Option<&str>,
) -> Result<Vec<(String, String, String)>> {
    let logins_src = profile_dir.join("logins.json");
    let key4_src = profile_dir.join("key4.db");
    if !logins_src.is_file() || !key4_src.is_file() {
        return Err(anyhow!(
            "O perfil selecionado não contém logins.json e key4.db"
        ));
    }

    // Copia para diretório temporário seguro criado com permissão 0700 (evita lock do Firefox aberto).
    let tmp_dir = tempfile::Builder::new()
        .prefix("klyro_ff_nss_")
        .tempdir()
        .context("Falha ao criar diretório temporário seguro para NSS")?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(tmp_dir.path(), fs::Permissions::from_mode(0o700))?;
    }

    let copy_writable = |src: &Path, dst: &Path| -> Result<()> {
        fs::copy(src, dst)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(dst, fs::Permissions::from_mode(0o600));
        }
        Ok(())
    };

    copy_writable(&key4_src, &tmp_dir.path().join("key4.db"))?;
    for extra in ["key4.db-wal", "key4.db-shm", "cert9.db", "pkcs11.txt"] {
        let p = profile_dir.join(extra);
        if p.is_file() {
            let _ = copy_writable(&p, &tmp_dir.path().join(extra));
        }
    }
    let logins_raw = Zeroizing::new(fs::read_to_string(&logins_src)?);
    let parsed: FirefoxLoginsFile =
        serde_json::from_str(&logins_raw).context("logins.json inválido")?;

    decrypt_with_nss(tmp_dir.path(), &parsed.logins, primary_password)
}

fn decrypt_with_nss(
    nss_dir: &Path,
    logins: &[FirefoxLoginEntry],
    primary_password: Option<&str>,
) -> Result<Vec<(String, String, String)>> {
    let pw_cstr = Zeroizing::new(
        CString::new(primary_password.unwrap_or(""))
            .context("Senha principal contém byte nulo inválido")?
            .into_bytes_with_nul(),
    );
    unsafe {
        let lib = Library::new("libnss3.so")
            .context("libnss3.so não encontrada no sistema (instale o pacote nss)")?;

        type NssInitFn = unsafe extern "C" fn(*const c_char) -> c_int;
        type NssShutdownFn = unsafe extern "C" fn() -> c_int;
        type Pk11GetInternalKeySlotFn = unsafe extern "C" fn() -> *mut c_void;
        type Pk11CheckUserPasswordFn = unsafe extern "C" fn(*mut c_void, *const c_char) -> c_int;
        type Pk11FreeSlotFn = unsafe extern "C" fn(*mut c_void);
        type Pk11SdrDecryptFn = unsafe extern "C" fn(*mut SecItem, *mut SecItem, *mut c_void) -> c_int;
        type SecItemFreeItemFn = unsafe extern "C" fn(*mut SecItem, c_int);

        let nss_init: Symbol<NssInitFn> = lib.get(b"NSS_Init\0")?;
        let nss_shutdown: Symbol<NssShutdownFn> = lib.get(b"NSS_Shutdown\0")?;
        let get_slot: Symbol<Pk11GetInternalKeySlotFn> = lib.get(b"PK11_GetInternalKeySlot\0")?;
        let check_pw: Symbol<Pk11CheckUserPasswordFn> = lib.get(b"PK11_CheckUserPassword\0")?;
        let free_slot: Symbol<Pk11FreeSlotFn> = lib.get(b"PK11_FreeSlot\0")?;
        let sdr_decrypt: Symbol<Pk11SdrDecryptFn> = lib.get(b"PK11SDR_Decrypt\0")?;
        let zfree_item: Option<Symbol<SecItemFreeItemFn>> = lib.get(b"SECITEM_ZfreeItem\0").ok();
        let free_item: Symbol<SecItemFreeItemFn> = lib.get(b"SECITEM_FreeItem\0")?;

        let sql_dir = CString::new(format!("sql:{}", nss_dir.display()))?;
        if nss_init(sql_dir.as_ptr()) != 0 {
            return Err(anyhow!("Falha ao inicializar NSS com key4.db do Firefox"));
        }

        let slot = get_slot();
        if slot.is_null() {
            nss_shutdown();
            return Err(anyhow!("Não foi possível abrir o slot de chaves do NSS"));
        }

        struct NssGuard<'a> {
            slot: *mut c_void,
            free_slot: &'a Symbol<'a, Pk11FreeSlotFn>,
            nss_shutdown: &'a Symbol<'a, NssShutdownFn>,
        }
        impl Drop for NssGuard<'_> {
            fn drop(&mut self) {
                unsafe {
                    if !self.slot.is_null() {
                        (self.free_slot)(self.slot);
                    }
                    (self.nss_shutdown)();
                }
            }
        }
        let _guard = NssGuard {
            slot,
            free_slot: &free_slot,
            nss_shutdown: &nss_shutdown,
        };

        let pw_status = check_pw(slot, pw_cstr.as_ptr() as *const c_char);
        if pw_status != 0 {
            return Err(anyhow!(
                "Senha principal do Firefox incorreta ou necessária para este perfil"
            ));
        }

        let decrypt_b64 = |b64: &str| -> Result<String> {
            let mut decoded = Zeroizing::new(
                base64::engine::general_purpose::STANDARD
                    .decode(b64.trim())
                    .context("Base64 inválido em logins.json")?,
            );
            let mut input = SecItem {
                item_type: 0,
                data: decoded.as_mut_ptr(),
                len: decoded.len() as c_uint,
            };
            let mut output = SecItem {
                item_type: 0,
                data: std::ptr::null_mut(),
                len: 0,
            };
            if sdr_decrypt(&mut input, &mut output, std::ptr::null_mut()) != 0 {
                return Err(anyhow!("PK11SDR_Decrypt falhou"));
            }
            let slice = if output.data.is_null() || output.len == 0 {
                &[]
            } else {
                std::slice::from_raw_parts(output.data, output.len as usize)
            };
            let text = String::from_utf8_lossy(slice).into_owned();
            let _ = CStr::from_bytes_with_nul;
            if let Some(ref zf) = zfree_item {
                zf(&mut output, 0);
            } else {
                free_item(&mut output, 0);
            }
            Ok(text)
        };

        let mut results = Vec::new();
        for login in logins {
            if login.hostname.is_empty()
                || login.hostname.starts_with("chrome://")
                || login.encrypted_password.is_empty()
            {
                continue;
            }
            let user = if login.encrypted_username.is_empty() {
                String::new()
            } else {
                match decrypt_b64(&login.encrypted_username) {
                    Ok(u) => u,
                    Err(_) => continue,
                }
            };
            if let Ok(pass) = decrypt_b64(&login.encrypted_password) {
                results.push((login.hostname.clone(), user, pass));
            }
        }

        Ok(results)
    }
}

fn copy_places_snapshot(profile_dir: &Path) -> Result<(tempfile::TempDir, PathBuf)> {
    let src = profile_dir.join("places.sqlite");
    if !src.is_file() {
        return Err(anyhow!("places.sqlite não encontrado neste perfil"));
    }
    let tmp_dir = tempfile::Builder::new()
        .prefix("klyro_ff_places_")
        .tempdir()
        .context("Falha ao criar diretório temporário seguro para places.sqlite")?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(tmp_dir.path(), fs::Permissions::from_mode(0o700))?;
    }
    let dst = tmp_dir.path().join("places.sqlite");
    fs::copy(&src, &dst)?;
    for suffix in ["-wal", "-shm"] {
        let extra = profile_dir.join(format!("places.sqlite{suffix}"));
        if extra.is_file() {
            let _ = fs::copy(&extra, tmp_dir.path().join(format!("places.sqlite{suffix}")));
        }
    }
    Ok((tmp_dir, dst))
}

/// Importa favoritos do Firefox (`places.sqlite`).
pub fn import_bookmarks_from_profile(storage: &Storage, profile_dir: &Path) -> Result<usize> {
    let (_tmp_dir, db_path) = copy_places_snapshot(profile_dir)?;
    let conn = Connection::open(&db_path)?;
    let mut stmt = conn.prepare(
        "SELECT p.url, COALESCE(NULLIF(b.title, ''), p.title, p.url) AS title,
                COALESCE(parent.title, 'Firefox') AS folder
         FROM moz_bookmarks b
         JOIN moz_places p ON b.fk = p.id
         LEFT JOIN moz_bookmarks parent ON b.parent = parent.id
         WHERE b.type = 1
           AND (p.url LIKE 'http://%' OR p.url LIKE 'https://%')
         ORDER BY b.parent, b.position",
    )?;
    let mut added = 0usize;
    let rows = stmt.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
        ))
    })?;
    for row in rows {
        let (url, title, folder) = row?;
        let folder_name = match folder.trim() {
            "" => "Firefox",
            "toolbar" => "Barra de favoritos",
            "unfiled" => "Outros favoritos",
            "menu" => "Menu Favoritos",
            other => other,
        };
        if storage.insert_bookmark_if_missing(&url, &title, folder_name)? {
            added += 1;
        }
    }
    Ok(added)
}

/// Importa histórico recente do Firefox (`places.sqlite`).
pub fn import_history_from_profile(
    storage: &Storage,
    profile_dir: &Path,
    max_items: usize,
) -> Result<usize> {
    let (_tmp_dir, db_path) = copy_places_snapshot(profile_dir)?;
    let conn = Connection::open(&db_path)?;
    let mut stmt = conn.prepare(
        "SELECT url, COALESCE(title, ''), COALESCE(visit_count, 1),
                COALESCE(last_visit_date, 0) / 1000000
         FROM moz_places
         WHERE hidden = 0
           AND (url LIKE 'http://%' OR url LIKE 'https://%')
           AND last_visit_date IS NOT NULL
         ORDER BY last_visit_date DESC
         LIMIT ?1",
    )?;
    let mut added = 0usize;
    let limit = i64::try_from(max_items).unwrap_or(i64::MAX);
    let rows = stmt.query_map([limit], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, i64>(2)?,
            row.get::<_, i64>(3)?,
        ))
    })?;
    for row in rows {
        let (url, title, count, ts) = row?;
        if storage.import_history_item(&url, &title, count, ts)? {
            added += 1;
        }
    }
    Ok(added)
}

#[cfg(test)]
mod tests {
    use super::*;
    use zeroize::Zeroizing;

    #[test]
    fn imports_firefox_csv_and_deduplicates() {
        let csv_path = std::env::temp_dir().join("klyro_ff_test.csv");
        let vault_path = std::env::temp_dir().join("klyro_ff_vault_test.bin");
        let _ = fs::remove_file(&vault_path);

        fs::write(
            &csv_path,
            "\"url\",\"username\",\"password\",\"httpRealm\",\"formActionOrigin\"\n\
             \"https://example.com\",\"user1\",\"pass123\",\"\",\"https://example.com\"\n\
             \"https://example.com\",\"user1\",\"pass123\",\"\",\"https://example.com\"\n\
             \"chrome://FirefoxAccounts\",\"sync\",\"nope\",\"\",\"\"\n",
        )
        .unwrap();

        let mut vault =
            PasswordVault::open_with_key(vault_path.clone(), Zeroizing::new([7u8; 32])).unwrap();
        let (added, skipped) = import_passwords_from_csv(&mut vault, &csv_path).unwrap();
        assert_eq!(added, 1);
        assert_eq!(skipped, 1);

        let _ = fs::remove_file(&csv_path);
        let _ = fs::remove_file(&vault_path);
    }

    #[test]
    fn read_passwords_errors_cleanly_for_missing_profile() {
        let res = read_passwords_from_profile(
            Path::new("/tmp/klyro_nonexistent_ff_profile_test"),
            None,
        );
        assert!(res.is_err());
    }
}
