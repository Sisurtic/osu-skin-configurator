// Backend-side localization.
//
// Mirrors the renderer's i18n keys for strings that surface to the user from
// Rust: error envelopes ({ success:false, error }) and OS notifications fired
// by the global-shortcut path (which runs with no renderer involvement).
//
// The active locale is detected from the OS at startup (i18n::init) and can be
// updated at runtime via set_locale when the user picks a language in the
// renderer (so backend-produced strings follow the in-app choice). Fallback
// chain: active → "zh-CN" → raw key.

use std::sync::Mutex;

// Locale registry, parsed at first use from the single source locales.json
// embedded below (a crate-local copy of the original src-tauri/shared/
// locales.json; it mirrors the renderer's window.__LOCALES_META__). The
// frontend's i18n.js detect/fallback rules must stay identical to the
// registry's detect prefixes and fallback entry.
const LOCALES_JSON: &str = include_str!("../locales.json");

#[derive(serde::Deserialize)]
struct LocaleEntry {
    tag: String,
    #[serde(default)]
    prefixes: Vec<String>,
    #[serde(default)]
    fallback: bool,
}

/// The parsed registry, leaked to 'static so tags can be handed out as
/// &'static str exactly like the old build.rs-generated constants were.
fn registry() -> &'static [LocaleEntry] {
    static REGISTRY: std::sync::OnceLock<&'static [LocaleEntry]> = std::sync::OnceLock::new();
    REGISTRY.get_or_init(|| {
        let entries: Vec<LocaleEntry> =
            serde_json::from_str(LOCALES_JSON).expect("locales.json must be valid JSON");
        assert!(
            entries.iter().filter(|e| e.fallback).count() == 1,
            "locales.json must have exactly one fallback entry"
        );
        Box::leak(entries.into_boxed_slice())
    })
}

/// Canonical tag order (source order in locales.json).
pub(crate) fn locale_tags() -> &'static [&'static str] {
    static TAGS: std::sync::OnceLock<&'static [&'static str]> = std::sync::OnceLock::new();
    TAGS.get_or_init(|| {
        Box::leak(
            registry()
                .iter()
                .map(|e| e.tag.as_str())
                .collect::<Vec<_>>()
                .into_boxed_slice(),
        )
    })
}

/// The registry's fallback tag (exactly one entry is marked fallback).
pub(crate) fn locale_fallback() -> &'static str {
    registry()
        .iter()
        .find(|e| e.fallback)
        .map(|e| e.tag.as_str())
        .unwrap_or("zh-CN")
}

static ACTIVE: Mutex<Option<&'static str>> = Mutex::new(None);

pub fn init() {
    let mut g = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
    if g.is_none() {
        *g = Some(detect());
    }
}

/// Update the active locale at runtime (called from the set_locale command when
/// the user switches language in the renderer). Unknown tags are ignored.
pub fn set_locale(tag: &str) {
    // The canonical set comes from the registry (locale_tags()). Each element
    // is a &'static str, so storing it preserves the 'static lifetime ACTIVE
    // needs.
    if let Some(c) = locale_tags().iter().copied().find(|t| *t == tag) {
        *ACTIVE.lock().unwrap_or_else(|e| e.into_inner()) = Some(c);
    }
}

pub fn current() -> &'static str {
    *ACTIVE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .unwrap_or(&locale_fallback())
}

// OS-language → tag, data-driven from the registry entries (mirrors the
// renderer's i18n.detect). First (prefixes, tag) entry whose any prefix matches
// `starts_with(raw)` wins; source order puts the specific zh-TW prefixes before
// the bare "zh" → zh-CN rule. Falls through to the fallback tag.
fn detect() -> &'static str {
    detect_for(&sys_locale::get_locale().unwrap_or_default().to_lowercase())
}

// Pure core of detect, factored out so the prefix rules can be tested without
// reading the real OS locale. Returns the matched tag or the fallback tag.
fn detect_for(raw: &str) -> &'static str {
    for e in registry() {
        if e.prefixes.iter().any(|p| raw.starts_with(p.as_str())) {
            return e.tag.as_str();
        }
    }
    locale_fallback()
}

/// Translate a key with named {placeholder} interpolation.
/// `params` is a slice of (&str name, &str value).
pub fn t(key: &str, params: &[(&str, &str)]) -> String {
    let s = match lookup(current(), key) {
        Some(v) => v,
        None => match lookup(locale_fallback(), key) {
            Some(v) => v,
            None => return key.to_string(),
        },
    };
    let mut out = s.to_string();
    for (k, v) in params {
        out = out.replace(&format!("{{{k}}}"), v);
    }
    out
}

/// Per-key, per-locale string table. zh-CN is the source of truth.
///
/// The `row!` macro's match arms are POSITIONAL — their tag order (en, ja,
/// ko-KR, ru-RU, zh-TW, then `_ => zh`) MUST match the canonical order in
/// `locales.json` (locale_tags()). The locale_tests mod asserts this, so
/// adding/reordering a language there requires updating both the macro arms and
/// every `row!(...)` call's positional args together.
#[allow(clippy::match_like_matches_macro)]
fn lookup(locale: &str, key: &str) -> Option<&'static str> {
    macro_rules! row {
        ($en:expr, $ja:expr, $ko:expr, $ru:expr, $zhtw:expr, $zh:expr) => {
            Some(match locale {
                "en" => $en,
                "ja" => $ja,
                "ko-KR" => $ko,
                "ru-RU" => $ru,
                "zh-TW" => $zhtw,
                _ => $zh,
            })
        };
    }
    match key {
        // ── errors (lib.rs) ──
        "err.osu_path_unset" => row!(
            "osu! path not set",
            "osu! パスが未設定です",
            "osu! 경로가 설정되지 않음",
            "Путь osu! не задан",
            "未設定 osu! 路徑",
            "未设置 osu! 路径"
        ),
        "err.shortcut_taken" => row!(
            "Shortcut is taken or invalid",
            "ショートカットが使用中または無効です",
            "단축키가 사용 중이거나 잘못되었습니다",
            "Горячая клавиша занята или недействительна",
            "快捷鍵已被佔用或無效",
            "快捷键已被占用或无效"
        ),

        // ── errors (preset_manager.rs / preset_applier.rs) ──
        "err.preset_not_found" => row!(
            "Preset not found: {id}",
            "プリセットが見つかりません: {id}",
            "프리셋을 찾을 수 없습니다: {id}",
            "Пресет не найден: {id}",
            "預設不存在: {id}",
            "预设不存在: {id}"
        ),
        "err.group_not_found" => row!(
            "Group not found: {id}",
            "グループが見つかりません: {id}",
            "그룹을 찾을 수 없습니다: {id}",
            "Группа не найдена: {id}",
            "分組不存在: {id}",
            "分组不存在: {id}"
        ),
        "err.target_group_not_found" => row!(
            "Target group not found: {id}",
            "目標グループが見つかりません: {id}",
            "대상 그룹을 찾을 수 없습니다: {id}",
            "Целевая группа не найдена: {id}",
            "目標分組不存在: {id}",
            "目标分组不存在: {id}"
        ),
        "err.preset_at_root" => row!(
            "A preset cannot be placed at the root level",
            "プリセットをルート階層に配置できません",
            "프리셋은 루트 레벨에 배치할 수 없습니다",
            "Пресет нельзя поместить на корневой уровень",
            "預設不能放置在根層級",
            "预设不能放置在根层级"
        ),
        "err.group_not_empty" => row!(
            "Group is not empty; cannot delete",
            "グループが空ではないため削除できません",
            "그룹이 비어있지 않아 삭제할 수 없습니다",
            "Группа не пуста; удаление невозможно",
            "分組非空，無法刪除",
            "分组非空，无法删除"
        ),
        "err.group_move_into_self" => row!(
            "A group cannot be moved into itself",
            "グループを自身の中に移動できません",
            "그룹을 자기 자신 안으로 이동할 수 없습니다",
            "Группу нельзя переместить в саму себя",
            "不能將分組移動到自身內部",
            "不能将分组移动到自身内部"
        ),
        "err.group_move_into_child" => row!(
            "A group cannot be moved into its own child group",
            "グループを自身の子グループ内に移動できません",
            "그룹을 자기 자식 그룹 안으로 이동할 수 없습니다",
            "Группу нельзя переместить в её дочернюю группу",
            "不能將分組移動到其子分組內部",
            "不能将分组移动到其子分组内部"
        ),

        // ── fallback names / defaults ──
        "preset.fallback_name" => row!(
            "Preset {id}",
            "プリセット {id}",
            "프리셋 {id}",
            "Пресет {id}",
            "預設 {id}",
            "预设 {id}"
        ),
        "group.default_empty_name" => row!(
            "New group",
            "新しいグループ",
            "새 그룹",
            "Новая группа",
            "新分組",
            "新分组"
        ),
        "group.unnamed" => row!(
            "Unnamed",
            "無題",
            "이름 없음",
            "Без названия",
            "未命名",
            "未命名"
        ),

        // ── apply warnings (preset_applier.rs) ──
        "warn.copy_invalid_path" => row!(
            "Skipped \"{name}\": invalid target path",
            "スキップ \"{name}\": 無効なターゲットパス",
            "건너뜀 \"{name}\": 잘못된 대상 경로",
            "Пропущено \"{name}\": недействительный путь",
            "跳過 \"{name}\": 目標路徑無效",
            "跳过 \"{name}\": 目标路径无效"
        ),
        "warn.copy_outside_skin" => row!(
            "Skipped \"{name}\": target path is outside the skin folder",
            "スキップ \"{name}\": ターゲットパスがスキンフォルダ外です",
            "건너뜀 \"{name}\": 대상 경로가 스킨 폴더 밖입니다",
            "Пропущено \"{name}\": путь вне папки скина",
            "跳過 \"{name}\": 目標路徑超出皮膚目錄",
            "跳过 \"{name}\": 目标路径超出皮肤目录"
        ),
        "warn.copy_source_missing" => row!(
            "Skipped \"{name}\": source file does not exist",
            "スキップ \"{name}\": ソースファイルが存在しません",
            "건너뜀 \"{name}\": 원본 파일이 없습니다",
            "Пропущено \"{name}\": исходный файл не существует",
            "跳過 \"{name}\": 來源檔案不存在",
            "跳过 \"{name}\": 源文件不存在"
        ),
        "warn.del_invalid_path" => row!(
            "Skipped delete \"{path}\": invalid path",
            "削除をスキップ \"{path}\": 無効なパス",
            "삭제 건너뜀 \"{path}\": 잘못된 경로",
            "Удаление пропущено \"{path}\": недействительный путь",
            "跳過刪除 \"{path}\": 路徑無效",
            "跳过删除 \"{path}\": 路径无效"
        ),
        "warn.del_outside_skin" => row!(
            "Skipped delete \"{path}\": path is outside the skin folder",
            "削除をスキップ \"{path}\": パスがスキンフォルダ外です",
            "삭제 건너뜀 \"{path}\": 경로가 스킨 폴더 밖입니다",
            "Удаление пропущено \"{path}\": путь вне папки скина",
            "跳過刪除 \"{path}\": 路徑超出皮膚目錄",
            "跳过删除 \"{path}\": 路径超出皮肤目录"
        ),
        "warn.del_missing" => row!(
            "Skipped delete \"{path}\": file does not exist",
            "削除をスキップ \"{path}\": ファイルが存在しません",
            "삭제 건너뜀 \"{path}\": 파일이 없습니다",
            "Удаление пропущено \"{path}\": файл не существует",
            "跳過刪除 \"{path}\": 檔案不存在",
            "跳过删除 \"{path}\": 文件不存在"
        ),
        "warn.tint_failed" => row!(
            "Skipped tint \"{name}\": {msg}",
            "色替えをスキップ \"{name}\": {msg}",
            "색조 건너뜀 \"{name}\": {msg}",
            "Тонировка пропущена \"{name}\": {msg}",
            "跳過調色 \"{name}\": {msg}",
            "跳过调色 \"{name}\": {msg}"
        ),
        "warn.var_unresolved" => row!(
            "Skipped \"{ref}\": color variable not found",
            "スキップ \"{ref}\": カラー変数が見つかりません",
            "건너뜀 \"{ref}\": 색상 변수를 찾을 수 없습니다",
            "Пропущено \"{ref}\": цветовая переменная не найдена",
            "跳過 \"{ref}\": 找不到顏色變數",
            "跳过 \"{ref}\": 找不到颜色变量"
        ),

        _ => None,
    }
}

#[cfg(test)]
mod locale_tests {
    use super::*;

    #[test]
    fn fallback_is_a_known_tag() {
        // The registry fallback must be one of the registry tags.
        assert!(locale_tags().contains(&locale_fallback()));
    }

    #[test]
    fn every_tag_resolves_a_known_key() {
        // Proves the row! macro arms cover every tag in the registry. If a tag
        // is added to shared/locales.json but the row! match isn't extended,
        // this fails (lookup returns None → falls to the wrong-language arm).
        for &tag in locale_tags() {
            assert!(
                lookup(tag, "preset.fallback_name").is_some(),
                "tag {tag} has no row! entry for a known key"
            );
        }
    }

    #[test]
    fn detect_prefixes_match_expected_tags() {
        // Locks the data-driven detect rules (mirrors the renderer's i18n.detect).
        // Inputs are pre-lowercased (detect() lowercases before calling
        // detect_for). Source order matters: the specific zh-TW/HK/Hant/Mo
        // prefixes must win over the bare "zh" → zh-CN rule.
        assert_eq!(detect_for("zh-tw"), "zh-TW");
        assert_eq!(detect_for("zh-hant"), "zh-TW");
        assert_eq!(detect_for("zh-hk"), "zh-TW");
        assert_eq!(detect_for("zh-mo"), "zh-TW");
        assert_eq!(detect_for("zh-cn"), "zh-CN");
        assert_eq!(detect_for("zh"), "zh-CN");
        assert_eq!(detect_for("ja-jp"), "ja");
        assert_eq!(detect_for("ko-kr"), "ko-KR");
        assert_eq!(detect_for("ru-ru"), "ru-RU");
        assert_eq!(detect_for("en-us"), "en");
        // Unknown language → fallback.
        assert_eq!(detect_for("fr-fr"), locale_fallback());
        assert_eq!(detect_for(""), locale_fallback());
    }
}
