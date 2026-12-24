use gtk::prelude::*;
use gtk::{gdk, glib};
use klyro_core::{KlyroTheme, ThemeBgLayer};
use std::cell::Cell;
use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

const MAX_FRAMES: usize = 120;
const MAX_CANVAS_PIXELS: u64 = 1_500_000;
const MAX_PNG_FILE_BYTES: u64 = 16 * 1024 * 1024;

struct DecodedFrame {
    texture: gdk::MemoryTexture,
    delay: Duration,
}

struct DecodedLayer {
    frames: Vec<DecodedFrame>,
    position: String,
    is_animated: bool,
}

/// Verifica rapidamente se um arquivo PNG contém chunk `acTL` (APNG animado) via leitura streaming.
pub fn is_apng(path: &Path) -> bool {
    let Ok(mut file) = File::open(path) else {
        return false;
    };
    let Ok(meta) = file.metadata() else {
        return false;
    };
    if !meta.is_file() || meta.len() < 8 || meta.len() > MAX_PNG_FILE_BYTES {
        return false;
    }
    let mut sig = [0u8; 8];
    if file.read_exact(&mut sig).is_err() || &sig != b"\x89PNG\r\n\x1a\n" {
        return false;
    }
    for _ in 0..256 {
        let mut hdr = [0u8; 8];
        if file.read_exact(&mut hdr).is_err() {
            break;
        }
        let len = u32::from_be_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]) as i64;
        let ctype = &hdr[4..8];
        if ctype == b"acTL" {
            return true;
        }
        if ctype == b"IEND" || ctype == b"IDAT" {
            // Na spec APNG, `acTL` sempre aparece antes do primeiro `IDAT`.
            break;
        }
        let Some(skip) = len.checked_add(4) else {
            break;
        };
        if file.seek(SeekFrom::Current(skip)).is_err() {
            break;
        }
    }
    false
}

/// Indica se o tema possui ao menos uma camada APNG animada.
pub fn theme_has_animation(theme: &KlyroTheme) -> bool {
    theme.bg_layers.iter().any(|l| is_apng(&l.path))
}

fn decode_png_layer(layer: &ThemeBgLayer) -> Option<DecodedLayer> {
    let file = File::open(&layer.path).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() > MAX_PNG_FILE_BYTES {
        return None;
    }
    let mut decoder = png::Decoder::new(BufReader::new(file));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().ok()?;
    let info = reader.info();
    let canvas_w = info.width;
    let canvas_h = info.height;
    if canvas_w == 0 || canvas_h == 0 || (canvas_w as u64) * (canvas_h as u64) > MAX_CANVAS_PIXELS {
        return None;
    }
    let ac_frames = info
        .animation_control()
        .map(|ac| ac.num_frames as usize)
        .unwrap_or(1)
        .min(MAX_FRAMES);

    let cw = canvas_w as usize;
    let ch = canvas_h as usize;
    let mut canvas = vec![0u8; cw * ch * 4];
    let mut prev_canvas = canvas.clone();
    let mut buf = vec![0u8; reader.output_buffer_size()];
    let mut frames = Vec::with_capacity(ac_frames);

    for _ in 0..ac_frames {
        let Ok(out_info) = reader.next_frame(&mut buf) else {
            break;
        };
        let frame_ctrl = reader.info().frame_control().cloned();
        let (fx, fy, fw, fh, delay, dispose_op, blend_op) = match frame_ctrl {
            Some(fc) => {
                let den = if fc.delay_den == 0 { 100 } else { fc.delay_den };
                let ms = ((fc.delay_num as u64) * 1000 / (den as u64)).clamp(50, 5000);
                (
                    fc.x_offset as usize,
                    fc.y_offset as usize,
                    fc.width as usize,
                    fc.height as usize,
                    Duration::from_millis(ms),
                    fc.dispose_op,
                    fc.blend_op,
                )
            }
            None => (
                0,
                0,
                out_info.width as usize,
                out_info.height as usize,
                Duration::from_millis(100),
                png::DisposeOp::None,
                png::BlendOp::Source,
            ),
        };

        if matches!(dispose_op, png::DisposeOp::Previous) {
            prev_canvas.copy_from_slice(&canvas);
        }

        let bpp = match out_info.color_type {
            png::ColorType::Rgba => 4,
            png::ColorType::Rgb => 3,
            png::ColorType::GrayscaleAlpha => 2,
            png::ColorType::Grayscale => 1,
            png::ColorType::Indexed => 4,
        };
        let src = &buf[..out_info.buffer_size()];
        let draw_w = fw.min(cw.saturating_sub(fx));
        let draw_h = fh.min(ch.saturating_sub(fy));

        for row in 0..draw_h {
            for col in 0..draw_w {
                let s_idx = (row * fw + col) * bpp;
                if s_idx + bpp > src.len() {
                    continue;
                }
                let (sr, sg, sb, sa) = match bpp {
                    4 => (src[s_idx], src[s_idx + 1], src[s_idx + 2], src[s_idx + 3]),
                    3 => (src[s_idx], src[s_idx + 1], src[s_idx + 2], 255),
                    2 => (src[s_idx], src[s_idx], src[s_idx], src[s_idx + 1]),
                    _ => (src[s_idx], src[s_idx], src[s_idx], 255),
                };
                let d_idx = ((fy + row) * cw + (fx + col)) * 4;
                if matches!(blend_op, png::BlendOp::Source) || sa == 255 {
                    canvas[d_idx] = sr;
                    canvas[d_idx + 1] = sg;
                    canvas[d_idx + 2] = sb;
                    canvas[d_idx + 3] = sa;
                } else if sa > 0 {
                    let a_s = sa as f32 / 255.0;
                    let a_d = canvas[d_idx + 3] as f32 / 255.0;
                    let a_out = a_s + a_d * (1.0 - a_s);
                    if a_out > 0.0 {
                        canvas[d_idx] = ((sr as f32 * a_s + canvas[d_idx] as f32 * a_d * (1.0 - a_s)) / a_out).round() as u8;
                        canvas[d_idx + 1] = ((sg as f32 * a_s + canvas[d_idx + 1] as f32 * a_d * (1.0 - a_s)) / a_out).round() as u8;
                        canvas[d_idx + 2] = ((sb as f32 * a_s + canvas[d_idx + 2] as f32 * a_d * (1.0 - a_s)) / a_out).round() as u8;
                        canvas[d_idx + 3] = (a_out * 255.0).round() as u8;
                    }
                }
            }
        }

        let gbytes = glib::Bytes::from(&canvas);
        let tex = gdk::MemoryTexture::new(
            canvas_w as i32,
            canvas_h as i32,
            gdk::MemoryFormat::R8g8b8a8,
            &gbytes,
            cw * 4,
        );
        frames.push(DecodedFrame { texture: tex, delay });

        match dispose_op {
            png::DisposeOp::None => {}
            png::DisposeOp::Background => {
                for row in 0..draw_h {
                    let start = ((fy + row) * cw + fx) * 4;
                    let end = start + draw_w * 4;
                    canvas[start..end].fill(0);
                }
            }
            png::DisposeOp::Previous => {
                canvas.copy_from_slice(&prev_canvas);
            }
        }
    }

    if frames.is_empty() {
        return None;
    }
    let is_animated = frames.len() > 1;
    Some(DecodedLayer {
        frames,
        position: layer.position.clone(),
        is_animated,
    })
}

fn alignment_for_position(pos: &str) -> (gtk::Align, gtk::Align) {
    let lower = pos.to_ascii_lowercase();
    let h = if lower.contains("left") {
        gtk::Align::Start
    } else if lower.contains("center") && !lower.contains("right") {
        gtk::Align::Center
    } else {
        gtk::Align::End
    };
    let v = if lower.contains("bottom") {
        gtk::Align::End
    } else {
        gtk::Align::Start
    };
    (h, v)
}

fn schedule_next_frame(
    picture: gtk::Picture,
    frames: Rc<Vec<DecodedFrame>>,
    idx: usize,
    anim_gen: Rc<Cell<u64>>,
    my_gen: u64,
    shutting_down: Rc<Cell<bool>>,
) {
    let delay = frames[idx].delay;
    glib::timeout_add_local_once(delay, move || {
        if anim_gen.get() != my_gen || shutting_down.get() {
            return;
        }
        let next = (idx + 1) % frames.len();
        picture.set_paintable(Some(&frames[next].texture));
        schedule_next_frame(picture, frames, next, anim_gen, my_gen, shutting_down);
    });
}

/// Reconstrói as camadas animadas (APNG) dentro de `bg_overlay`.
/// Retorna `true` se as camadas foram renderizadas nativamente (dispensando `background-image` CSS).
pub fn apply_animated_layers(
    bg_overlay: &gtk::Overlay,
    theme: Option<&KlyroTheme>,
    anim_gen: &Rc<Cell<u64>>,
    shutting_down: &Rc<Cell<bool>>,
) -> bool {
    let my_gen = anim_gen.get().wrapping_add(1);
    anim_gen.set(my_gen);

    while let Some(child) = bg_overlay.first_child() {
        if bg_overlay.child().as_ref() == Some(&child) {
            bg_overlay.set_child(gtk::Widget::NONE);
        } else {
            bg_overlay.remove_overlay(&child);
        }
    }

    let Some(t) = theme else { return false };
    if t.bg_layers.is_empty() || !theme_has_animation(t) {
        return false;
    }

    // Firefox desenha `additional_backgrounds[0]` por cima de `[1]`, `[1]` sobre `[2]`.
    // No GTK Overlay, `set_child` fica atrás e cada `add_overlay` desenha por cima -> iterar reverso.
    let mut decoded = Vec::new();
    for layer in t.bg_layers.iter().rev() {
        if let Some(d) = decode_png_layer(layer) {
            decoded.push(d);
        }
    }
    if decoded.is_empty() {
        return false;
    }

    for (i, layer) in decoded.into_iter().enumerate() {
        let (halign, valign) = alignment_for_position(&layer.position);
        let pic = gtk::Picture::new();
        pic.set_can_shrink(false);
        pic.set_content_fit(gtk::ContentFit::Contain);
        pic.set_can_target(false);
        pic.set_halign(halign);
        pic.set_valign(valign);
        pic.set_paintable(Some(&layer.frames[0].texture));

        if i == 0 {
            bg_overlay.set_child(Some(&pic));
        } else {
            bg_overlay.add_overlay(&pic);
            bg_overlay.set_measure_overlay(&pic, false);
        }

        if layer.is_animated {
            let frames = Rc::new(layer.frames);
            schedule_next_frame(
                pic,
                frames,
                0,
                anim_gen.clone(),
                my_gen,
                shutting_down.clone(),
            );
        }
    }

    true
}
