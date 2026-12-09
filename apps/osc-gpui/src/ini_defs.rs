//! Authoritative skin.ini field definitions — a line-by-line port
//! of the original's hand-maintained `js/utils/ini-field-defs.js`.
//! Display labels are NOT stored here: they live in the locale
//! dictionaries under `iniFields.<key>` / `iniOptions.<key>.<value>`
//! (see `ui_text::ini_field_label` / `ini_option_label`), exactly
//! like the original's `fieldLabel()` / `optionLabel()`.

/// The type of a field's value control (ini-field-defs.js `type`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum IniType {
    Str,
    Bool,
    Integer,
    Number,
    Rgb,
    Rgba,
    Path,
    List,
    /// A `<select>` over a fixed option set (the JS type is
    /// literally named `section`).
    Section,
}

impl IniType {
    /// The sync-group key (ini-editor.js `editTypeKey`): rgb and
    /// rgba share one colour control; everything else keys by type.
    /// Kept for parity with the original's table — the multi-row
    /// value sync it keys is not reproduced in this phase (see the
    /// phase-2 notes in PREP2.md), so nothing calls it yet.
    #[allow(dead_code)]
    pub fn sync_key(self) -> &'static str {
        match self {
            IniType::Rgb | IniType::Rgba => "color",
            IniType::Str => "string",
            IniType::Bool => "bool",
            IniType::Integer => "integer",
            IniType::Number => "number",
            IniType::Path => "path",
            IniType::List => "list",
            IniType::Section => "section",
        }
    }
}

/// How a list field's "fill all columns" count is derived
/// (ini-field-defs.js `fillCount`; absent = the key count itself).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FillCount {
    Keys,
    KeysMinus1,
    KeysPlus1,
}

pub struct IniField {
    pub section: &'static str,
    pub key: &'static str,
    pub ty: IniType,
    pub default: Option<&'static str>,
    pub min: Option<f64>,
    pub forbidden: &'static [i64],
    pub per_column: bool,
    pub options: &'static [&'static str],
    pub fill_count: FillCount,
}

impl IniField {
    const fn new(section: &'static str, key: &'static str, ty: IniType) -> Self {
        IniField {
            section,
            key,
            ty,
            default: None,
            min: None,
            forbidden: &[],
            per_column: false,
            options: &[],
            fill_count: FillCount::Keys,
        }
    }
    const fn def(mut self, d: &'static str) -> Self {
        self.default = Some(d);
        self
    }
    const fn min(mut self, m: f64) -> Self {
        self.min = Some(m);
        self
    }
    const fn forb(mut self, f: &'static [i64]) -> Self {
        self.forbidden = f;
        self
    }
    const fn pc(mut self) -> Self {
        self.per_column = true;
        self
    }
    const fn opts(mut self, o: &'static [&'static str]) -> Self {
        self.options = o;
        self
    }
    const fn fill(mut self, f: FillCount) -> Self {
        self.fill_count = f;
        self
    }
}

/// Section order follows the osu! wiki, as in the source table.
pub const INI_SECTIONS: [&str; 5] = ["General", "Fonts", "Colours", "CatchTheBeat", "Mania"];

/// The full definition table, in source order (key order within a
/// section is preserved as-is, like the original).
pub const INI_FIELD_DEFS: &[IniField] = &[
    // ── General ──
    IniField::new("General", "Name", IniType::Str),
    IniField::new("General", "Author", IniType::Str),
    IniField::new("General", "Version", IniType::Str),
    IniField::new("General", "AnimationFramerate", IniType::Integer)
        .def("-1")
        .min(-1.)
        .forb(&[0]),
    IniField::new("General", "CustomComboBurstSounds", IniType::List),
    IniField::new("General", "AllowSliderBallTint", IniType::Bool).def("0"),
    IniField::new("General", "ComboBurstRandom", IniType::Bool).def("0"),
    IniField::new("General", "CursorCentre", IniType::Bool).def("1"),
    IniField::new("General", "CursorExpand", IniType::Bool).def("1"),
    IniField::new("General", "CursorRotate", IniType::Bool).def("1"),
    IniField::new("General", "CursorTrailRotate", IniType::Bool).def("1"),
    IniField::new("General", "HitCircleOverlayAboveNumber", IniType::Bool).def("1"),
    IniField::new("General", "LayeredHitSounds", IniType::Bool).def("1"),
    IniField::new("General", "SliderBallFlip", IniType::Bool).def("1"),
    IniField::new("General", "SpinnerFadePlayfield", IniType::Bool).def("0"),
    IniField::new("General", "SpinnerFrequencyModulate", IniType::Bool).def("1"),
    IniField::new("General", "SpinnerNoBlink", IniType::Bool).def("0"),
    // ── Fonts ──
    IniField::new("Fonts", "HitCircleOverlap", IniType::Integer).def("-2"),
    IniField::new("Fonts", "ScoreOverlap", IniType::Integer).def("0"),
    IniField::new("Fonts", "ComboOverlap", IniType::Integer).def("0"),
    IniField::new("Fonts", "HitCirclePrefix", IniType::Path),
    IniField::new("Fonts", "ScorePrefix", IniType::Path),
    IniField::new("Fonts", "ComboPrefix", IniType::Path),
    // ── Colours ──
    IniField::new("Colours", "Combo1", IniType::Rgb).def("255,192,0"),
    IniField::new("Colours", "Combo2", IniType::Rgb).def("0,202,0"),
    IniField::new("Colours", "Combo3", IniType::Rgb).def("18,124,255"),
    IniField::new("Colours", "Combo4", IniType::Rgb).def("242,24,57"),
    IniField::new("Colours", "Combo5", IniType::Rgb),
    IniField::new("Colours", "Combo6", IniType::Rgb),
    IniField::new("Colours", "Combo7", IniType::Rgb),
    IniField::new("Colours", "Combo8", IniType::Rgb),
    IniField::new("Colours", "InputOverlayText", IniType::Rgb).def("0,0,0"),
    IniField::new("Colours", "MenuGlow", IniType::Rgb).def("0,78,155"),
    IniField::new("Colours", "SliderBall", IniType::Rgb).def("2,170,255"),
    IniField::new("Colours", "SliderBorder", IniType::Rgb).def("255,255,255"),
    IniField::new("Colours", "SliderTrackOverride", IniType::Rgb),
    IniField::new("Colours", "SongSelectActiveText", IniType::Rgb).def("0,0,0"),
    IniField::new("Colours", "SongSelectInactiveText", IniType::Rgb).def("255,255,255"),
    IniField::new("Colours", "SpinnerBackground", IniType::Rgb).def("100,100,100"),
    IniField::new("Colours", "StarBreakAdditive", IniType::Rgb).def("255,182,193"),
    // ── CatchTheBeat ──
    IniField::new("CatchTheBeat", "HyperDash", IniType::Rgb).def("255,0,0"),
    IniField::new("CatchTheBeat", "HyperDashFruit", IniType::Rgb),
    IniField::new("CatchTheBeat", "HyperDashAfterImage", IniType::Rgb),
    // ── Mania ──
    IniField::new("Mania", "ColumnStart", IniType::Number).def("136"),
    IniField::new("Mania", "ColumnRight", IniType::Number).def("19"),
    IniField::new("Mania", "BarlineHeight", IniType::Number).def("1.2"),
    IniField::new("Mania", "WidthForNoteHeightScale", IniType::Number),
    IniField::new("Mania", "StageSeparation", IniType::Number).def("40"),
    IniField::new("Mania", "LightFramePerSecond", IniType::Integer).min(1.),
    IniField::new("Mania", "Keys", IniType::Integer),
    IniField::new("Mania", "HitPosition", IniType::Integer).def("402"),
    IniField::new("Mania", "LightPosition", IniType::Integer).def("413"),
    IniField::new("Mania", "ScorePosition", IniType::Integer),
    IniField::new("Mania", "ComboPosition", IniType::Integer),
    IniField::new("Mania", "ColumnSpacing", IniType::List)
        .def("0")
        .fill(FillCount::KeysMinus1),
    IniField::new("Mania", "ColumnWidth", IniType::List).def("30"),
    IniField::new("Mania", "ColumnLineWidth", IniType::List)
        .def("2")
        .fill(FillCount::KeysPlus1),
    IniField::new("Mania", "LightingNWidth", IniType::List),
    IniField::new("Mania", "LightingLWidth", IniType::List),
    IniField::new("Mania", "JudgementLine", IniType::Bool).def("1"),
    IniField::new("Mania", "SeparateScore", IniType::Bool).def("1"),
    IniField::new("Mania", "KeysUnderNotes", IniType::Bool).def("0"),
    IniField::new("Mania", "UpsideDown", IniType::Bool).def("0"),
    IniField::new("Mania", "KeyFlipWhenUpsideDown", IniType::Bool).def("1"),
    IniField::new("Mania", "NoteFlipWhenUpsideDown", IniType::Bool).def("1"),
    IniField::new("Mania", "KeyFlipWhenUpsideDown#", IniType::Bool)
        .def("1")
        .pc(),
    IniField::new("Mania", "KeyFlipWhenUpsideDown#D", IniType::Bool)
        .def("1")
        .pc(),
    IniField::new("Mania", "NoteFlipWhenUpsideDown#", IniType::Bool)
        .def("1")
        .pc(),
    IniField::new("Mania", "NoteFlipWhenUpsideDown#H", IniType::Bool)
        .def("1")
        .pc(),
    IniField::new("Mania", "NoteFlipWhenUpsideDown#L", IniType::Bool)
        .def("1")
        .pc(),
    IniField::new("Mania", "NoteFlipWhenUpsideDown#T", IniType::Bool)
        .def("1")
        .pc(),
    IniField::new("Mania", "SpecialStyle", IniType::Section)
        .def("0")
        .opts(&["0", "1", "2"]),
    IniField::new("Mania", "ComboBurstStyle", IniType::Section)
        .def("1")
        .opts(&["0", "1", "2"]),
    IniField::new("Mania", "SplitStages", IniType::Section)
        .def(" ")
        .opts(&[" ", "0", "1"]),
    IniField::new("Mania", "NoteBodyStyle", IniType::Section)
        .def("1")
        .opts(&["0", "1", "2"]),
    IniField::new("Mania", "NoteBodyStyle#", IniType::Section)
        .def("1")
        .opts(&["0", "1", "2"])
        .pc(),
    IniField::new("Mania", "ColourLight#", IniType::Rgb)
        .def("55,255,255")
        .pc(),
    IniField::new("Mania", "ColourJudgementLine", IniType::Rgb).def("255,255,255"),
    IniField::new("Mania", "ColourKeyWarning", IniType::Rgb).def("0,0,0"),
    IniField::new("Mania", "ColourBreak", IniType::Rgb).def("255,0,0"),
    IniField::new("Mania", "Colour#", IniType::Rgba)
        .def("0,0,0,255")
        .pc(),
    IniField::new("Mania", "ColourColumnLine", IniType::Rgba).def("255,255,255,255"),
    IniField::new("Mania", "ColourBarline", IniType::Rgba).def("255,255,255,255"),
    IniField::new("Mania", "ColourHold", IniType::Rgba).def("255,191,51,255"),
    IniField::new("Mania", "KeyImage#", IniType::Path).pc(),
    IniField::new("Mania", "KeyImage#D", IniType::Path).pc(),
    IniField::new("Mania", "NoteImage#", IniType::Path).pc(),
    IniField::new("Mania", "NoteImage#H", IniType::Path).pc(),
    IniField::new("Mania", "NoteImage#L", IniType::Path).pc(),
    IniField::new("Mania", "NoteImage#T", IniType::Path).pc(),
    IniField::new("Mania", "StageLeft", IniType::Path),
    IniField::new("Mania", "StageRight", IniType::Path),
    IniField::new("Mania", "StageBottom", IniType::Path),
    IniField::new("Mania", "StageHint", IniType::Path),
    IniField::new("Mania", "StageLight", IniType::Path),
    IniField::new("Mania", "LightingN", IniType::Path),
    IniField::new("Mania", "LightingL", IniType::Path),
    IniField::new("Mania", "WarningArrow", IniType::Path),
    IniField::new("Mania", "Hit0", IniType::Path),
    IniField::new("Mania", "Hit50", IniType::Path),
    IniField::new("Mania", "Hit100", IniType::Path),
    IniField::new("Mania", "Hit200", IniType::Path),
    IniField::new("Mania", "Hit300", IniType::Path),
    IniField::new("Mania", "Hit300g", IniType::Path),
];

/// Fields of one section, in table order (ini-field-defs.js
/// `FIELDS_BY_SECTION`).
pub fn fields_of_section(section: &str) -> Vec<&'static IniField> {
    INI_FIELD_DEFS
        .iter()
        .filter(|f| f.section == section)
        .collect()
}

/// Direct lookup, then per-column template lookup
/// (ini-editor.js `findFieldByTemplate`): a `#` in the template key
/// stands for one column-number run (`Colour#` matches `Colour0`,
/// `NoteImage#H` matches `NoteImage3H`).
pub fn find_field(section: &str, key: &str) -> Option<&'static IniField> {
    if let Some(f) = INI_FIELD_DEFS
        .iter()
        .find(|f| f.section == section && f.key == key)
    {
        return Some(f);
    }
    INI_FIELD_DEFS.iter().find(|f| {
        if !f.per_column || f.section != section {
            return false;
        }
        let Some(hash) = f.key.find('#') else {
            return false;
        };
        let (pre, post) = (&f.key[..hash], &f.key[hash + 1..]);
        if !key.starts_with(pre) || !key.ends_with(post) || key.len() <= pre.len() + post.len() {
            return false;
        }
        key[pre.len()..key.len() - post.len()]
            .chars()
            .all(|c| c.is_ascii_digit())
    })
}

/// The grouping base of a key (ini-editor.js `getBaseKey`): for a
/// per-column field, the template key with `#` removed.
pub fn base_key(key: &str, field: Option<&IniField>) -> String {
    match field {
        Some(f) if f.per_column => f.key.replace('#', ""),
        _ => key.to_string(),
    }
}
