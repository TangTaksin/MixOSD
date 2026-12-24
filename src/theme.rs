use windows::core::w;
use windows::Win32::System::Registry::{
    RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_BINARY, RRF_RT_REG_DWORD,
};

#[derive(Clone, Copy, Debug)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Rgb {
    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    pub const fn argb(self, a: u8) -> u32 {
        ((a as u32) << 24) | ((self.r as u32) << 16) | ((self.g as u32) << 8) | (self.b as u32)
    }

    pub fn lighten(self, amount: f32) -> Self {
        let mix = |c: u8| -> u8 { (c as f32 + (255.0 - c as f32) * amount).clamp(0.0, 255.0) as u8 };
        Self::new(mix(self.r), mix(self.g), mix(self.b))
    }

    pub fn darken(self, amount: f32) -> Self {
        let mix = |c: u8| -> u8 { (c as f32 * (1.0 - amount)).clamp(0.0, 255.0) as u8 };
        Self::new(mix(self.r), mix(self.g), mix(self.b))
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Theme {
    pub accent: Rgb,
    pub accent_hover: Rgb,
    pub bg: u32,
    pub border: u32,
    pub text_primary: u32,
    pub text_secondary: u32,
    pub text_muted: u32,
    pub track_bg: u32,
    pub divider: u32,
    pub row_hover: u32,
    pub row_active: u32,
    pub panel_bg: u32,
    pub muted_bar: u32,
}

impl Theme {
    pub fn load() -> Self {
        let is_dark = read_system_uses_light_theme().map(|v| v == 0).unwrap_or(true);
        let accent = read_accent_color(is_dark).unwrap_or(Rgb::new(224, 140, 230));
        let accent_hover = if is_dark {
            accent.lighten(0.18)
        } else {
            accent.darken(0.12)
        };

        if is_dark {
            Self {
                accent,
                accent_hover,
                bg: argb(240, 34, 34, 34),
                border: argb(28, 255, 255, 255),
                text_primary: argb(255, 255, 255, 255),
                text_secondary: argb(225, 224, 224, 224),
                text_muted: argb(150, 170, 170, 170),
                track_bg: argb(115, 165, 165, 165),
                divider: argb(26, 255, 255, 255),
                row_hover: argb(18, 255, 255, 255),
                row_active: argb(24, 255, 255, 255),
                panel_bg: argb(95, 20, 20, 20),
                muted_bar: argb(180, 130, 130, 130),
            }
        } else {
            Self {
                accent,
                accent_hover,
                bg: argb(242, 245, 245, 245),
                border: argb(28, 0, 0, 0),
                text_primary: argb(255, 26, 26, 26),
                text_secondary: argb(225, 58, 58, 58),
                text_muted: argb(160, 110, 110, 110),
                track_bg: argb(95, 120, 120, 120),
                divider: argb(22, 0, 0, 0),
                row_hover: argb(14, 0, 0, 0),
                row_active: argb(20, 0, 0, 0),
                panel_bg: argb(18, 0, 0, 0),
                muted_bar: argb(160, 140, 140, 140),
            }
        }
    }
}

pub const fn argb(a: u8, r: u8, g: u8, b: u8) -> u32 {
    ((a as u32) << 24) | ((r as u32) << 16) | ((g as u32) << 8) | (b as u32)
}

fn read_system_uses_light_theme() -> Option<u32> {
    let mut val: u32 = 0;
    let mut size: u32 = std::mem::size_of::<u32>() as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("SystemUsesLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut val as *mut u32 as *mut _),
            Some(&mut size),
        )
    };
    if status.is_ok() {
        Some(val)
    } else {
        None
    }
}

fn read_accent_color(is_dark: bool) -> Option<Rgb> {
    // AccentPalette has 8 RGBA entries (32 bytes):
    // index 0=Light3, 1=Light2 (Win11 dark mode slider color), 2=Light1, 3=Base, 4=Dark1
    let mut palette = [0u8; 32];
    let mut size = palette.len() as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Accent"),
            w!("AccentPalette"),
            RRF_RT_REG_BINARY,
            None,
            Some(palette.as_mut_ptr() as *mut _),
            Some(&mut size),
        )
    };
    if status.is_ok() && size >= 20 {
        let idx = if is_dark { 1 } else { 4 };
        let offset = idx * 4;
        return Some(Rgb::new(palette[offset], palette[offset + 1], palette[offset + 2]));
    }

    // Fallback: DWM AccentColor (ABGR DWORD)
    let mut abgr: u32 = 0;
    let mut dword_size = std::mem::size_of::<u32>() as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("SOFTWARE\\Microsoft\\Windows\\DWM"),
            w!("AccentColor"),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut abgr as *mut u32 as *mut _),
            Some(&mut dword_size),
        )
    };
    if status.is_ok() {
        let r = (abgr & 0xFF) as u8;
        let g = ((abgr >> 8) & 0xFF) as u8;
        let b = ((abgr >> 16) & 0xFF) as u8;
        return Some(Rgb::new(r, g, b));
    }

    None
}
