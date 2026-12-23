use atelje_core::M3Scheme;
use gpui::{BoxShadow, Hsla, Rgba, point, px, rgba};

pub fn hex(v: u32) -> Rgba {
    rgba((v << 8) | 0xFF)
}

pub fn hex_alpha(v: u32, alpha: u8) -> Rgba {
    rgba((v << 8) | u32::from(alpha))
}

pub fn hsla(v: u32, alpha: f32) -> Hsla {
    let mut c: Hsla = hex(v).into();
    c.a = alpha;
    c
}

pub fn floating_shadow() -> Vec<BoxShadow> {
    vec![BoxShadow {
        color: hsla(0x090806, 0.48),
        offset: point(px(0.), px(10.)),
        blur_radius: px(28.),
        spread_radius: px(0.),
        inset: false,
    }]
}

pub fn dialog_shadow() -> Vec<BoxShadow> {
    vec![BoxShadow {
        color: hsla(0x080706, 0.58),
        offset: point(px(0.), px(18.)),
        blur_radius: px(46.),
        spread_radius: px(0.),
        inset: false,
    }]
}

#[derive(Debug, Clone, Copy)]
pub struct Theme {
    pub scheme: M3Scheme,
}

impl Theme {
    pub fn from_scheme(scheme: M3Scheme) -> Self {
        Self { scheme }
    }

    pub fn surface_dim(&self) -> Rgba {
        hex(self.scheme.surface_dim)
    }

    pub fn surface_low(&self) -> Rgba {
        hex(self.scheme.surface_low)
    }

    pub fn surface_container(&self) -> Rgba {
        hex(self.scheme.surface_container)
    }

    pub fn surface_high(&self) -> Rgba {
        hex(self.scheme.surface_high)
    }

    pub fn surface_highest(&self) -> Rgba {
        hex(self.scheme.surface_highest)
    }

    pub fn on_surface(&self) -> Rgba {
        hex(self.scheme.on_surface)
    }

    pub fn on_surface_variant(&self) -> Rgba {
        hex(self.scheme.on_surface_variant)
    }

    pub fn primary(&self) -> Rgba {
        hex(self.scheme.primary)
    }

    pub fn on_primary(&self) -> Rgba {
        hex(self.scheme.on_primary)
    }

    pub fn primary_container(&self) -> Rgba {
        hex(self.scheme.primary_container)
    }

    pub fn on_primary_container(&self) -> Rgba {
        hex(self.scheme.on_primary_container)
    }

    pub fn secondary_container(&self) -> Rgba {
        hex(self.scheme.secondary_container)
    }

    pub fn tertiary(&self) -> Rgba {
        hex(self.scheme.tertiary)
    }

    pub fn on_tertiary(&self) -> Rgba {
        hex(self.scheme.on_tertiary)
    }

    pub fn tertiary_container(&self) -> Rgba {
        hex(self.scheme.tertiary_container)
    }

    pub fn on_tertiary_container(&self) -> Rgba {
        hex(self.scheme.on_tertiary_container)
    }

    pub fn error(&self) -> Rgba {
        hex(self.scheme.error)
    }

    pub fn error_container(&self) -> Rgba {
        hex(self.scheme.error_container)
    }

    pub fn on_error_container(&self) -> Rgba {
        hex(self.scheme.on_error_container)
    }

    pub fn overlay_dark(&self) -> Rgba {
        hex_alpha(0x12110F, 0xDC)
    }
}
