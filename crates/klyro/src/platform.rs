use gdk4_x11::X11Surface;
use gtk::prelude::*;
use std::time::Duration;

/// Extrai o `XID` nativo da janela GTK4 quando executando sob X11 / XWayland.
/// Esse identificador permite embutir o CEF em modo windowed zero-copy na GPU.
pub fn extract_xid(widget: &impl IsA<gtk::Widget>) -> Option<u64> {
    let native = widget.native()?;
    let surface = native.surface()?;
    let x11_surface = surface.downcast_ref::<X11Surface>()?;
    Some(x11_surface.xid())
}

/// Copia texto sensível para a área de transferência e agenda limpeza automática após `clear_after_secs`.
pub fn copy_secret_with_auto_clear(
    widget: &impl IsA<gtk::Widget>,
    text: &str,
    clear_after_secs: u64,
) {
    let clipboard = widget.clipboard();
    let owned = text.to_string();
    clipboard.set_text(&owned);

    if clear_after_secs > 0 {
        let clipboard_clone = clipboard.clone();
        gtk::glib::timeout_add_local_once(Duration::from_secs(clear_after_secs), move || {
            let cb_set = clipboard_clone.clone();
            clipboard_clone.read_text_async(gtk::gio::Cancellable::NONE, move |res| {
                if let Ok(Some(current)) = res
                    && current.as_str() == owned
                {
                    cb_set.set_text("");
                }
            });
        });
    }
}

/// Controle direto de janelas filhas X11 para o embedding zero-copy GPU do CEF.
///
/// Como janelas GTK4 com CSD usam visual ARGB de 32 bits e o Chromium/ANGLE/GLX/EGL
/// exige um pai com visual de 24 bits compatível com a tela padrão, criamos um
/// container filho de 24 bits (`create_host_window_24bit`) e acoplamos o CEF dentro dele.
#[cfg(all(target_os = "linux", feature = "cef-backend"))]
pub mod x11 {
    use std::ffi::c_void;

    type Display = c_void;
    type Visual = c_void;
    type Window = std::os::raw::c_ulong;
    type Colormap = std::os::raw::c_ulong;

    const INPUT_OUTPUT: std::os::raw::c_uint = 1;
    const CW_BACK_PIXEL: std::os::raw::c_ulong = 1 << 1;
    const CW_BORDER_PIXEL: std::os::raw::c_ulong = 1 << 3;
    const CW_COLORMAP: std::os::raw::c_ulong = 1 << 13;
    const REVERT_TO_PARENT: std::os::raw::c_int = 2;
    const CURRENT_TIME: std::os::raw::c_ulong = 0;

    #[repr(C)]
    #[derive(Default)]
    struct XSetWindowAttributes {
        background_pixmap: std::os::raw::c_ulong,
        background_pixel: std::os::raw::c_ulong,
        border_pixmap: std::os::raw::c_ulong,
        border_pixel: std::os::raw::c_ulong,
        bit_gravity: std::os::raw::c_int,
        win_gravity: std::os::raw::c_int,
        backing_store: std::os::raw::c_int,
        backing_planes: std::os::raw::c_ulong,
        backing_pixel: std::os::raw::c_ulong,
        save_under: std::os::raw::c_int,
        event_mask: std::os::raw::c_long,
        do_not_propagate_mask: std::os::raw::c_long,
        override_redirect: std::os::raw::c_int,
        colormap: Colormap,
        cursor: std::os::raw::c_ulong,
    }

    #[link(name = "X11")]
    unsafe extern "C" {
        fn XDefaultScreen(display: *mut Display) -> std::os::raw::c_int;
        fn XDefaultDepth(display: *mut Display, screen: std::os::raw::c_int) -> std::os::raw::c_int;
        fn XDefaultVisual(display: *mut Display, screen: std::os::raw::c_int) -> *mut Visual;
        fn XDefaultColormap(display: *mut Display, screen: std::os::raw::c_int) -> Colormap;
        fn XCreateWindow(
            display: *mut Display,
            parent: Window,
            x: std::os::raw::c_int,
            y: std::os::raw::c_int,
            width: std::os::raw::c_uint,
            height: std::os::raw::c_uint,
            border_width: std::os::raw::c_uint,
            depth: std::os::raw::c_int,
            class: std::os::raw::c_uint,
            visual: *mut Visual,
            valuemask: std::os::raw::c_ulong,
            attributes: *mut XSetWindowAttributes,
        ) -> Window;
        fn XDestroyWindow(display: *mut Display, window: Window) -> std::os::raw::c_int;
        fn XMoveResizeWindow(
            display: *mut Display,
            window: Window,
            x: std::os::raw::c_int,
            y: std::os::raw::c_int,
            width: std::os::raw::c_uint,
            height: std::os::raw::c_uint,
        ) -> std::os::raw::c_int;
        fn XMapWindow(display: *mut Display, window: Window) -> std::os::raw::c_int;
        fn XUnmapWindow(display: *mut Display, window: Window) -> std::os::raw::c_int;
        fn XRaiseWindow(display: *mut Display, window: Window) -> std::os::raw::c_int;
        fn XDefaultRootWindow(display: *mut Display) -> Window;
        fn XSetInputFocus(
            display: *mut Display,
            focus: Window,
            revert_to: std::os::raw::c_int,
            time: std::os::raw::c_ulong,
        ) -> std::os::raw::c_int;
        fn XSync(display: *mut Display, discard: std::os::raw::c_int) -> std::os::raw::c_int;
        fn XFlush(display: *mut Display) -> std::os::raw::c_int;
        fn XQueryTree(
            display: *mut Display,
            w: Window,
            root_return: *mut Window,
            parent_return: *mut Window,
            children_return: *mut *mut Window,
            nchildren_return: *mut std::os::raw::c_uint,
        ) -> std::os::raw::c_int;
        fn XFree(data: *mut c_void) -> std::os::raw::c_int;
        fn XInitThreads() -> std::os::raw::c_int;
        fn XOpenDisplay(name: *const std::os::raw::c_char) -> *mut Display;
        fn XkbKeycodeToKeysym(
            display: *mut Display,
            kc: std::os::raw::c_uchar,
            group: std::os::raw::c_int,
            level: std::os::raw::c_int,
        ) -> std::os::raw::c_ulong;
    }

    /// Cria um container filho de 24 bits (visual padrão da tela) dentro da janela GTK4 de 32 bits.
    pub fn create_host_window_24bit(
        display: *mut c_void,
        gtk_parent_xid: u64,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        mapped: bool,
    ) -> u64 {
        if display.is_null() || gtk_parent_xid == 0 {
            return 0;
        }
        unsafe {
            let screen = XDefaultScreen(display);
            let depth = XDefaultDepth(display, screen);
            let visual = XDefaultVisual(display, screen);
            let _root = XDefaultRootWindow(display);
            let colormap = XDefaultColormap(display, screen);
            let mut attrs = XSetWindowAttributes {
                background_pixel: 0x18181b,
                border_pixel: 0,
                colormap,
                ..Default::default()
            };
            let mask = CW_BACK_PIXEL | CW_BORDER_PIXEL | CW_COLORMAP;
            let win = XCreateWindow(
                display,
                gtk_parent_xid as Window,
                x,
                y,
                w.max(100) as u32,
                h.max(100) as u32,
                0,
                depth,
                INPUT_OUTPUT,
                visual,
                mask,
                &mut attrs,
            );
            if win == 0 {
                return 0;
            }
            if mapped {
                XMapWindow(display, win);
                XRaiseWindow(display, win);
            }
            XSync(display, 0);
            win as u64
        }
    }

    pub fn destroy_window(display: *mut c_void, win: u64) {
        if display.is_null() || win == 0 {
            return;
        }
        unsafe {
            XDestroyWindow(display, win as Window);
            XFlush(display);
        }
    }

    /// Retorna `true` se a janela X11 ainda possui janelas filhas vivas (ex.: `cef_xid`).
    /// Usado antes de destruir o container pai para não causar `BadWindow` nem crash do processo GPU/EGL.
    pub fn window_has_children(display: *mut c_void, win: u64) -> bool {
        if display.is_null() || win == 0 {
            return false;
        }
        unsafe {
            let mut root: Window = 0;
            let mut parent: Window = 0;
            let mut children: *mut Window = std::ptr::null_mut();
            let mut nchildren: std::os::raw::c_uint = 0;
            let status = XQueryTree(
                display,
                win as Window,
                &mut root,
                &mut parent,
                &mut children,
                &mut nchildren,
            );
            if !children.is_null() {
                XFree(children.cast());
            }
            status != 0 && nchildren > 0
        }
    }

    pub fn move_resize_window(display: *mut c_void, win: u64, x: i32, y: i32, w: i32, h: i32) {
        if display.is_null() || win == 0 || w <= 0 || h <= 0 {
            return;
        }
        unsafe {
            XMoveResizeWindow(display, win as Window, x, y, w as u32, h as u32);
            XFlush(display);
        }
    }

    pub fn set_window_visible(display: *mut c_void, win: u64, visible: bool) {
        if display.is_null() || win == 0 {
            return;
        }
        unsafe {
            if visible {
                XMapWindow(display, win as Window);
                XRaiseWindow(display, win as Window);
            } else {
                XUnmapWindow(display, win as Window);
            }
            XSync(display, 0);
        }
    }

    /// Devolve explicitamente o foco de teclado X11 para uma janela (ex.: janela GTK4 pai),
    /// impedindo que o Chromium filho capture teclas digitadas na barra de endereço ou em diálogos.
    pub fn set_input_focus(display: *mut c_void, win: u64) {
        if display.is_null() || win == 0 {
            return;
        }
        unsafe {
            XSetInputFocus(display, win as Window, REVERT_TO_PARENT, CURRENT_TIME);
            XFlush(display);
        }
    }

    /// Inicializa suporte thread-safe do libX11 antes de GTK4 e CEF iniciarem.
    pub fn init_threads() {
        unsafe {
            XInitThreads();
        }
    }

    /// Conexão X11 dedicada à thread principal GTK4 (nunca compartilha o `XDisplay*` interno do CEF).
    pub fn klyro_display() -> *mut c_void {
        static DPY: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
        *DPY.get_or_init(|| unsafe { XOpenDisplay(std::ptr::null()) as usize }) as *mut c_void
    }

    /// Converte um keycode X11 em keysym usando o mapa XKB ativo.
    pub fn keycode_to_keysym(display: *mut c_void, keycode: i32, level: i32) -> u64 {
        if display.is_null() || keycode <= 0 || keycode > 255 {
            return 0;
        }
        unsafe { XkbKeycodeToKeysym(display, keycode as u8, 0, level) as u64 }
    }
}
