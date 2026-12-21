# Klyro

Navegador nativo em **Rust** focado em **100% de compatibilidade web** (via **CEF / Chromium**), **baixo consumo de RAM**, **baixa latência** e **eficiência no modo *power saver***, com interface **vertical compacta** em GTK4 + libadwaita.

## Recursos

- **Interface vertical compacta (PT-BR):** abas na lateral esquerda, tema **escuro por padrão** (com alternância para Claro / Seguir sistema), seções separadas para abas **Fixadas** e **Abas**, botão de **Anônima**, escudo de **Adblock** com contagem ao vivo e barra de pesquisa/URL usando **Bing** por padrão.
- **Motor CEF (Chromium) com GPU direta (zero-copy):** pensado para rodar sobre X11/XWayland com **VA-API** (decode por hardware H.264/VP9/AV1 na AMD RX 6700 XT), rasterização GPU, **HTTP/3 (QUIC)**, cache persistente de bytecode V8 e remoção de telemetria/serviços em segundo plano.
- **Adblock nativo (`adblock-rust`):** mesmo motor do Brave, filtrando anúncios, trackers e telemetria antes de o V8 compilar scripts, com allowlist por site e suporte a listas `.txt` extras em `~/.local/share/klyro/adblock/`.
- **Hibernação automática de abas (10 min):** libera abas inativas para economizar RAM e CPU no *power saver* — **nunca** hiberna a aba ativa, abas fixadas, abas anônimas ou abas reproduzindo áudio.
- **Cofre de senhas nativo:** criptografia local **XChaCha20-Poly1305** com `zeroize` em memória e chave mestra armazenada exclusivamente no **KWallet / Secret Service** do KDE (`org.freedesktop.secrets`), sem senha mestra separada. Inclui busca, gerador de senhas fortes e cópia com limpeza automática da área de transferência.
- **Importador do Firefox:**
  - **Direto do perfil** (`~/.mozilla/firefox/...`): importa senhas (`logins.json` + `key4.db` via `libnss3`, seguro mesmo com o Firefox aberto), favoritos e histórico (`places.sqlite`).
  - **Via CSV:** importa arquivos `.csv` exportados pelo Firefox com deduplicação automática.
- **Essenciais V1:** restauração automática de sessão, modo anônimo, favoritos e histórico em SQLite, gerenciador de downloads e DevTools (`F12`).

## Estrutura

```text
├── rust-toolchain.toml
├── Cargo.toml
├── scripts/
│   ├── setup-cef.sh        # Baixa os binários CEF para ~/.local/share/cef
│   └── run-klyro.sh        # Launcher com VA-API + X11/XWayland + LD_LIBRARY_PATH
└── crates/
    ├── klyro-core/         # Config, URL/Bing, abas/hibernação, SQLite, adblock-rust, cofre KWallet, importador Firefox, flags CEF
    └── klyro/              # UI nativa GTK4 + libadwaita + host CEF
```

## Compilar e testar

```bash
cargo test --workspace
cargo build --release
./scripts/run-klyro.sh
```

## Ativar o motor Chromium (CEF)

```bash
./scripts/setup-cef.sh
CEF_PATH="$HOME/.local/share/cef" cargo build --release --features klyro/cef-backend
./scripts/run-klyro.sh
```

## Atalhos

| Atalho | Ação |
| :--- | :--- |
| `Ctrl+L` | Focar barra de endereço / busca (Bing) |
| `Ctrl+T` | Nova aba |
| `Ctrl+Shift+N` | Nova aba anônima |
| `Ctrl+W` | Fechar aba ativa |
| `Ctrl+R` / `F5` | Recarregar |
| `Ctrl+D` | Favoritar página |
| `Ctrl+B` | Ocultar / exibir barra lateral |
| `Ctrl+H` | Favoritos e histórico |
| `Ctrl+J` | Downloads |
| `Ctrl+Shift+P` | Cofre de senhas (KWallet) |
| `F12` | DevTools |
