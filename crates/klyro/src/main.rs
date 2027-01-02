mod cef_host;
mod mpris;
mod platform;
mod ui;

use adw::prelude::*;
use std::cell::RefCell;
use std::rc::Rc;
use ui::state::AppState;

fn collect_cli_urls() -> Vec<String> {
    std::env::args()
        .skip(1)
        .filter(|arg| !arg.is_empty() && !arg.starts_with('-'))
        .collect()
}

fn cli_arg_to_gfile(arg: &str) -> gtk::gio::File {
    if arg.contains("://") || arg.starts_with("about:") || arg.starts_with("data:") {
        gtk::gio::File::for_uri(arg)
    } else {
        let p = std::path::Path::new(arg);
        if p.exists() {
            gtk::gio::File::for_path(p)
        } else {
            gtk::gio::File::for_uri(arg)
        }
    }
}

struct SafeLogWriter;

impl std::io::Write for SafeLogWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let mut stderr = std::io::stderr().lock();
        let _ = std::io::Write::write_all(&mut stderr, buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        let mut stderr = std::io::stderr().lock();
        let _ = std::io::Write::flush(&mut stderr);
        Ok(())
    }
}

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

    let is_cef_subprocess = std::env::args().any(|a| a.starts_with("--type="));

    // Ignora erros EIO/BrokenPipe em stdout/stderr (ex.: terminal fechado ou reinício do host)
    // para que logs nunca derrubem o navegador com SIGABRT.
    tracing_subscriber::fmt()
        .with_writer(|| SafeLogWriter)
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    #[cfg(feature = "cef-backend")]
    if is_cef_subprocess {
        let paths = klyro_core::KlyroPaths::discover().expect("Diretórios XDG indisponíveis");
        let cfg = klyro_core::KlyroConfig::load(&paths).unwrap_or_default();
        if let Ok(Some(exit_code)) = cef_host::execute_subprocess_or_prepare(&cfg) {
            std::process::exit(exit_code);
        }
        std::process::exit(0);
    }
    let _ = is_cef_subprocess;

    // Embutimento X11/XWayland zero-copy GPU exige GDK_BACKEND=x11 antes da init do GTK4.
    if std::env::var_os("GDK_BACKEND").is_none() && std::env::var_os("DISPLAY").is_some() {
        unsafe {
            std::env::set_var("GDK_BACKEND", "x11");
        }
    }

    // Garante suporte a teclas mortas (acentos PT-BR: á, é, ã, ç...) no GTK4 sob KDE Wayland sem IBus/Fcitx.
    if std::env::var_os("GTK_IM_MODULE").is_none() {
        unsafe {
            std::env::set_var("GTK_IM_MODULE", "simple");
        }
    }

    #[cfg(all(target_os = "linux", feature = "cef-backend"))]
    platform::x11::init_threads();

    let cli_urls = collect_cli_urls();
    let app = adw::Application::builder()
        .application_id("br.klyro.Browser")
        .flags(gtk::gio::ApplicationFlags::HANDLES_OPEN)
        .build();

    // Instância única via D-Bus: se o Klyro já estiver aberto, encaminha os links
    // diretamente para a janela existente sem esbarrar no SingletonLock do CEF.
    if let Err(err) = app.register(gtk::gio::Cancellable::NONE) {
        tracing::warn!("Falha ao registrar D-Bus do Klyro: {err}");
    } else if app.is_remote() {
        if cli_urls.is_empty() {
            app.activate();
        } else {
            let files: Vec<gtk::gio::File> =
                cli_urls.iter().map(|u| cli_arg_to_gfile(u)).collect();
            app.open(&files, "");
        }
        return;
    }

    #[cfg(feature = "cef-backend")]
    let _cef_runtime = {
        let paths = klyro_core::KlyroPaths::discover().expect("Diretórios XDG indisponíveis");
        let cfg = klyro_core::KlyroConfig::load(&paths).unwrap_or_default();

        // Prepara ambiente/flags CEF no processo principal antes de inicializar o Chromium.
        match cef_host::execute_subprocess_or_prepare(&cfg) {
            Ok(Some(exit_code)) => std::process::exit(exit_code),
            Ok(None) => {}
            Err(err) => tracing::error!("Erro ao preparar CEF: {err}"),
        }

        match cef_host::initialize_cef(&cfg, &paths) {
            Ok(rt) => Some(rt),
            Err(err) => {
                tracing::error!("{err}");
                std::process::exit(1);
            }
        }
    };

    let handle_slot: Rc<RefCell<Option<ui::ExternalOpenHandle>>> = Rc::new(RefCell::new(None));
    let initial_urls_slot: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(cli_urls));

    {
        let handle_slot = handle_slot.clone();
        let initial_urls_slot = initial_urls_slot.clone();
        app.connect_activate(move |app| {
            if let Some(h) = handle_slot.borrow().as_ref() {
                h.window.present();
                return;
            }
            let init_urls = std::mem::take(&mut *initial_urls_slot.borrow_mut());
            match AppState::load() {
                Ok(state) => {
                    *handle_slot.borrow_mut() = Some(ui::build_window(app, state, init_urls));
                }
                Err(err) => {
                    tracing::error!("Falha ao inicializar Klyro: {err:#}");
                }
            }
        });
    }
    {
        let handle_slot = handle_slot.clone();
        app.connect_open(move |app, files, _| {
            let urls: Vec<String> = files.iter().map(|f| f.uri().to_string()).collect();
            if let Some(h) = handle_slot.borrow().as_ref() {
                h.window.present();
                for u in urls {
                    (h.open_url)(u);
                }
                return;
            }
            match AppState::load() {
                Ok(state) => {
                    *handle_slot.borrow_mut() = Some(ui::build_window(app, state, urls));
                }
                Err(err) => {
                    tracing::error!("Falha ao inicializar Klyro: {err:#}");
                }
            }
        });
    }

    let _exit = app.run_with_args::<&str>(&[]);

    // Libera explicitamente referências a janelas/CefHost/RequestContext antes de cef::shutdown().
    handle_slot.borrow_mut().take();
    drop(app);

    #[cfg(feature = "cef-backend")]
    {
        drop(_cef_runtime);
        cef_host::shutdown_cef();
    }
}
