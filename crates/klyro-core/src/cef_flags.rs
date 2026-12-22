use crate::config::KlyroConfig;

/// Gera as flags do Chromium/CEF otimizadas para:
/// - Compatibilidade 100% com a web moderna (Blink + V8 intactos)
/// - Baixo consumo de RAM e menos trabalho de CPU no modo *power saver*
/// - Aceleração de vídeo por hardware (VA-API em AMD RDNA2 / Navi 22 e GPUs Intel/AMD)
/// - Rede rápida (HTTP/3 QUIC) e remoção de serviços de telemetria/fundo
pub fn build_cef_switches(cfg: &KlyroConfig) -> Vec<(String, Option<String>)> {
    let mut switches = vec![
        // Embedding windowed via X11/XWayland garante zero-copy GPU (sem memcpy de frames na CPU).
        ("ozone-platform".into(), Some("x11".into())),
        // Evita zoom 1.5x/recorte sob KDE XWayland com Xft.dpi=144 quando a janela GTK4 está em scale_factor=1.
        ("force-device-scale-factor".into(), Some("1".into())),
        ("disable-background-networking".into(), None),
        ("disable-component-update".into(), None),
        ("disable-default-apps".into(), None),
        ("disable-domain-reliability".into(), None),
        ("disable-client-side-phishing-detection".into(), None),
        ("disable-sync".into(), None),
        ("disable-breakpad".into(), None),
        ("disable-crash-reporter".into(), None),
        ("no-pings".into(), None),
        ("no-default-browser-check".into(), None),
        ("metrics-recording-only".into(), None),
        // Novas abas/sessões restauradas (ex.: YouTube) abrem pausadas até você interagir com a página.
        (
            "autoplay-policy".into(),
            Some("document-user-activation-required".into()),
        ),
    ];

    let mut disabled_features = vec![
        "Translate",
        "OptimizationHints",
        "MediaRouter",
        "CalculateNativeWinOcclusion",
        "InterestFeedContentSuggestions",
        "AutofillServerCommunication",
        "FedCm",
        "MediaEngagementBypassAutoplayPolicies",
        "SubresourceFilter",
    ];

    // Recursos de vídeo e aceleração GPU.
    let mut enabled_features = Vec::new();
    if cfg.low_ram_mode {
        // Evita reter páginas antigas (DOM + V8 + imagens) e renderers ociosos na RAM.
        disabled_features.push("BackForwardCache");
        disabled_features.push("SpareRendererForSitePerProcess");
    } else {
        enabled_features.push("BackForwardCache");
    }

    if cfg.hardware_video_decode {
        enabled_features.push("VaapiVideoDecodeLinuxGL");
        enabled_features.push("VaapiVideoDecoder");
        enabled_features.push("VaapiIgnoreDriverChecks");
        enabled_features.push("AcceleratedVideoDecodeLinuxGL");
        switches.push(("enable-accelerated-video-decode".into(), None));
    }

    if cfg.gpu_rasterization {
        switches.push(("enable-gpu-rasterization".into(), None));
        switches.push(("enable-zero-copy".into(), None));
        switches.push(("ignore-gpu-blocklist".into(), None));
    }

    if cfg.enable_quic {
        switches.push(("enable-quic".into(), None));
    }

    if cfg.force_dark_web {
        enabled_features.push("WebContentsForceDark");
        switches.push(("force-dark-mode".into(), None));
    }

    if cfg.low_ram_mode {
        // Compartilha renderer entre abas do mesmo site (ex.: várias abas do YouTube),
        // limita renderers simultâneos e reduz caches em memória sem desligar JIT/GPU.
        switches.push(("process-per-site".into(), None));
        switches.push(("disk-cache-size".into(), Some("268435456".into()))); // 256 MiB
        switches.push(("media-cache-size".into(), Some("33554432".into()))); // 32 MiB
        switches.push(("renderer-process-limit".into(), Some("3".into())));
    }

    switches.push(("disable-features".into(), Some(disabled_features.join(","))));
    if !enabled_features.is_empty() {
        switches.push(("enable-features".into(), Some(enabled_features.join(","))));
    }

    // Garante que o cache de bytecode V8 permaneça ativo entre aberturas (essencial no power saver).
    switches.push(("v8-cache-options".into(), Some("code".into())));

    switches
}
