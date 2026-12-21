use crate::url_bar::extract_origin;
use anyhow::{Context, Result, anyhow};
use base64::Engine as _;
use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::{Key, XChaCha20Poly1305, XNonce};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use zeroize::{Zeroize, Zeroizing};

const VAULT_MAGIC: &[u8; 8] = b"KLYROV01";
const KEYRING_APP: &str = "klyro-browser";
const KEYRING_KEY_NAME: &str = "vault-master-key-v1";
const NONCE_LEN: usize = 24;
const KEY_LEN: usize = 32;

/// Credencial salva no cofre criptografado.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PasswordEntry {
    pub id: String,
    pub origin: String,
    pub username: String,
    pub password: String,
    pub notes: String,
    pub created_at: i64,
    pub updated_at: i64,
}

impl Zeroize for PasswordEntry {
    fn zeroize(&mut self) {
        self.password.zeroize();
        self.notes.zeroize();
    }
}

/// Dados persistidos criptografados com `XChaCha20-Poly1305` (chave guardada no KWallet / Secret Service).
#[derive(Debug, Default, Serialize, Deserialize)]
struct VaultPayload {
    entries: Vec<PasswordEntry>,
}

/// Gerenciador de senhas nativo do Klyro.
/// A chave mestra é armazenada EXCLUSIVAMENTE no KWallet / Secret Service (`org.freedesktop.secrets`).
pub struct PasswordVault {
    vault_file: PathBuf,
    master_key: Zeroizing<[u8; KEY_LEN]>,
    entries: Vec<PasswordEntry>,
}

impl Drop for PasswordVault {
    fn drop(&mut self) {
        for entry in &mut self.entries {
            entry.zeroize();
        }
    }
}

impl PasswordVault {
    /// Abre (ou cria) o cofre usando a chave mestra obtida do KWallet / Secret Service do KDE.
    pub fn open_with_kwallet(vault_file: PathBuf) -> Result<Self> {
        let key = fetch_or_create_kwallet_key()?;
        Self::open_with_key(vault_file, key)
    }

    /// Construtor determinístico para testes unitários sem D-Bus.
    pub fn open_with_key(vault_file: PathBuf, master_key: Zeroizing<[u8; KEY_LEN]>) -> Result<Self> {
        let entries = if vault_file.exists() {
            let raw = fs::read(&vault_file)
                .with_context(|| format!("Falha ao ler cofre {}", vault_file.display()))?;
            Self::decrypt_payload(&raw, &master_key)?.entries
        } else {
            Vec::new()
        };

        Ok(Self {
            vault_file,
            master_key,
            entries,
        })
    }

    pub fn vault_file(&self) -> &Path {
        &self.vault_file
    }

    fn decrypt_payload(raw: &[u8], key: &[u8; KEY_LEN]) -> Result<VaultPayload> {
        if raw.len() < VAULT_MAGIC.len() + NONCE_LEN + 16 || &raw[..8] != VAULT_MAGIC {
            return Err(anyhow!("Formato do cofre inválido ou corrompido"));
        }
        let nonce = XNonce::from_slice(&raw[8..8 + NONCE_LEN]);
        let ciphertext = &raw[8 + NONCE_LEN..];
        let cipher = XChaCha20Poly1305::new(Key::from_slice(key));
        let plaintext = Zeroizing::new(
            cipher
                .decrypt(nonce, ciphertext)
                .map_err(|_| anyhow!("Não foi possível descriptografar o cofre com a chave do KWallet"))?,
        );
        let payload: VaultPayload = serde_json::from_slice(&plaintext)
            .context("Falha ao interpretar dados internos do cofre")?;
        Ok(payload)
    }

    pub fn save(&self) -> Result<()> {
        if let Some(parent) = self.vault_file.parent() {
            fs::create_dir_all(parent)?;
        }
        let payload = VaultPayload {
            entries: self.entries.clone(),
        };
        let plaintext = Zeroizing::new(serde_json::to_vec(&payload)?);
        let mut nonce_bytes = [0u8; NONCE_LEN];
        rand::rng().fill_bytes(&mut nonce_bytes);

        let cipher = XChaCha20Poly1305::new(Key::from_slice(&*self.master_key));
        let ciphertext = cipher
            .encrypt(XNonce::from_slice(&nonce_bytes), plaintext.as_slice())
            .map_err(|_| anyhow!("Falha ao criptografar o cofre"))?;

        let mut blob = Vec::with_capacity(VAULT_MAGIC.len() + NONCE_LEN + ciphertext.len());
        blob.extend_from_slice(VAULT_MAGIC);
        blob.extend_from_slice(&nonce_bytes);
        blob.extend_from_slice(&ciphertext);

        let tmp_path = self.vault_file.with_extension("bin.tmp");
        fs::write(&tmp_path, &blob)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&tmp_path, fs::Permissions::from_mode(0o600));
        }
        fs::rename(&tmp_path, &self.vault_file)?;
        Ok(())
    }

    pub fn entries(&self) -> &[PasswordEntry] {
        &self.entries
    }

    pub fn search(&self, query: &str) -> Vec<&PasswordEntry> {
        let q = query.trim().to_ascii_lowercase();
        if q.is_empty() {
            return self.entries.iter().collect();
        }
        self.entries
            .iter()
            .filter(|e| {
                e.origin.to_ascii_lowercase().contains(&q)
                    || e.username.to_ascii_lowercase().contains(&q)
                    || e.notes.to_ascii_lowercase().contains(&q)
            })
            .collect()
    }

    /// Busca estritamente pela origem exata (`scheme://host[:port]`) para evitar phishing.
    pub fn find_for_url(&self, url: &str) -> Vec<&PasswordEntry> {
        let Some(origin) = extract_origin(url) else {
            return Vec::new();
        };
        self.entries
            .iter()
            .filter(|e| e.origin.eq_ignore_ascii_case(&origin))
            .collect()
    }

    /// Insere ou atualiza credencial (deduplicando por origem + usuário).
    /// Retorna `true` se uma nova entrada foi criada, `false` se foi atualizada.
    pub fn upsert(
        &mut self,
        url_or_origin: &str,
        username: &str,
        password: &str,
        notes: &str,
    ) -> Result<bool> {
        let origin = extract_origin(url_or_origin)
            .unwrap_or_else(|| url_or_origin.trim().trim_end_matches('/').to_string());
        let now = chrono::Utc::now().timestamp();
        let user = username.trim().to_string();

        if let Some(existing) = self
            .entries
            .iter_mut()
            .find(|e| e.origin.eq_ignore_ascii_case(&origin) && e.username == user)
        {
            existing.password = password.to_string();
            if !notes.is_empty() {
                existing.notes = notes.to_string();
            }
            existing.updated_at = now;
            self.save()?;
            return Ok(false);
        }

        let mut id_bytes = [0u8; 12];
        rand::rng().fill_bytes(&mut id_bytes);
        let id = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(id_bytes);
        self.entries.push(PasswordEntry {
            id,
            origin,
            username: user,
            password: password.to_string(),
            notes: notes.to_string(),
            created_at: now,
            updated_at: now,
        });
        self.save()?;
        Ok(true)
    }

    /// Importa várias credenciais de uma só vez, salvando em disco apenas ao final.
    /// Retorna `(inseridas, ignoradas_duplicadas)`.
    pub fn merge_batch(&mut self, incoming: Vec<(String, String, String)>) -> Result<(usize, usize)> {
        let mut added = 0usize;
        let mut skipped = 0usize;
        let now = chrono::Utc::now().timestamp();

        for (raw_origin, username, password) in incoming {
            let origin = extract_origin(&raw_origin)
                .unwrap_or_else(|| raw_origin.trim().trim_end_matches('/').to_string());
            if origin.is_empty() || password.is_empty() {
                skipped += 1;
                continue;
            }
            let exists = self
                .entries
                .iter()
                .any(|e| e.origin.eq_ignore_ascii_case(&origin) && e.username == username);
            if exists {
                skipped += 1;
                continue;
            }
            let mut id_bytes = [0u8; 12];
            rand::rng().fill_bytes(&mut id_bytes);
            let id = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(id_bytes);
            self.entries.push(PasswordEntry {
                id,
                origin,
                username,
                password,
                notes: "Importado do Firefox".into(),
                created_at: now,
                updated_at: now,
            });
            added += 1;
        }

        if added > 0 {
            self.save()?;
        }
        Ok((added, skipped))
    }

    pub fn remove_by_id(&mut self, id: &str) -> Result<bool> {
        let before = self.entries.len();
        self.entries.retain(|e| e.id != id);
        let removed = self.entries.len() < before;
        if removed {
            self.save()?;
        }
        Ok(removed)
    }
}

/// Gera uma senha forte aleatória com letras maiúsculas, minúsculas, dígitos e símbolos.
pub fn generate_password(length: usize) -> String {
    const ALPHABET: &[u8] =
        b"abcdefghijkmnopqrstuvwxyzABCDEFGHJKLMNPQRSTUVWXYZ23456789!@#$%&*-_=+?";
    let len = length.clamp(12, 64);
    let mut bytes = vec![0u8; len];
    rand::rng().fill_bytes(&mut bytes);
    bytes
        .into_iter()
        .map(|b| ALPHABET[(b as usize) % ALPHABET.len()] as char)
        .collect()
}

/// Obtém ou cria a chave mestra de 32 bytes diretamente no KWallet / Secret Service (`org.freedesktop.secrets`).
fn fetch_or_create_kwallet_key() -> Result<Zeroizing<[u8; KEY_LEN]>> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .context("Falha ao inicializar runtime assíncrono para Secret Service")?;

    rt.block_on(async {
        let keyring = oo7::dbus::Service::new()
            .await
            .context("Não foi possível conectar ao KWallet / Secret Service (org.freedesktop.secrets)")?;
        let collection = keyring
            .default_collection()
            .await
            .context("Nenhuma coleção padrão disponível no KWallet / Secret Service")?;
        if collection.is_locked().await.unwrap_or(false) {
            collection
                .unlock(None)
                .await
                .context("KWallet está bloqueado e não foi destrancado")?;
        }

        let mut attrs = HashMap::new();
        attrs.insert("application", KEYRING_APP);
        attrs.insert("key", KEYRING_KEY_NAME);

        let items = collection.search_items(&attrs).await?;
        if let Some(item) = items.first() {
            let secret = item.secret().await?;
            let decoded = base64::engine::general_purpose::STANDARD
                .decode(secret.as_bytes())
                .context("Chave armazenada no KWallet está em formato inválido")?;
            if decoded.len() == KEY_LEN {
                let mut key = Zeroizing::new([0u8; KEY_LEN]);
                key.copy_from_slice(&decoded);
                return Ok(key);
            }
        }

        let mut key = Zeroizing::new([0u8; KEY_LEN]);
        rand::rng().fill_bytes(&mut *key);
        let encoded = Zeroizing::new(base64::engine::general_purpose::STANDARD.encode(&*key));
        collection
            .create_item("Klyro Cofre de Senhas", &attrs, encoded.as_bytes(), true, None)
            .await
            .context("Falha ao salvar chave do cofre no KWallet / Secret Service")?;
        Ok(key)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vault_encrypts_and_restricts_by_exact_origin() {
        let path = std::env::temp_dir().join("klyro_vault_test.bin");
        let _ = fs::remove_file(&path);
        let key = Zeroizing::new([42u8; KEY_LEN]);

        let mut vault = PasswordVault::open_with_key(path.clone(), key.clone()).unwrap();
        assert!(vault.upsert("https://github.com/login", "alice", "S3cr3t!", "").unwrap());
        assert_eq!(vault.find_for_url("https://github.com/settings").len(), 1);
        assert_eq!(vault.find_for_url("https://evil.github.com/login").len(), 0);
        drop(vault);

        let reopened = PasswordVault::open_with_key(path.clone(), key).unwrap();
        assert_eq!(reopened.entries().len(), 1);
        assert_eq!(reopened.entries()[0].password, "S3cr3t!");
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn generated_password_has_requested_length() {
        assert_eq!(generate_password(24).len(), 24);
    }
}
