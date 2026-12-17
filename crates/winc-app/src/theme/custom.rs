//! 用户主题的 JSONC 解析和配色构建。

use winc_config::Json;
use winc_i18n::t;

use super::list::BuiltIn;
use super::{Color, EXTRA_SYNTAX, Palette, SyntaxExtra, Tokens};

/// 用户主题的标识、显示名、外观及配色。
#[derive(Debug)]
pub(super) struct UserTheme {
    /// 文件名去掉扩展名后的标识。
    pub(super) id: String,
    /// 主题的显示名称。
    pub(super) name: String,
    /// 是否为深色主题。
    pub(super) dark: bool,
    /// 继承的内置主题 id；没写 `base` 时是同一外观的默认主题。
    pub(super) base: &'static str,
    /// 合并了文件中颜色之后的基本颜色。
    pub(super) tokens: Tokens,
    /// 语法色的额外覆盖值。
    pub(super) extra: SyntaxExtra,
    /// 构建完成的配色。
    pub(super) palette: Palette,
}

/// `colors` 中单独一种颜色的键，顺序即新建主题文件中的顺序。
const COLOR_KEYS: [&str; 11] = [
    "frame",
    "card",
    "popup",
    "text",
    "textMuted",
    "textDim",
    "accent",
    "accentFill",
    "selection",
    "error",
    "warning",
];
/// `colors.gutter` 的键：普通行、光标所在行的行号。
const GUTTER_KEYS: [&str; 2] = ["normal", "current"];
/// `colors.git` 的键。
const GIT_KEYS: [&str; 4] = ["modified", "added", "deleted", "conflict"];
/// `colors.syntax` 的键，顺序同 `Tokens::syntax`。
const SYNTAX_KEYS: [&str; 10] = [
    "text",
    "keyword",
    "type",
    "string",
    "number",
    "comment",
    "function",
    "decorator",
    "property",
    "interpolation",
];
/// `colors.ansi` 的键，顺序同 `Tokens::ansi`。
pub(super) const ANSI_KEYS: [&str; 16] = [
    "black",
    "red",
    "green",
    "yellow",
    "blue",
    "magenta",
    "cyan",
    "white",
    "brightBlack",
    "brightRed",
    "brightGreen",
    "brightYellow",
    "brightBlue",
    "brightMagenta",
    "brightCyan",
    "brightWhite",
];

/// 解析用户主题，返回配色和被忽略的设置所对应的提示。
///
/// # Errors
///
/// 文本不是有效的 JSONC 或顶层不是对象时返回错误。
pub(super) fn parse_theme(id: &str, text: &str) -> Result<(UserTheme, Vec<String>), String> {
    let (root, _) =
        Json::parse_jsonc(text).ok_or_else(|| t!("config-custom-theme-invalid-json"))?;
    let fields = root
        .as_object()
        .ok_or_else(|| t!("config-custom-theme-root-not-object"))?;
    let mut problems = Vec::new();
    let mut name = id;
    let mut base = None;
    let mut dark = None;
    let mut tinted_tab = None;

    for (key, value) in fields {
        match key.as_str() {
            "name" => match value.as_str() {
                Some(value) => name = value,
                None => problems.push(t!("config-not-string", name = key.as_str())),
            },
            "base" => match value.as_str() {
                Some(value) => {
                    base = BuiltIn::by_id(value);
                    if base.is_none() {
                        problems.push(t!("config-custom-theme-unknown-base", value = value));
                    }
                }
                None => problems.push(t!("config-not-string", name = key.as_str())),
            },
            "dark" | "tintedTab" => match value.as_bool() {
                Some(value) if key == "dark" => dark = Some(value),
                Some(value) => tinted_tab = Some(value),
                None => problems.push(t!("config-not-bool", name = key.as_str())),
            },
            "colors" => {}
            _ => problems.push(t!("config-unknown-key", key = key.as_str())),
        }
    }

    let dark = dark.unwrap_or_else(|| base.is_some_and(|base| base.tokens.dark));
    let base = base.unwrap_or_else(|| BuiltIn::default_for(dark));
    let mut tokens = base.tokens;
    let mut extra = SyntaxExtra::NONE;
    tokens.dark = dark;
    if let Some(tinted_tab) = tinted_tab {
        tokens.tinted_tab = tinted_tab;
    }
    if let Some(colors) = fields.get("colors") {
        apply_colors(&mut tokens, &mut extra, colors, &mut problems);
    }

    let palette = if dark == base.tokens.dark {
        base.build_with(tokens, extra)
    } else {
        Palette::build_with(tokens, extra)
    };
    Ok((
        UserTheme {
            id: id.to_owned(),
            name: name.to_owned(),
            dark,
            base: base.id,
            tokens,
            extra,
            palette,
        },
        problems,
    ))
}

fn apply_colors(
    tokens: &mut Tokens,
    extra: &mut SyntaxExtra,
    value: &Json,
    problems: &mut Vec<String>,
) {
    let Some(fields) = value.as_object() else {
        problems.push(t!("config-not-object", name = "colors"));
        return;
    };
    for (key, value) in fields {
        let path = format!("colors.{key}");
        match key.as_str() {
            "gutter" => apply_group(&mut tokens.gutter, GUTTER_KEYS, value, &path, problems),
            "git" => apply_group(&mut tokens.git, GIT_KEYS, value, &path, problems),
            "syntax" => apply_syntax(&mut tokens.syntax, extra, value, &path, problems),
            "ansi" => apply_group(&mut tokens.ansi, ANSI_KEYS, value, &path, problems),
            key => match color_mut(tokens, key) {
                Some(target) => apply_color(target, value, &path, problems),
                None => problems.push(t!("config-unknown-key", key = path)),
            },
        }
    }
}

/// 返回 [`COLOR_KEYS`] 中的键对应的颜色。
fn color_mut<'a>(tokens: &'a mut Tokens, key: &str) -> Option<&'a mut Color> {
    Some(match key {
        "frame" => &mut tokens.frame,
        "card" => &mut tokens.card,
        "popup" => &mut tokens.popup,
        "text" => &mut tokens.text,
        "textMuted" => &mut tokens.text_muted,
        "textDim" => &mut tokens.text_dim,
        "accent" => &mut tokens.accent,
        "accentFill" => &mut tokens.accent_fill,
        "selection" => &mut tokens.selection,
        "error" => &mut tokens.error,
        "warning" => &mut tokens.warning,
        _ => return None,
    })
}

/// 返回新建主题文件的内容：写出 `tokens` 和 `extra` 的全部颜色，用户改哪种就改哪一行。
///
/// `base` 是推算后做调整的内置主题；颜色都已写出，`base` 只保留该主题对配色的调整。
/// `extra` 是额外语法色的覆盖值，未覆盖的键写出回退后的颜色。
pub(super) fn theme_file(name: &str, base: &str, tokens: &Tokens, extra: SyntaxExtra) -> String {
    let mut tokens = *tokens;
    let hex = |color: Color| {
        let byte = |c: f32| (c.clamp(0.0, 1.0) * 255.0).round() as u8;
        let (r, g, b) = (byte(color.r), byte(color.g), byte(color.b));
        format!("\"#{r:02X}{g:02X}{b:02X}\"")
    };
    let group = |keys: &[&str], colors: &[Color]| {
        let lines: Vec<String> = keys
            .iter()
            .zip(colors)
            .map(|(key, &color)| format!("      \"{key}\": {}", hex(color)))
            .collect();
        format!("{{\n{}\n    }}", lines.join(",\n"))
    };
    let mut colors: Vec<String> = COLOR_KEYS
        .iter()
        .map(|key| {
            let color = *color_mut(&mut tokens, key).expect("键与颜色一一对应");
            format!("    \"{key}\": {}", hex(color))
        })
        .collect();
    for (key, keys, values) in [
        ("gutter", &GUTTER_KEYS[..], &tokens.gutter[..]),
        ("git", &GIT_KEYS[..], &tokens.git[..]),
    ] {
        colors.push(format!("    \"{key}\": {}", group(keys, values)));
    }
    let syntax_keys: Vec<&str> = SYNTAX_KEYS
        .iter()
        .copied()
        .chain(EXTRA_SYNTAX.iter().map(|entry| entry.key))
        .collect();
    let syntax_colors: Vec<Color> = tokens
        .syntax
        .iter()
        .copied()
        .chain(extra.resolve(&tokens.syntax))
        .collect();
    colors.push(format!(
        "    \"syntax\": {}",
        group(&syntax_keys, &syntax_colors)
    ));
    colors.push(format!("    \"ansi\": {}", group(&ANSI_KEYS, &tokens.ansi)));
    let lines = [
        "{".to_owned(),
        format!("  // {}", t!("settings-theme-file-hint")),
        format!("  \"name\": {},", Json::String(name.to_owned()).compact()),
        format!("  \"base\": \"{base}\","),
        format!("  \"dark\": {},", tokens.dark),
        format!("  \"tintedTab\": {},", tokens.tinted_tab),
        format!("  \"colors\": {{\n{}\n  }}", colors.join(",\n")),
        "}\n".to_owned(),
    ];
    lines.join("\n")
}

fn apply_syntax(
    syntax: &mut [Color; 10],
    extra: &mut SyntaxExtra,
    value: &Json,
    path: &str,
    problems: &mut Vec<String>,
) {
    let Some(fields) = value.as_object() else {
        problems.push(t!("config-not-object", name = path));
        return;
    };
    for (key, value) in fields {
        let path = format!("{path}.{key}");
        if let Some(index) = SYNTAX_KEYS.iter().position(|&name| name == key) {
            apply_color(&mut syntax[index], value, &path, problems);
        } else if let Some(index) = EXTRA_SYNTAX.iter().position(|entry| entry.key == key) {
            let target = extra.slot_mut(index).expect("键与颜色一一对应");
            apply_optional_color(target, value, &path, problems);
        } else {
            problems.push(t!("config-unknown-key", key = path));
        }
    }
}

fn apply_optional_color(
    target: &mut Option<Color>,
    value: &Json,
    path: &str,
    problems: &mut Vec<String>,
) {
    if let Some(color) = value.as_str().and_then(parse_color) {
        *target = Some(color);
    } else {
        problems.push(t!("config-custom-theme-invalid-color", name = path));
    }
}

fn apply_group<const N: usize>(
    targets: &mut [Color; N],
    names: [&str; N],
    value: &Json,
    path: &str,
    problems: &mut Vec<String>,
) {
    let Some(fields) = value.as_object() else {
        problems.push(t!("config-not-object", name = path));
        return;
    };
    for (key, value) in fields {
        let path = format!("{path}.{key}");
        if let Some(index) = names.iter().position(|&name| name == key) {
            apply_color(&mut targets[index], value, &path, problems);
        } else {
            problems.push(t!("config-unknown-key", key = path));
        }
    }
}

fn apply_color(target: &mut Color, value: &Json, path: &str, problems: &mut Vec<String>) {
    if let Some(color) = value.as_str().and_then(parse_color) {
        *target = color;
    } else {
        problems.push(t!("config-custom-theme-invalid-color", name = path));
    }
}

fn parse_color(text: &str) -> Option<Color> {
    let digits = text.strip_prefix('#')?;
    if !digits.bytes().all(|digit| digit.is_ascii_hexdigit()) {
        return None;
    }
    let hex = u32::from_str_radix(digits, 16).ok()?;
    let rgba = match digits.len() {
        3 | 4 => {
            let v = if digits.len() == 3 {
                (hex << 4) | 0xf
            } else {
                hex
            };
            let c = |shift: u32| ((v >> shift) & 0xf) * 17;
            (c(12) << 24) | (c(8) << 16) | (c(4) << 8) | c(0)
        }
        6 => (hex << 8) | 0xff,
        8 => hex,
        _ => return None,
    };
    Some(Color::hex(rgba >> 8).alpha((rgba & 0xff) as f32 / 255.0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::WINC_DAY;

    #[test]
    fn a_new_theme_file_reproduces_its_source_theme() {
        let themes = crate::theme::Themes::built_in();
        for entry in themes.list(false).iter().chain(themes.list(true)) {
            let text = entry.template("名称 \"引号\"");
            for key in SYNTAX_KEYS
                .iter()
                .copied()
                .chain(EXTRA_SYNTAX.iter().map(|entry| entry.key))
            {
                assert!(
                    text.contains(&format!("\"{key}\": ")),
                    "{}: {key}",
                    entry.id
                );
            }
            let (theme, problems) = parse_theme("copy", &text).unwrap();
            assert!(problems.is_empty(), "{}: {problems:?}", entry.id);
            assert_eq!(theme.name, "名称 \"引号\"");
            assert_eq!(theme.palette, *entry.palette, "{}", entry.id);
        }
    }

    #[test]
    fn ignored_settings_report_paths_and_leave_valid_overrides_in_place() {
        let text = r##"{
            "name": 42,
            "base": "unknown-theme",
            "dark": true,
            "tintedTab": "true",
            "extra": 1,
            "colors": {
                "extra": "#123",
                "accent": "#aBc",
                "accentFill": false,
                "gutter": [],
                "syntax": {"comment": "bad color", "extra": "#123"}
            }
        }"##;
        let (theme, problems) = parse_theme("my-theme", text).unwrap();
        let paths = [
            "name",
            "base",
            "tintedTab",
            "extra",
            "colors.extra",
            "colors.accentFill",
            "colors.gutter",
            "colors.syntax.comment",
            "colors.syntax.extra",
        ];
        assert_eq!(problems.len(), paths.len(), "{problems:?}");
        for path in paths {
            assert!(
                problems.iter().any(|problem| problem.contains(path)),
                "{path}: {problems:?}"
            );
        }
        assert_eq!(theme.name, "my-theme");
        assert!(theme.dark);
        let base = BuiltIn::by_id("winc-night").unwrap();
        assert_eq!(
            theme.palette,
            base.build_with(
                Tokens {
                    accent: Color::hex(0xAABBCC),
                    ..base.tokens
                },
                SyntaxExtra::NONE,
            )
        );
    }

    #[test]
    fn wrong_base_dark_and_colors_types_leave_defaults() {
        let (theme, problems) =
            parse_theme("my-theme", r#"{"base":42,"dark":"true","colors":[]}"#).unwrap();
        assert_eq!(problems.len(), 3, "{problems:?}");
        for path in ["base", "dark", "colors"] {
            assert!(problems.iter().any(|problem| problem.contains(path)));
        }
        assert!(!theme.dark);
        assert_eq!(theme.palette, WINC_DAY);
    }

    #[test]
    fn invalid_json_and_non_object_roots_fail() {
        assert!(parse_theme("my-theme", "{").is_err());
        assert!(parse_theme("my-theme", "[]").is_err());
    }

    #[test]
    fn comments_and_trailing_commas_are_accepted() {
        let text = r##"{
            // 显示名称
            "name": "My paper",
            "tintedTab": true,
            "colors": {"accent": "#123456",},
        }"##;
        let (theme, problems) = parse_theme("my-theme", text).unwrap();
        assert!(problems.is_empty());
        assert_eq!(theme.name, "My paper");
        let base = BuiltIn::by_id("winc-day").unwrap();
        assert_eq!(
            theme.palette,
            base.build_with(
                Tokens {
                    tinted_tab: true,
                    accent: Color::hex(0x123456),
                    ..base.tokens
                },
                SyntaxExtra::NONE,
            )
        );
    }

    #[test]
    fn colors_accept_three_four_six_or_eight_ascii_hex_digits() {
        for text in ["123456", "#+12345", "#12", "#12345", "#éABCD", "#12fg56"] {
            assert!(parse_color(text).is_none(), "{text}");
        }
        assert_eq!(parse_color("#AbC"), Some(Color::hex(0xAABBCC)));
        assert_eq!(parse_color("#aB12Ef"), Some(Color::hex(0xAB12EF)));
        assert_eq!(parse_color("#000").unwrap().a, 1.0);
        assert_eq!(
            parse_color("#AbC8"),
            Some(Color::hex(0xAABBCC).alpha(0x88 as f32 / 255.0))
        );
        assert_eq!(
            parse_color("#12345680"),
            Some(Color::hex(0x123456).alpha(0x80 as f32 / 255.0))
        );
    }

    #[test]
    fn extra_syntax_colors_override_independently_and_fall_back_to_base() {
        let text = r##"{
            "colors": {
                "syntax": {
                    "package": "#112233",
                    "variable": "#223344",
                    "global": "#334455",
                    "constant": "#445566",
                    "parameter": "#556677",
                    "enum": "#667788",
                    "operator": "#778899",
                    "receiver": "#8899AA",
                    "temporary": "#99AABB"
                }
            }
        }"##;
        let (theme, problems) = parse_theme("extra", text).unwrap();
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(theme.palette.syntax_package, Color::hex(0x112233));
        assert_eq!(theme.palette.syntax_variable, Color::hex(0x223344));
        assert_eq!(theme.palette.syntax_global, Color::hex(0x334455));
        assert_eq!(theme.palette.syntax_constant, Color::hex(0x445566));
        assert_eq!(theme.palette.syntax_parameter, Color::hex(0x556677));
        assert_eq!(theme.palette.syntax_enum, Color::hex(0x667788));
        assert_eq!(theme.palette.syntax_operator, Color::hex(0x778899));
        assert_eq!(theme.palette.syntax_receiver, Color::hex(0x8899AA));
        assert_eq!(theme.palette.syntax_temporary, Color::hex(0x99AABB));
        let base = BuiltIn::by_id("winc-day").unwrap();
        assert_eq!(theme.palette.syntax_keyword, base.palette.syntax_keyword);
        assert_eq!(theme.palette.syntax_property, base.palette.syntax_property);
        assert_eq!(theme.palette.syntax_text, base.palette.syntax_text);
    }
}
