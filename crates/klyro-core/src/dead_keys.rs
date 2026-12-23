//! Composição leve de teclas mortas (dead keys) para acentuação PT-BR/ocidental
//! quando o CEF em X11/XWayland é compilado sem `GtkIMContext` (`use_gtk=false`).

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeadKey {
    Acute,
    Grave,
    Circumflex,
    Tilde,
    Diaeresis,
    Cedilla,
}

impl DeadKey {
    /// Reconhece keysyms X11 de teclas mortas comuns em teclados ABNT2/US-Intl.
    pub fn from_x11_keysym(keysym: u64) -> Option<Self> {
        match keysym {
            0xfe50 => Some(Self::Grave),
            0xfe51 => Some(Self::Acute),
            0xfe52 => Some(Self::Circumflex),
            0xfe53 => Some(Self::Tilde),
            0xfe57 => Some(Self::Diaeresis),
            0xfe5b => Some(Self::Cedilla),
            _ => None,
        }
    }

    /// Reconhece caracteres combinantes Unicode enviados pelo Chromium para teclas mortas.
    pub fn from_combining_char(code_unit: u16) -> Option<Self> {
        match code_unit {
            0x0300 => Some(Self::Grave),
            0x0301 => Some(Self::Acute),
            0x0302 => Some(Self::Circumflex),
            0x0303 => Some(Self::Tilde),
            0x0308 => Some(Self::Diaeresis),
            0x0327 => Some(Self::Cedilla),
            _ => None,
        }
    }

    /// Caractere isolado correspondente à tecla morta (usado com espaço ou repetição).
    pub fn standalone(self) -> char {
        match self {
            Self::Acute => '´',
            Self::Grave => '`',
            Self::Circumflex => '^',
            Self::Tilde => '~',
            Self::Diaeresis => '¨',
            Self::Cedilla => '¸',
        }
    }
}

/// Combina uma tecla morta com o caractere base, seguindo as regras de `pt_BR.UTF-8/Compose`.
pub fn compose_dead_key(dead: DeadKey, base: char) -> Option<char> {
    if base == ' ' {
        return Some(dead.standalone());
    }
    match (dead, base) {
        (DeadKey::Acute, 'a') => Some('á'),
        (DeadKey::Acute, 'e') => Some('é'),
        (DeadKey::Acute, 'i') => Some('í'),
        (DeadKey::Acute, 'o') => Some('ó'),
        (DeadKey::Acute, 'u') => Some('ú'),
        (DeadKey::Acute, 'y') => Some('ý'),
        (DeadKey::Acute, 'c') => Some('ç'),
        (DeadKey::Acute, 'A') => Some('Á'),
        (DeadKey::Acute, 'E') => Some('É'),
        (DeadKey::Acute, 'I') => Some('Í'),
        (DeadKey::Acute, 'O') => Some('Ó'),
        (DeadKey::Acute, 'U') => Some('Ú'),
        (DeadKey::Acute, 'Y') => Some('Ý'),
        (DeadKey::Acute, 'C') => Some('Ç'),

        (DeadKey::Grave, 'a') => Some('à'),
        (DeadKey::Grave, 'e') => Some('è'),
        (DeadKey::Grave, 'i') => Some('ì'),
        (DeadKey::Grave, 'o') => Some('ò'),
        (DeadKey::Grave, 'u') => Some('ù'),
        (DeadKey::Grave, 'A') => Some('À'),
        (DeadKey::Grave, 'E') => Some('È'),
        (DeadKey::Grave, 'I') => Some('Ì'),
        (DeadKey::Grave, 'O') => Some('Ò'),
        (DeadKey::Grave, 'U') => Some('Ù'),

        (DeadKey::Circumflex, 'a') => Some('â'),
        (DeadKey::Circumflex, 'e') => Some('ê'),
        (DeadKey::Circumflex, 'i') => Some('î'),
        (DeadKey::Circumflex, 'o') => Some('ô'),
        (DeadKey::Circumflex, 'u') => Some('û'),
        (DeadKey::Circumflex, 'A') => Some('Â'),
        (DeadKey::Circumflex, 'E') => Some('Ê'),
        (DeadKey::Circumflex, 'I') => Some('Î'),
        (DeadKey::Circumflex, 'O') => Some('Ô'),
        (DeadKey::Circumflex, 'U') => Some('Û'),

        (DeadKey::Tilde, 'a') => Some('ã'),
        (DeadKey::Tilde, 'o') => Some('õ'),
        (DeadKey::Tilde, 'n') => Some('ñ'),
        (DeadKey::Tilde, 'A') => Some('Ã'),
        (DeadKey::Tilde, 'O') => Some('Õ'),
        (DeadKey::Tilde, 'N') => Some('Ñ'),

        (DeadKey::Diaeresis, 'a') => Some('ä'),
        (DeadKey::Diaeresis, 'e') => Some('ë'),
        (DeadKey::Diaeresis, 'i') => Some('ï'),
        (DeadKey::Diaeresis, 'o') => Some('ö'),
        (DeadKey::Diaeresis, 'u') => Some('ü'),
        (DeadKey::Diaeresis, 'y') => Some('ÿ'),
        (DeadKey::Diaeresis, 'A') => Some('Ä'),
        (DeadKey::Diaeresis, 'E') => Some('Ë'),
        (DeadKey::Diaeresis, 'I') => Some('Ï'),
        (DeadKey::Diaeresis, 'O') => Some('Ö'),
        (DeadKey::Diaeresis, 'U') => Some('Ü'),
        (DeadKey::Diaeresis, 'Y') => Some('Ÿ'),

        (DeadKey::Cedilla, 'c') => Some('ç'),
        (DeadKey::Cedilla, 'C') => Some('Ç'),

        _ => None,
    }
}

/// Indica se o keysym X11 é uma tecla modificadora pura (não deve cancelar uma tecla morta pendente).
pub fn is_x11_modifier_keysym(keysym: u64) -> bool {
    matches!(
        keysym,
        0xffe1..=0xffee // Shift, Control, CapsLock, ShiftLock, Meta, Alt, Super, Hyper
            | 0xfe03    // ISO_Level3_Shift (AltGr)
            | 0xff7e    // Mode_switch
    )
}

/// Indica se o virtual key code do Windows/Chromium é uma tecla modificadora pura.
pub fn is_windows_modifier_vk(vk: i32) -> bool {
    matches!(vk, 0x10 | 0x11 | 0x12 | 0x14 | 0x5B | 0x5C | 0xA0..=0xA5)
}

/// Converte keysyms X11 imprimíveis (Latin-1 ou Unicode) para `char`.
pub fn x11_keysym_to_char(keysym: u64) -> Option<char> {
    if (0x0020..=0x007e).contains(&keysym) || (0x00a0..=0x00ff).contains(&keysym) {
        char::from_u32(keysym as u32)
    } else if (0x0100_0000..=0x0110_ffff).contains(&keysym) {
        char::from_u32((keysym - 0x0100_0000) as u32)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn composes_pt_br_accents() {
        assert_eq!(compose_dead_key(DeadKey::Acute, 'a'), Some('á'));
        assert_eq!(compose_dead_key(DeadKey::Acute, 'e'), Some('é'));
        assert_eq!(compose_dead_key(DeadKey::Acute, 'i'), Some('í'));
        assert_eq!(compose_dead_key(DeadKey::Acute, 'o'), Some('ó'));
        assert_eq!(compose_dead_key(DeadKey::Acute, 'u'), Some('ú'));
        assert_eq!(compose_dead_key(DeadKey::Acute, 'c'), Some('ç'));
        assert_eq!(compose_dead_key(DeadKey::Acute, 'A'), Some('Á'));
        assert_eq!(compose_dead_key(DeadKey::Grave, 'a'), Some('à'));
        assert_eq!(compose_dead_key(DeadKey::Circumflex, 'a'), Some('â'));
        assert_eq!(compose_dead_key(DeadKey::Circumflex, 'e'), Some('ê'));
        assert_eq!(compose_dead_key(DeadKey::Circumflex, 'E'), Some('Ê'));
        assert_eq!(compose_dead_key(DeadKey::Circumflex, 'o'), Some('ô'));
        assert_eq!(compose_dead_key(DeadKey::Tilde, 'a'), Some('ã'));
        assert_eq!(compose_dead_key(DeadKey::Tilde, 'A'), Some('Ã'));
        assert_eq!(compose_dead_key(DeadKey::Tilde, 'o'), Some('õ'));
        assert_eq!(compose_dead_key(DeadKey::Cedilla, 'c'), Some('ç'));
        assert_eq!(compose_dead_key(DeadKey::Acute, ' '), Some('´'));
        assert_eq!(compose_dead_key(DeadKey::Acute, 'z'), None);
        assert_eq!(compose_dead_key(DeadKey::Tilde, 'e'), None);
    }

    #[test]
    fn maps_x11_keysyms() {
        assert_eq!(DeadKey::from_x11_keysym(0xfe51), Some(DeadKey::Acute));
        assert_eq!(DeadKey::from_x11_keysym(0xfe53), Some(DeadKey::Tilde));
        assert_eq!(DeadKey::from_x11_keysym(0x0061), None);
        assert!(is_x11_modifier_keysym(0xffe1));
        assert!(!is_x11_modifier_keysym(0x0061));
        assert_eq!(x11_keysym_to_char(0x0061), Some('a'));
        assert_eq!(x11_keysym_to_char(0x00e7), Some('ç'));
        assert_eq!(DeadKey::from_combining_char(0x0301), Some(DeadKey::Acute));
        assert_eq!(DeadKey::from_combining_char(0x0303), Some(DeadKey::Tilde));
        assert_eq!(DeadKey::from_combining_char(b'a' as u16), None);
        assert!(is_windows_modifier_vk(0x10));
        assert!(is_windows_modifier_vk(0xA0));
        assert!(!is_windows_modifier_vk(0xE5));
    }
}
