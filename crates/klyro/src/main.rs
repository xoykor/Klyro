mod cef_host;
mod platform;
mod ui;

use adw::prelude::*;
use ui::state::AppState;

fn main() {
    // Subprocesso isolado para ler logins.json/key4.db via libnss3.so sem tocar no TrustStoreNSS do CEF.
    let mut raw_args = std::env::args().skip(1);
    if raw_args.next().as_deref() == Some(klyro_core::HELPER_FLAG_READ_FF_LOGINS) {
        let Some(profile_dir) = raw_args.next() else {
            eprintln!(
                "Uso interno: {} <profile_dir>",
                klyro_core::HELPER_FLAG_READ_FF_LOGINS
            );
            std::process::exit(2);
        };
        std::process::exit(klyro_core::run_firefox_logins_helper_from_stdin(
            std::path::Path::new(&profile_dir),
        ));
    }

    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    #[cfg(feature = "cef-backend")]
    let _cef_runtime = {
        let paths = klyro_core::KlyroPaths::discover().expect("Diretórios XDG indisponíveis");
        let cfg = klyro_core::KlyroConfig::load(&paths).unwrap_or_default();

        // Embutimento X11/XWayland zero-copy GPU exige GDK_BACKEND=x11 antes da init do GTK4.
        if std::env::var_os("GDK_BACKEND").is_none() && std::env::var_os("DISPLAY").is_some() {
            unsafe {
                std::env::set_var("GDK_BACKEND", "x11");
            }
        }

        // Subprocessos do Chromium (renderer/gpu/utility/zygote) saem imediatamente aqui.
        match cef_host::execute_subprocess_or_prepare(&cfg) {
            Ok(Some(exit_code)) => std::process::exit(exit_code),
            Ok(None) => {}
            Err(err) => tracing::error!("Erro no subprocesso CEF: {err}"),
        }

        match cef_host::initialize_cef(&cfg, &paths) {
            Ok(rt) => Some(rt),
            Err(err) => {
                tracing::error!("{err}");
                std::process::exit(1);
            }
        }
    };

    let app = adw::Application::builder()
        .application_id("br.klyro.Browser")
        .build();

    app.connect_activate(|app| match AppState::load() {
        Ok(state) => ui::build_window(app, state),
        Err(err) => {
            tracing::error!("Falha ao inicializar Klyro: {err:#}");
        }
    });

    let _exit = app.run_with_args::<&str>(&[]);

    #[cfg(feature = "cef-backend")]
    {
        drop(_cef_runtime);
        cef_host::shutdown_cef();
    }
}
