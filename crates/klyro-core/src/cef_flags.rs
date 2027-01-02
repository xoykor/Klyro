use crate::config::{DEFAULT_DOH_TEMPLATES, KlyroConfig};
use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::Command;
use std::sync::OnceLock;

/// Extrai o fator de escala a partir da saída de `xrdb -query` (`Xft.dpi`).
fn parse_xft_dpi_scale(xrdb_output: &str) -> Option<f64> {
    for line in xrdb_output.lines() {
        let trimmed = line.trim();
        if let Some((key, val)) = trimmed.split_once(':')
            && key.trim().eq_ignore_ascii_case("xft.dpi")
            && let Ok(dpi) = val.trim().parse::<f64>()
            && dpi > 0.0
        {
            let scale = (dpi / 96.0).clamp(1.0, 2.5);
            return Some((scale * 100.0).round() / 100.0);
        }
    }
    None
}

fn format_scale_factor(scale: f64) -> String {
    let rounded = (scale * 100.0).round() / 100.0;
    if (rounded - rounded.round()).abs() < 0.005 {
        format!("{}", rounded.round() as i32)
    } else {
        let s = format!("{rounded:.2}");
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    }
}

/// Detecta o fator de escala do sistema (ex.: `Xft.dpi: 168` -> `1.75`).
pub fn detect_system_scale_factor() -> f64 {
    static CACHED: OnceLock<f64> = OnceLock::new();
    *CACHED.get_or_init(|| {
        if let Ok(raw) = std::env::var("KLYRO_SCALE")
            && let Ok(v) = raw.trim().parse::<f64>()
            && (0.5..=3.0).contains(&v)
        {
            return (v * 100.0).round() / 100.0;
        }

        if let Ok(out) = Command::new("xrdb").arg("-query").output()
            && out.status.success()
        {
            let stdout = String::from_utf8_lossy(&out.stdout);
            if let Some(scale) = parse_xft_dpi_scale(&stdout) {
                return scale;
            }
        }

        for var in ["GDK_SCALE", "QT_SCALE_FACTOR"] {
            if let Ok(raw) = std::env::var(var)
                && let Ok(v) = raw.trim().parse::<f64>()
                && (1.0..=3.0).contains(&v)
            {
                return (v * 100.0).round() / 100.0;
            }
        }

        1.0
    })
}

/// Gera as flags do Chromium/CEF otimizadas para:
/// - Compatibilidade 100% com a web moderna (Blink + V8 intactos)
/// - Baixo consumo de RAM e menos trabalho de CPU no modo *power saver*
/// - Aceleração de vídeo por hardware (VA-API em AMD RDNA2 / Navi 22 e GPUs Intel/AMD)
/// - Rede rápida (HTTP/3 QUIC) e remoção de serviços de telemetria/fundo
pub fn build_cef_switches(cfg: &KlyroConfig) -> Vec<(String, Option<String>)> {
    let scale_factor = format_scale_factor(detect_system_scale_factor());
    let mut switches = vec![
        // Embedding windowed via X11/XWayland garante zero-copy GPU (sem memcpy de frames na CPU).
        ("ozone-platform".into(), Some("x11".into())),
        // Acompanha o escalonamento real do sistema (ex.: Xft.dpi=168 -> 1.75x).
        ("force-device-scale-factor".into(), Some(scale_factor)),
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
        "HardwareMediaKeyHandling",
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
        // Sem `VaapiIgnoreDriverChecks`/`VaapiVideoDecodeLinuxGL` forçados:
        // sob XWayland + Mesa 26.3 / CEF 158, forçar esses flags derruba o processo GPU (`exit_code=512`).
        enabled_features.push("VaapiVideoDecoder");
        switches.push(("enable-accelerated-video-decode".into(), None));
    }

    if cfg.gpu_rasterization {
        switches.push(("enable-gpu-rasterization".into(), None));
    }

    if cfg.enable_quic {
        switches.push(("enable-quic".into(), None));
    }

    if cfg.secure_dns_enabled {
        enabled_features.push("AsyncDns");
        enabled_features.push("DnsOverHttps");
    }

    if cfg.force_dark_web {
        enabled_features.push("WebContentsForceDark");
        switches.push(("force-dark-mode".into(), None));
    }

    if cfg.low_ram_mode {
        // Mantém renderers isolados por aba/site (evita um único processo YouTube explodir
        // para ~4 GB e derrubar/travar o vídeo inteiro; ao hibernar, a RAM volta de verdade).
        switches.push(("disk-cache-size".into(), Some("268435456".into()))); // 256 MiB
        switches.push(("media-cache-size".into(), Some("33554432".into()))); // 32 MiB
        switches.push(("renderer-process-limit".into(), Some("6".into())));
    }

    switches.push(("disable-features".into(), Some(disabled_features.join(","))));
    if !enabled_features.is_empty() {
        switches.push(("enable-features".into(), Some(enabled_features.join(","))));
    }

    // Garante que o cache de bytecode V8 permaneça ativo entre aberturas (essencial no power saver).
    switches.push(("v8-cache-options".into(), Some("code".into())));

    switches
}

/// Pré-configura `async_dns` e `dns_over_https` (Cloudflare `1.1.1.1` primário + Google `8.8.8.8` fallback)
/// no arquivo `Local State` do CEF antes de inicializar o `NetworkService`.
pub fn sync_cef_local_state_dns(cef_cache_dir: &Path, secure_dns_enabled: bool) {
    if fs::create_dir_all(cef_cache_dir).is_err() {
        return;
    }
    let local_state_path = cef_cache_dir.join("Local State");
    let mut root: serde_json::Value = fs::read_to_string(&local_state_path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .filter(|v: &serde_json::Value| v.is_object())
        .unwrap_or_else(|| serde_json::json!({}));

    let Some(obj) = root.as_object_mut() else {
        return;
    };

    obj.insert(
        "async_dns".to_string(),
        serde_json::json!({ "enabled": true }),
    );
    if secure_dns_enabled {
        obj.insert(
            "dns_over_https".to_string(),
            serde_json::json!({
                "mode": "secure",
                "templates": DEFAULT_DOH_TEMPLATES,
            }),
        );
    } else {
        obj.insert(
            "dns_over_https".to_string(),
            serde_json::json!({
                "mode": "off",
                "templates": "",
            }),
        );
    }

    let Ok(serialized) = serde_json::to_vec(&root) else {
        return;
    };
    if let Ok(mut tmp) = tempfile::Builder::new()
        .prefix(".LocalState.")
        .suffix(".tmp")
        .tempfile_in(cef_cache_dir)
    {
        if tmp.write_all(&serialized).is_ok() && tmp.as_file().sync_all().is_ok() {
            let _ = tmp.persist(&local_state_path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_xft_dpi_scale() {
        assert_eq!(parse_xft_dpi_scale("Xft.dpi:\t168\n"), Some(1.75));
        assert_eq!(parse_xft_dpi_scale("xft.dpi: 144\n"), Some(1.5));
        assert_eq!(parse_xft_dpi_scale("Xft.dpi: 96\n"), Some(1.0));
        assert_eq!(parse_xft_dpi_scale("Xft.antialias: 1\n"), None);
    }

    #[test]
    fn formats_scale_factor_cleanly() {
        assert_eq!(format_scale_factor(1.75), "1.75");
        assert_eq!(format_scale_factor(1.5), "1.5");
        assert_eq!(format_scale_factor(1.0), "1");
        assert_eq!(format_scale_factor(2.0), "2");
    }

    #[test]
    fn syncs_cloudflare_primary_and_google_fallback_dns_into_local_state() {
        let dir = std::env::temp_dir().join("klyro_dns_local_state_test");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("Local State"), r#"{"os_crypt":{"prev":true}}"#).unwrap();

        sync_cef_local_state_dns(&dir, true);
        let parsed: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(dir.join("Local State")).unwrap()).unwrap();
        assert_eq!(parsed["os_crypt"]["prev"], true);
        assert_eq!(parsed["async_dns"]["enabled"], true);
        assert_eq!(parsed["dns_over_https"]["mode"], "secure");
        assert_eq!(
            parsed["dns_over_https"]["templates"],
            "https://1.1.1.1/dns-query{?dns} https://8.8.8.8/dns-query{?dns}"
        );

        sync_cef_local_state_dns(&dir, false);
        let parsed_off: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(dir.join("Local State")).unwrap()).unwrap();
        assert_eq!(parsed_off["dns_over_https"]["mode"], "off");
        let _ = fs::remove_dir_all(&dir);
    }
}
