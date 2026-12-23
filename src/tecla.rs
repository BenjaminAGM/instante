//! La tecla o combinación para guardar, por ejemplo `F8` o `Alt+F10`.

use windows::Win32::UI::Input::KeyboardAndMouse::*;

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Tecla {
    pub alt: bool,
    pub ctrl: bool,
    pub mayus: bool,
    pub vk: u16,
}

const NOMBRES: [(&str, VIRTUAL_KEY); 6] = [
    ("Insert", VK_INSERT),
    ("Inicio", VK_HOME),
    ("Fin", VK_END),
    ("RePág", VK_PRIOR),
    ("AvPág", VK_NEXT),
    ("Pausa", VK_PAUSE),
];

fn nombre(vk: u16) -> Option<String> {
    if let Some((n, _)) = NOMBRES.iter().find(|(_, v)| v.0 == vk) {
        return Some((*n).into());
    }
    match vk {
        0x70..=0x87 => Some(format!("F{}", vk - 0x6F)),
        0x30..=0x39 | 0x41..=0x5A => Some((vk as u8 as char).to_string()),
        0x60..=0x69 => Some(format!("Num{}", vk - 0x60)),
        _ => None,
    }
}

impl Tecla {
    pub fn f(n: u16) -> Tecla {
        Tecla { alt: false, ctrl: false, mayus: false, vk: 0x6F + n }
    }

    /// Por qué no vale, si no vale.
    pub fn problema(&self) -> Option<&'static str> {
        let sola = !self.alt && !self.ctrl;
        match self.vk {
            v if nombre(v).is_none() => Some("Esa tecla no sirve: prueba otra"),
            0x7B if sola && !self.mayus => Some("F12 sola la reserva Windows"),
            0x73 if self.alt => Some("Alt+F4 cierra los juegos"),
            0x30..=0x5A | 0x60..=0x69 if sola => Some("Una letra o número necesita Ctrl o Alt"),
            _ => None,
        }
    }

    pub fn leer(s: &str) -> Option<Tecla> {
        let mut t = Tecla { alt: false, ctrl: false, mayus: false, vk: 0 };
        for p in s.split('+').map(str::trim) {
            match p.to_lowercase().as_str() {
                "alt" => t.alt = true,
                "ctrl" => t.ctrl = true,
                "mayús" | "mayus" | "shift" => t.mayus = true,
                // La versión 0.1.0 guardaba solo el número de la tecla F.
                n if s.len() <= 2 && n.parse::<u16>().is_ok_and(|n| (1..=11).contains(&n)) => {
                    t.vk = 0x6F + n.parse::<u16>().ok()?
                }
                n => t.vk = (1..=0xFE).find(|&v| nombre(v).is_some_and(|x| x.to_lowercase() == n))?,
            }
        }
        t.problema().is_none().then_some(t)
    }

    pub fn modificadores(&self) -> HOT_KEY_MODIFIERS {
        let mut m = MOD_NOREPEAT;
        for (activo, v) in [(self.alt, MOD_ALT), (self.ctrl, MOD_CONTROL), (self.mayus, MOD_SHIFT)] {
            if activo {
                m |= v;
            }
        }
        m
    }
}

impl std::fmt::Display for Tecla {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        for (activo, n) in [(self.ctrl, "Ctrl+"), (self.alt, "Alt+"), (self.mayus, "Mayús+")] {
            if activo {
                f.write_str(n)?;
            }
        }
        f.write_str(&nombre(self.vk).unwrap_or_default())
    }
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn lee_y_escribe() {
        assert_eq!(Tecla::leer("8"), Some(Tecla::f(8)));
        assert_eq!(Tecla::leer("f8"), Some(Tecla::f(8)));
        for s in ["Alt+F10", "Ctrl+Mayús+K", "Num5", "Ctrl+Num5", "RePág"] {
            let t = Tecla::leer(s);
            assert_eq!(t.is_some(), s != "Num5", "{s}");
            if let Some(t) = t {
                assert_eq!(t.to_string(), s);
            }
        }
        assert_eq!(Tecla::leer("K"), None);
        assert_eq!(Tecla::leer("F12"), None);
        assert_eq!(Tecla::leer("Alt+F4"), None);
    }
}
