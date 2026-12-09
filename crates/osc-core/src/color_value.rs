//! Stored INI colour values: parsing, normalisation, and the
//! edit-mode flush decision.
//!
//! A colour field stores either a literal (`r,g,b[,a]`) or a
//! variable reference (`var:<kind>:<name>`, see
//! [`crate::preset_manager::parse_var_ref`]). The parsing here is a
//! port of the forms the original's colour box accepts
//! (ColorPicker.parseColor, reduced to the forms reachable from
//! stored INI values and hand typing), and `color_flush` encodes
//! the original's commit semantics for the edit-mode tables.

/// Parse a colour in any of the accepted forms: `r,g,b[,a]`,
/// `#rgb`, `#rrggbb`, `#rrggbbaa`, `rgb(r,g,b)`, `rgba(r,g,b,a)`.
/// Returns `(r, g, b, a)` with alpha in 0..=255. A `var:` reference
/// is NOT a colour and returns None.
pub fn parse_color(raw: &str) -> Option<(u8, u8, u8, u8)> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    if let Some(hex) = s.strip_prefix('#') {
        let h: Vec<u8> = (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..(i + 2).min(hex.len())], 16).ok())
            .collect::<Option<Vec<u8>>>()?;
        return match hex.len() {
            3 => {
                let nib = |c: char| u8::from_str_radix(&c.to_string(), 16).ok().map(|v| v * 17);
                let mut it = s[1..].chars();
                Some((nib(it.next()?)?, nib(it.next()?)?, nib(it.next()?)?, 255))
            }
            6 => Some((h[0], h[1], h[2], 255)),
            8 => Some((h[0], h[1], h[2], h[3])),
            _ => None,
        };
    }
    let inner = if s.to_ascii_lowercase().starts_with("rgb") {
        let open = s.find('(')?;
        let close = s.rfind(')')?;
        &s[open + 1..close]
    } else {
        s
    };
    let parts: Vec<&str> = inner.split(',').map(|p| p.trim()).collect();
    if parts.len() < 3 {
        return None;
    }
    let chan = |p: &str| -> Option<u8> {
        // rgb() allows percentages; the comma form is plain ints.
        if let Some(pct) = p.strip_suffix('%') {
            pct.parse::<f64>()
                .ok()
                .map(|v| (v * 255. / 100.).round() as u8)
        } else {
            p.parse::<f64>().ok().map(|v| v.round() as u8)
        }
    };
    let r = chan(parts[0])?;
    let g = chan(parts[1])?;
    let b = chan(parts[2])?;
    let a = if parts.len() >= 4 {
        let p = parts[3];
        if let Some(pct) = p.strip_suffix('%') {
            pct.parse::<f64>()
                .ok()
                .map(|v| (v * 255. / 100.).round() as u8)?
        } else {
            let v: f64 = p.parse().ok()?;
            // rgba() alpha is 0..=1; the comma form is 0..=255.
            if v <= 1. {
                (v * 255.).round() as u8
            } else {
                v.round() as u8
            }
        }
    } else {
        255
    };
    Some((r, g, b, a))
}

/// Normalise a colour to the canonical `r,g,b[,a]` string the INI
/// stores (ini-editor.js colour commit path).
pub fn normalize_color(raw: &str, rgba: bool) -> Option<String> {
    let (r, g, b, a) = parse_color(raw)?;
    Some(if rgba {
        format!("{r},{g},{b},{a}")
    } else {
        format!("{r},{g},{b}")
    })
}

/// What an edit-mode flush should do with one INI colour row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ColorFlush {
    /// Leave the stored value untouched: variable-mode rows (their
    /// box is disabled in the original), and `var:` references
    /// whose text was not edited. A flush must never write a
    /// resolved literal back over a reference — that would
    /// silently destroy the variable link on save.
    Keep,
    /// Commit this normalised literal.
    Write(String),
    /// The input text is not a colour: cancel back to the stored
    /// value (the original restores the box on a failed commit).
    Reset,
}

/// Decide a colour row's flush outcome from the stored value, the
/// row box's current text, the row's variable-mode flag, and
/// whether the field is an rgba field.
pub fn color_flush(stored: &str, input: &str, var_mode: bool, rgba: bool) -> ColorFlush {
    if var_mode {
        return ColorFlush::Keep;
    }
    if crate::preset_manager::parse_var_ref(stored).is_some() {
        // A stored reference whose varMode flag was lost (e.g.
        // hand-edited data): an untouched box keeps the reference
        // verbatim; deliberately typed-over text becomes a literal.
        if input == stored {
            return ColorFlush::Keep;
        }
        return match normalize_color(input, rgba) {
            Some(n) => ColorFlush::Write(n),
            None => ColorFlush::Reset,
        };
    }
    match normalize_color(input, rgba) {
        Some(n) => ColorFlush::Write(n),
        None => ColorFlush::Reset,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn var_mode_row_never_commits_the_resolved_literal() {
        // Regression guard for the phase-2 display, which put the
        // variable's resolved value into the box: flushing that
        // text back would replace `var:rgb:1` with `255,255,255`
        // in storage and destroy the variable link.
        assert_eq!(
            color_flush("var:rgb:1", "255,255,255", true, false),
            ColorFlush::Keep
        );
        assert_eq!(
            color_flush("var:rgba:accent", "1,2,3,4", true, true),
            ColorFlush::Keep
        );
    }

    #[test]
    fn untouched_reference_survives_without_the_var_mode_flag() {
        assert_eq!(
            color_flush("var:rgb:1", "var:rgb:1", false, false),
            ColorFlush::Keep
        );
    }

    #[test]
    fn typing_over_a_reference_commits_a_literal() {
        assert_eq!(
            color_flush("var:rgb:1", "#ff0000", false, false),
            ColorFlush::Write("255,0,0".to_string())
        );
        assert_eq!(
            color_flush("var:rgb:1", "banana", false, false),
            ColorFlush::Reset
        );
    }

    #[test]
    fn literal_rows_normalise_on_commit() {
        assert_eq!(
            color_flush("0,0,0", "#ffffff", false, false),
            ColorFlush::Write("255,255,255".to_string())
        );
        assert_eq!(
            color_flush("0,0,0,255", "1,2,3", false, true),
            ColorFlush::Write("1,2,3,255".to_string())
        );
        assert_eq!(
            color_flush("10,20,30", "10,20,30", false, false),
            ColorFlush::Write("10,20,30".to_string())
        );
    }

    #[test]
    fn unparseable_text_cancels_back_to_the_stored_value() {
        assert_eq!(
            color_flush("10,20,30", "banana", false, false),
            ColorFlush::Reset
        );
    }

    #[test]
    fn a_var_reference_is_not_a_color() {
        assert_eq!(parse_color("var:rgb:1"), None);
        assert_eq!(normalize_color("var:rgb:1", false), None);
        assert_eq!(normalize_color("var:rgba:x", true), None);
    }
}
