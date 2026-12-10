//! Colour popover (the original's color-picker.js): state and pure
//! colour math. The view glue (open/apply/render) lives in main.rs;
//! everything here is geometry/colour conversion so it can be unit
//! tested without a window.
//!
//! Two variants, as in the original:
//! - `Picker`: SV square + hue/alpha strips + component sliders
//!   (HSB or RGB) + hex input + preset palette. Alpha is displayed
//!   0..100 (percent) for tint targets and 0..255 for INI targets
//!   (the original's `alphaPercent` option).
//! - `Adjust` (tint stage in hue-shift mode): four sliders
//!   H −180..180 / S −100..100 / L −100..100 / A 0..100 plus
//!   before/after spectrum strips.

use gpui::Entity;
use gpui_component::input::InputState;

/// Bounds-table slots. Sliders (component or adjust channels) share
/// slots 3..7 — only one variant is open at a time.
pub const ZONE_SV: usize = 0;
pub const ZONE_HUE: usize = 1;
pub const ZONE_ALPHA: usize = 2;
pub fn zone_slider(i: usize) -> usize {
    3 + i
}
pub const ZONE_COUNT: usize = 7;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum ColorTarget {
    /// The tint stage's colour (fans out via patch_tint_targets).
    TintStage,
    /// One layer's tint colour inside the selected stack.
    LayerTint(usize),
    /// One INI colour entry; `alpha` = the field is RGBA-typed.
    IniColor { ix: usize, alpha: bool },
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum CpKind {
    Picker,
    Adjust,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum CpDrag {
    Sv,
    Hue,
    Alpha,
    Slider(usize),
}

pub struct ColorPop {
    pub target: ColorTarget,
    pub kind: CpKind,
    /// Picker working colour.
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
    /// HSV working values: h in degrees 0..360, s/v in 0..1.
    pub h: f32,
    pub s: f32,
    pub v: f32,
    /// Component sliders show RGB instead of HSB.
    pub rgb_mode: bool,
    /// Adjust channels: hue, sat, light, alpha(percent).
    pub adj: [i32; 4],
    pub drag: Option<CpDrag>,
    /// Window-space bounds per zone, captured by canvas elements.
    pub bounds: [Option<(f32, f32, f32, f32)>; ZONE_COUNT],
    pub hex: Entity<InputState>,
    /// The hex input's subscription; dropped with the popover.
    pub _sub: Option<gpui::Subscription>,
}

/// Adjust channel ranges (color-picker.js `channels`).
pub const ADJ_RANGES: [(i32, i32); 4] = [(-180, 180), (-100, 100), (-100, 100), (0, 100)];

impl ColorPop {
    pub fn new_picker(
        target: ColorTarget,
        rgba: (u8, u8, u8, u8),
        hex: Entity<InputState>,
    ) -> Self {
        let (h, s, v) = rgb_to_hsv(rgba.0, rgba.1, rgba.2);
        Self {
            target,
            kind: CpKind::Picker,
            r: rgba.0,
            g: rgba.1,
            b: rgba.2,
            a: rgba.3,
            h,
            s,
            v,
            rgb_mode: false,
            adj: [0, 0, 0, 100],
            drag: None,
            bounds: [None; ZONE_COUNT],
            hex,
            _sub: None,
        }
    }

    pub fn new_adjust(target: ColorTarget, adj: [i32; 4], hex: Entity<InputState>) -> Self {
        Self {
            target,
            kind: CpKind::Adjust,
            r: 255,
            g: 255,
            b: 255,
            a: 255,
            h: 0.,
            s: 0.,
            v: 1.,
            rgb_mode: false,
            adj,
            drag: None,
            bounds: [None; ZONE_COUNT],
            hex,
            _sub: None,
        }
    }

    /// Alpha is shown as a percent for tint targets (the original's
    /// alphaPercent), as 0..255 for INI targets.
    pub fn alpha_percent(&self) -> bool {
        !matches!(self.target, ColorTarget::IniColor { .. })
    }

    pub fn set_rgb(&mut self, r: u8, g: u8, b: u8) {
        self.r = r;
        self.g = g;
        self.b = b;
        let (h, s, v) = rgb_to_hsv(r, g, b);
        self.h = h;
        self.s = s;
        self.v = v;
    }

    fn sync_rgb_from_hsv(&mut self) {
        let (r, g, b) = hsv_to_rgb(self.h, self.s, self.v);
        self.r = r;
        self.g = g;
        self.b = b;
    }

    /// The stored-string form: `r,g,b` or `r,g,b,a` (the original's
    /// formatOutput for type rgba / rgb).
    pub fn output(&self) -> String {
        match self.target {
            ColorTarget::IniColor { alpha: false, .. } => {
                format!("{},{},{}", self.r, self.g, self.b)
            }
            _ => format!("{},{},{},{}", self.r, self.g, self.b, self.a),
        }
    }

    pub fn hex_string(&self) -> String {
        if self.a < 255 {
            format!("#{:02x}{:02x}{:02x}{:02x}", self.r, self.g, self.b, self.a)
        } else {
            format!("#{:02x}{:02x}{:02x}", self.r, self.g, self.b)
        }
    }

    /// Pointer at window-space (x, y) over a zone: apply it. Returns
    /// true when the working colour/channels changed.
    pub fn apply_pointer(&mut self, zone: usize, x: f32, y: f32) -> bool {
        let Some((bx, by, bw, bh)) = self.bounds[zone] else {
            return false;
        };
        if bw <= 0. || bh <= 0. {
            return false;
        }
        let rx = ((x - bx) / bw).clamp(0., 1.);
        let ry = ((y - by) / bh).clamp(0., 1.);
        match zone {
            ZONE_SV => {
                self.s = rx;
                self.v = 1. - ry;
                self.sync_rgb_from_hsv();
                true
            }
            ZONE_HUE => {
                self.h = rx * 360.;
                self.sync_rgb_from_hsv();
                true
            }
            ZONE_ALPHA => {
                self.a = (rx * 255.).round() as u8;
                true
            }
            z if z >= 3 => {
                let i = z - 3;
                self.set_slider(i, rx);
                true
            }
            _ => false,
        }
    }

    /// Component/adjust slider i: (value, min, max) as f32.
    pub fn slider_scale(&self, i: usize) -> (f32, f32, f32) {
        match self.kind {
            CpKind::Adjust => {
                let (mn, mx) = ADJ_RANGES[i];
                (self.adj[i] as f32, mn as f32, mx as f32)
            }
            CpKind::Picker => {
                if self.rgb_mode {
                    match i {
                        0 => (self.r as f32, 0., 255.),
                        1 => (self.g as f32, 0., 255.),
                        2 => (self.b as f32, 0., 255.),
                        _ => (self.alpha_slider_value(), 0., self.alpha_slider_max()),
                    }
                } else {
                    match i {
                        0 => (self.h, 0., 360.),
                        1 => (self.s * 100., 0., 100.),
                        2 => (self.v * 100., 0., 100.),
                        _ => (self.alpha_slider_value(), 0., self.alpha_slider_max()),
                    }
                }
            }
        }
    }

    fn alpha_slider_max(&self) -> f32 {
        if self.alpha_percent() {
            100.
        } else {
            255.
        }
    }

    fn alpha_slider_value(&self) -> f32 {
        if self.alpha_percent() {
            self.a as f32 / 255. * 100.
        } else {
            self.a as f32
        }
    }

    fn set_slider(&mut self, i: usize, ratio: f32) {
        let (_, mn, mx) = self.slider_scale(i);
        let val = mn + ratio.clamp(0., 1.) * (mx - mn);
        match self.kind {
            CpKind::Adjust => {
                self.adj[i] = val.round() as i32;
            }
            CpKind::Picker => {
                if self.rgb_mode {
                    match i {
                        0 => {
                            self.r = val.round() as u8;
                            let (_, s, v) = rgb_to_hsv(self.r, self.g, self.b);
                            self.s = s;
                            self.v = v;
                            // Hue is undefined-ish at greys; keep the
                            // previous hue unless the colour is vivid.
                            if s > 0.01 {
                                self.h = rgb_to_hsv(self.r, self.g, self.b).0;
                            }
                        }
                        1 => {
                            self.g = val.round() as u8;
                            let (h, s, v) = rgb_to_hsv(self.r, self.g, self.b);
                            if s > 0.01 {
                                self.h = h;
                            }
                            self.s = s;
                            self.v = v;
                        }
                        2 => {
                            self.b = val.round() as u8;
                            let (h, s, v) = rgb_to_hsv(self.r, self.g, self.b);
                            if s > 0.01 {
                                self.h = h;
                            }
                            self.s = s;
                            self.v = v;
                        }
                        _ => self.set_alpha_slider(val),
                    }
                } else {
                    match i {
                        0 => {
                            self.h = val;
                            self.sync_rgb_from_hsv();
                        }
                        1 => {
                            self.s = val / 100.;
                            self.sync_rgb_from_hsv();
                        }
                        2 => {
                            self.v = val / 100.;
                            self.sync_rgb_from_hsv();
                        }
                        _ => self.set_alpha_slider(val),
                    }
                }
            }
        }
    }

    fn set_alpha_slider(&mut self, val: f32) {
        self.a = if self.alpha_percent() {
            (val / 100. * 255.).round() as u8
        } else {
            val.round() as u8
        };
    }
}

/// color-picker.js rgbToHsv: h in degrees (rounded), s/v in 0..1.
pub fn rgb_to_hsv(r: u8, g: u8, b: u8) -> (f32, f32, f32) {
    let (r, g, b) = (r as f32 / 255., g as f32 / 255., b as f32 / 255.);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;
    let s = if max == 0. { 0. } else { d / max };
    let mut h = 0.;
    if d != 0. {
        h = if max == r {
            (g - b) / d + if g < b { 6. } else { 0. }
        } else if max == g {
            (b - r) / d + 2.
        } else {
            (r - g) / d + 4.
        };
        h *= 60.;
    }
    (h, s, max)
}

/// color-picker.js hsvToRgb: h degrees, s/v 0..1 → 0..255 rounded.
pub fn hsv_to_rgb(h: f32, s: f32, v: f32) -> (u8, u8, u8) {
    let h = (h % 360.) / 360.;
    let i = (h * 6.).floor();
    let f = h * 6. - i;
    let p = v * (1. - s);
    let q = v * (1. - f * s);
    let t = v * (1. - (1. - f) * s);
    let (r, g, b) = match (i as i32) % 6 {
        0 => (v, t, p),
        1 => (q, v, p),
        2 => (p, v, t),
        3 => (p, q, v),
        4 => (t, p, v),
        _ => (v, p, q),
    };
    (
        (r * 255.).round() as u8,
        (g * 255.).round() as u8,
        (b * 255.).round() as u8,
    )
}

/// tint-pipeline.js rgb2hsl: all channels 0..1.
pub fn rgb_to_hsl(r: u8, g: u8, b: u8) -> (f32, f32, f32) {
    let (r, g, b) = (r as f32 / 255., g as f32 / 255., b as f32 / 255.);
    let mx = r.max(g).max(b);
    let mn = r.min(g).min(b);
    let l = (mx + mn) / 2.;
    if (mx - mn).abs() < 1e-9 {
        return (0., 0., l);
    }
    let d = mx - mn;
    let s = if l > 0.5 {
        d / (2. - mx - mn)
    } else {
        d / (mx + mn)
    };
    let h = if mx == r {
        (g - b) / d + if g < b { 6. } else { 0. }
    } else if mx == g {
        (b - r) / d + 2.
    } else {
        (r - g) / d + 4.
    };
    (h / 6., s, l)
}

/// tint-pipeline.js hsl2rgb: h/s/l 0..1 → 0..255 floats (rounded here).
pub fn hsl_to_rgb(h: f32, s: f32, l: f32) -> (u8, u8, u8) {
    if s < 1e-9 {
        let v = (l * 255.).round() as u8;
        return (v, v, v);
    }
    let q = if l < 0.5 { l * (1. + s) } else { l + s - l * s };
    let p = 2. * l - q;
    let hue2 = |t: f32| {
        let tt = if t < 0. {
            t + 1.
        } else if t > 1. {
            t - 1.
        } else {
            t
        };
        if tt < 1. / 6. {
            p + (q - p) * 6. * tt
        } else if tt < 0.5 {
            q
        } else if tt < 2. / 3. {
            p + (q - p) * (2. / 3. - tt) * 6.
        } else {
            p
        }
    };
    (
        (hue2(h + 1. / 3.) * 255.).round() as u8,
        (hue2(h) * 255.).round() as u8,
        (hue2(h - 1. / 3.) * 255.).round() as u8,
    )
}

/// The adjust picker's after-spectrum sample: apply the H/S/L shifts
/// to one RGB colour (color-picker.js `shiftRgb`).
pub fn shift_rgb(rgb: (u8, u8, u8), adj: &[i32; 4]) -> (u8, u8, u8) {
    let (h, s, l) = rgb_to_hsl(rgb.0, rgb.1, rgb.2);
    let h = ((h + adj[0] as f32 / 360.) % 1. + 1.) % 1.;
    let s = (s + adj[1] as f32 / 100.).clamp(0., 1.);
    let l = (l + adj[2] as f32 / 100.).clamp(0., 1.);
    hsl_to_rgb(h, s, l)
}

/// Parse `#rgb` / `#rrggbb` / `#rrggbbaa` (the hex input's forms).
/// Alpha is None when the string carries none.
pub fn parse_hex_color(text: &str) -> Option<(u8, u8, u8, Option<u8>)> {
    let h = text.trim().strip_prefix('#')?;
    let b = |i: usize| u8::from_str_radix(h.get(i..i + 2)?, 16).ok();
    match h.len() {
        3 => {
            let one = |i: usize| {
                let v = u8::from_str_radix(h.get(i..i + 1)?, 16).ok()?;
                Some(v * 17)
            };
            Some((one(0)?, one(1)?, one(2)?, None))
        }
        6 => Some((b(0)?, b(2)?, b(4)?, None)),
        8 => Some((b(0)?, b(2)?, b(4)?, Some(b(6)?))),
        _ => None,
    }
}

/// color-picker.js PRESETS (38 hex colours).
pub const PRESETS: [&str; 38] = [
    "#ffffff", "#cccccc", "#999999", "#666666", "#333333", "#000000", "#ff9999", "#ff5050",
    "#e60000", "#990000", "#ffcc99", "#ffaa33", "#e67300", "#994c00", "#ffff99", "#ffff33",
    "#e6e600", "#999900", "#ccff99", "#99ee55", "#33cc11", "#559900", "#99ffee", "#33ffcc",
    "#00cc99", "#00664d", "#99ddff", "#33aaff", "#0066ff", "#003399", "#cc99ff", "#9933ff",
    "#6611cc", "#440088", "#ffb3d9", "#ff66b3", "#e6008a", "#990052",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hsv_round_trip_primaries() {
        for (rgb, hsv) in [
            ((255, 0, 0), (0., 1., 1.)),
            ((0, 255, 0), (120., 1., 1.)),
            ((0, 0, 255), (240., 1., 1.)),
            ((255, 255, 0), (60., 1., 1.)),
            ((128, 128, 128), (0., 0., 128. / 255.)),
        ] {
            let got = rgb_to_hsv(rgb.0, rgb.1, rgb.2);
            assert_eq!(got, hsv, "rgb {rgb:?}");
            assert_eq!(hsv_to_rgb(got.0, got.1, got.2), rgb);
        }
    }

    #[test]
    fn hex_parse_forms() {
        assert_eq!(parse_hex_color("#f00"), Some((255, 0, 0, None)));
        assert_eq!(parse_hex_color("#ff8000"), Some((255, 128, 0, None)));
        assert_eq!(parse_hex_color("#ff800040"), Some((255, 128, 0, Some(64))));
        assert_eq!(parse_hex_color("ff8000"), None);
        assert_eq!(parse_hex_color("#ff80"), None);
    }

    #[test]
    fn shift_rgb_matches_hue_rotation() {
        // +120 hue on pure red → pure green (spectrum strip sample).
        assert_eq!(shift_rgb((255, 0, 0), &[120, 0, 0, 100]), (0, 255, 0));
        // −100 sat on red → grey at same lightness.
        let (r, g, b) = shift_rgb((255, 0, 0), &[0, -100, 0, 100]);
        assert_eq!(r, g);
        assert_eq!(g, b);
    }
}
