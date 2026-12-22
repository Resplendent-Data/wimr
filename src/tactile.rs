//! Native equivalents of the Resplendent workspace's tactile colors and lighting.
use rune::{Color, Curve, Easing, El, Pixels, Shadow, TextStyle, col, el, row, text};

use crate::state::Metric;

pub fn rgb(value: u32) -> Color {
    Color::srgb(value)
}

pub fn inset(y: f32, blur: f32, color: Color) -> Shadow {
    Shadow {
        y,
        blur,
        color,
        inset: true,
        ..Shadow::default()
    }
}

// An immutable tile shared by the case, bezels and key faces. No per-frame noise.
thread_local! {
    static GRAIN: Pixels = {
        let mut seed = 0x77696d72_u32;
        let mut bytes = Vec::with_capacity(180 * 180 * 4);
        for _ in 0..180 * 180 {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            let alpha = ((seed & 31) as u8).saturating_sub(18);
            bytes.extend([255, 255, 255, alpha]);
        }
        let tile = Pixels::new();
        tile.set(180, 180, bytes);
        tile
    };
}

#[derive(Clone, Copy)]
pub struct Skin {
    pub dark: bool,
    pub frame: Color,
    pub surface: Color,
    pub edge: Color,
    pub ink: Color,
    pub dim: Color,
    pub hint: Color,
    pub primary: Color,
    pub accent: Color,
    pub gold: Color,
    pub hover: Color,
    pub track: Color,
    pub face: Color,
    pub lip: Color,
    pub shade: Color,
}

impl Skin {
    pub fn new(dark: bool) -> Self {
        let pair = |light, night| rgb(if dark { night } else { light });
        Self {
            dark,
            frame: pair(0xf3f3f9, 0x17172f),
            surface: pair(0xffffff, 0x17172f),
            edge: pair(0xdadae6, 0x282844),
            ink: pair(0x15152c, 0xf2f2fb),
            dim: pair(0x555575, 0xbdbdd9),
            hint: pair(0x6b6b8d, 0xa3a3c5),
            primary: pair(0x7a4cf2, 0x8a5cf5),
            accent: pair(0x6539d8, 0xbb98ff),
            gold: pair(0x986000, 0xfac951),
            hover: pair(0xf3effe, 0x272344),
            track: pair(0xececf6, 0x0e0e23),
            face: pair(0xffffff, 0x25253f),
            lip: Color::WHITE.alpha(if dark { 0.05 } else { 0.75 }),
            shade: pair(0x15152c, 0x000000),
        }
    }

    pub fn series(self, metric: Metric) -> Color {
        match metric {
            Metric::Memory => self.primary,
            Metric::Cpu => rgb(if self.dark { 0xff9150 } else { 0xf2711c }),
            Metric::Gpu => rgb(if self.dark { 0x2ed3c0 } else { 0x0e9f8e }),
            Metric::Power => self.gold,
        }
    }

    pub fn shadow(self, alpha: f32) -> Color {
        self.shade
            .alpha(if self.dark { 1.8 * alpha } else { alpha })
    }

    pub fn grain(self, e: El) -> El {
        let tint = if self.dark {
            Color::WHITE
        } else {
            Color::BLACK.alpha(0.68)
        };
        GRAIN.with(|tile| e.pixels_tile(tile, [180., 180.]).pixels_tint(tint))
    }

    pub fn engraved(self, e: El) -> El {
        if self.dark {
            e.text_shadow(0., -1., 0., Color::BLACK.alpha(0.6))
        } else {
            e.text_shadow(0., 1., 0., Color::WHITE.alpha(0.85))
        }
    }

    pub fn legend(self, label: &str) -> El {
        self.engraved(
            text(label.to_uppercase())
                .font(TextStyle::new(10., 700.).tracking(0.9))
                .color(self.dim),
        )
    }

    pub fn island(self) -> El {
        col()
            .radius(14.)
            .fill(self.surface)
            .border(1., self.edge)
            .box_shadow(inset(1., 0., self.lip))
            .shadow(2., 6., self.shade.alpha(if self.dark { 0.4 } else { 0.1 }))
    }

    pub fn well(self, e: El, radius: f32) -> El {
        e.radius(radius)
            .fill(self.track)
            .box_shadow(inset(1., 2., self.shadow(0.12)))
            .box_shadow(Shadow {
                spread: 1.,
                ..inset(0., 0., self.shadow(0.04))
            })
            .shadow(1., 0., self.lip)
    }

    pub fn seam(self) -> El {
        el().h(1.).fill(self.shadow(0.14)).shadow(1., 0., self.lip)
    }

    pub fn divider(self) -> El {
        el().size(1., 15.)
            .fill(self.shadow(0.16))
            .box_shadow(Shadow {
                x: 1.,
                color: self.lip,
                ..Shadow::default()
            })
    }

    pub fn bezel(self) -> El {
        let (light, shadow, rim, edge, wall) = if self.dark {
            (0.16, 0.22, 0.32, 0.45, 0x09091a)
        } else {
            (0.55, 0.06, 0.95, 0.10, 0xcacada)
        };
        self.grain(
            col()
                .radius(19.)
                .fill(rgb(if self.dark { 0x1f1f36 } else { 0xfafafe }))
                .linear_gradient(
                    170_f32.to_radians(),
                    [
                        (0., Color::WHITE.alpha(light)),
                        (0.43, Color::TRANSPARENT),
                        (1., Color::BLACK.alpha(shadow)),
                    ],
                ),
        )
        .box_shadow(inset(1., 0., Color::WHITE.alpha(rim)))
        .box_shadow(inset(-1., 0., Color::BLACK.alpha(edge)))
        .shadow(3., 0., rgb(wall))
        .shadow(4., 3., self.shadow(0.16))
        .box_shadow(Shadow {
            y: 7.,
            blur: 10.,
            spread: -4.,
            color: self.shadow(0.3),
            ..Shadow::default()
        })
    }

    pub fn display(self, e: El, radius: f32) -> El {
        e.radius(radius)
            .fill(rgb(0x0a0a1c))
            .linear_gradient(
                160_f32.to_radians(),
                [(0., Color::WHITE.alpha(0.13)), (0.42, Color::TRANSPARENT)],
            )
            .box_shadow(inset(1.5, 2., Color::BLACK.alpha(0.9)))
            .box_shadow(inset(-1., 0., Color::WHITE.alpha(0.06)))
            .border(0.5, Color::BLACK.alpha(0.6))
            .shadow(1., 0., self.lip)
    }

    pub fn key(self, e: El, primary: bool, wall: f32) -> El {
        let (face, edge, rim) = match (primary, self.dark) {
            (true, true) => (rgb(0x7a4cf2), rgb(0x442692), 0.22),
            (true, false) => (self.primary, rgb(0x4f2bb3), 0.3),
            (false, true) => (self.face, rgb(0x090916), 0.1),
            (false, false) => (self.face, rgb(0xcacada), 0.9),
        };
        self.grain(
            e.fill(face)
                .gradient(Color::WHITE.alpha(0.07), Color::BLACK.alpha(0.035)),
        )
        .box_shadow(inset(1., 0., Color::WHITE.alpha(rim)))
        .shadow(wall, 0., edge)
        .shadow(wall + 1., 2., self.shadow(0.12))
        .box_shadow(Shadow {
            y: 6.,
            blur: 12.,
            spread: -6.,
            color: self.shadow(0.22),
            ..Shadow::default()
        })
        .hover_fill(if primary { rgb(0x8a5cf5) } else { self.hover })
        .press_fill(if primary { rgb(0x6539d8) } else { self.track })
        .press_offset(0., (wall - 1.).max(0.5))
        .press_motion(
            Curve::tween(0.06, Easing::EASE_OUT),
            Curve::tween(0.06, Easing::EASE_OUT),
        )
    }

    pub fn tabs(self, key: &str) -> El {
        self.well(row().key(key).h(34.).padding(4.).gap(1.), 11.)
    }

    pub fn tab(self, key: &str, title: &str, active: bool) -> El {
        let button = button(key, title).radius(8.).checked(active);
        let tab = if active {
            self.key(button, false, 1.)
        } else {
            button
                .hover_fill(self.ink.alpha(0.05))
                .press_fill(self.ink.alpha(0.09))
        };
        tab.child(
            self.engraved(
                text(title)
                    .font(TextStyle::new(12.5, if active { 650. } else { 520. }))
                    .color(if active { self.ink } else { self.dim }),
            ),
        )
    }
}

pub fn button(key: &str, title: &str) -> El {
    row()
        .key(key)
        .role("button")
        .label(title)
        .focusable(true)
        .center()
        .radius(10.)
}
