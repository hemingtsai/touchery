//! Lua-configurable theme system.
//!
//! Themes live in `~/Library/Application Support/touchery/themes/*.lua`.
//! Each file returns a table with `light` and `dark` sub-tables (both modes
//! in one file); any color key that is missing falls back to the built-in
//! palette for the current system appearance. The palette is resolved at
//! render time from `cx.window_appearance()`, so light/dark switches are
//! picked up automatically on the next frame.

use crate::config::data_root;
use gpui::Hsla;
use mlua::{Lua, StdLib, Table};
use std::path::PathBuf;

// ---------------------------------------------------------------------------
// Palette
// ---------------------------------------------------------------------------

/// All themeable colors. Missing user overrides fall back to built-ins.
///
/// The names follow the Industrial Desktop token set used by zroutery. The
/// legacy Touchery keys (`card_bg`, `accent_info`, …) are still accepted when
/// parsing Lua files and are mapped to these fields, so existing user themes
/// keep working without an edit.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Palette {
    /// Page and control-panel plane.
    pub bg: Hsla,
    /// Launcher card and raised surfaces.
    pub surface: Hsla,
    /// Inputs' readonly fill, code blocks, quiet strips.
    pub surface_muted: Hsla,
    /// Hover tint for list rows and navigation.
    pub hover: Hsla,
    /// Flat selection tint.
    pub selected: Hsla,
    /// Structural rules: sidebar edge, header rule, control outlines.
    pub line: Hsla,
    /// Quiet row dividers and secondary rules.
    pub line_muted: Hsla,
    /// Primary ink.
    pub text: Hsla,
    /// Secondary ink.
    pub text_2: Hsla,
    /// Hints, timestamps, metadata.
    pub muted: Hsla,
    /// Links and text actions. Monochrome in the built-in theme.
    pub link: Hsla,
    /// The one loud action fill.
    pub primary: Hsla,
    pub primary_hover: Hsla,
    pub on_primary: Hsla,
    pub ok: Hsla,
    pub warn: Hsla,
    pub danger: Hsla,
}

/// Per-key optional overrides parsed from one Lua mode table.
#[derive(Debug, Clone, Default)]
pub struct PartialPalette {
    pub bg: Option<Hsla>,
    pub surface: Option<Hsla>,
    pub surface_muted: Option<Hsla>,
    pub hover: Option<Hsla>,
    pub selected: Option<Hsla>,
    pub line: Option<Hsla>,
    pub line_muted: Option<Hsla>,
    pub text: Option<Hsla>,
    pub text_2: Option<Hsla>,
    pub muted: Option<Hsla>,
    pub link: Option<Hsla>,
    pub primary: Option<Hsla>,
    pub primary_hover: Option<Hsla>,
    pub on_primary: Option<Hsla>,
    pub ok: Option<Hsla>,
    pub warn: Option<Hsla>,
    pub danger: Option<Hsla>,
}

impl PartialPalette {
    fn set(&mut self, key: &str, value: Hsla) {
        match key {
            // Canonical Industrial Desktop keys.
            "bg" => self.bg = Some(value),
            "surface" => self.surface = Some(value),
            "surface_muted" => self.surface_muted = Some(value),
            "hover" => self.hover = Some(value),
            "selected" => self.selected = Some(value),
            "line" => self.line = Some(value),
            "line_muted" => self.line_muted = Some(value),
            "text" => self.text = Some(value),
            "text_2" => self.text_2 = Some(value),
            "muted" => self.muted = Some(value),
            "link" => self.link = Some(value),
            "primary" => self.primary = Some(value),
            "primary_hover" => self.primary_hover = Some(value),
            "on_primary" => self.on_primary = Some(value),
            "ok" => self.ok = Some(value),
            "warn" => self.warn = Some(value),
            "danger" => self.danger = Some(value),
            // Legacy Touchery keys, kept as aliases.
            "card_bg" => self.surface = Some(value),
            "card_border" => self.line = Some(value),
            "panel_bg" => self.bg = Some(value),
            "row_bg" | "input_bg" => self.surface_muted = Some(value),
            "hover_bg" => self.hover = Some(value),
            "input_border" => self.line = Some(value),
            "text_primary" => self.text = Some(value),
            "text_secondary" => self.text_2 = Some(value),
            "accent_info" => self.link = Some(value),
            "accent_ok" => self.ok = Some(value),
            "accent_error" => self.danger = Some(value),
            _ => unreachable!("set() is only called for known keys"),
        }
    }

    /// Whether `key` is one of the themeable colors.
    fn accepts(key: &str) -> bool {
        matches!(
            key,
            "bg"
                | "surface"
                | "surface_muted"
                | "hover"
                | "selected"
                | "line"
                | "line_muted"
                | "text"
                | "text_2"
                | "muted"
                | "link"
                | "primary"
                | "primary_hover"
                | "on_primary"
                | "ok"
                | "warn"
                | "danger"
                // Legacy aliases.
                | "card_bg"
                | "card_border"
                | "panel_bg"
                | "row_bg"
                | "hover_bg"
                | "input_bg"
                | "input_border"
                | "text_primary"
                | "text_secondary"
                | "accent_info"
                | "accent_ok"
                | "accent_error"
        )
    }

    fn apply_to(&self, p: &mut Palette) {
        if let Some(v) = self.bg {
            p.bg = v;
        }
        if let Some(v) = self.surface {
            p.surface = v;
        }
        if let Some(v) = self.surface_muted {
            p.surface_muted = v;
        }
        if let Some(v) = self.hover {
            p.hover = v;
        }
        if let Some(v) = self.selected {
            p.selected = v;
        }
        if let Some(v) = self.line {
            p.line = v;
        }
        if let Some(v) = self.line_muted {
            p.line_muted = v;
        }
        if let Some(v) = self.text {
            p.text = v;
        }
        if let Some(v) = self.text_2 {
            p.text_2 = v;
        }
        if let Some(v) = self.muted {
            p.muted = v;
        }
        if let Some(v) = self.link {
            p.link = v;
        }
        if let Some(v) = self.primary {
            p.primary = v;
        }
        if let Some(v) = self.primary_hover {
            p.primary_hover = v;
        }
        if let Some(v) = self.on_primary {
            p.on_primary = v;
        }
        if let Some(v) = self.ok {
            p.ok = v;
        }
        if let Some(v) = self.warn {
            p.warn = v;
        }
        if let Some(v) = self.danger {
            p.danger = v;
        }
    }

    fn is_empty(&self) -> bool {
        self.bg.is_none()
            && self.surface.is_none()
            && self.surface_muted.is_none()
            && self.hover.is_none()
            && self.selected.is_none()
            && self.line.is_none()
            && self.line_muted.is_none()
            && self.text.is_none()
            && self.text_2.is_none()
            && self.muted.is_none()
            && self.link.is_none()
            && self.primary.is_none()
            && self.primary_hover.is_none()
            && self.on_primary.is_none()
            && self.ok.is_none()
            && self.warn.is_none()
            && self.danger.is_none()
    }
}

fn builtin_dark() -> Palette {
    Palette {
        bg: gpui::rgba(0x111111_ff).into(),
        surface: gpui::rgba(0x111111_ff).into(),
        surface_muted: gpui::rgba(0x1a1a1a_ff).into(),
        hover: gpui::rgba(0x1a1a1a_ff).into(),
        selected: gpui::rgba(0x242424_ff).into(),
        line: gpui::rgba(0x333333_ff).into(),
        line_muted: gpui::rgba(0x2a2a2a_ff).into(),
        text: gpui::rgba(0xe0e0e0_ff).into(),
        text_2: gpui::rgba(0x888888_ff).into(),
        muted: gpui::rgba(0x8a8a8a_ff).into(),
        link: gpui::rgba(0xe0e0e0_ff).into(),
        primary: gpui::rgba(0xffffff_ff).into(),
        primary_hover: gpui::rgba(0xcccccc_ff).into(),
        on_primary: gpui::rgba(0x000000_ff).into(),
        ok: gpui::rgba(0x57b377_ff).into(),
        warn: gpui::rgba(0xd19a3d_ff).into(),
        danger: gpui::rgba(0xe0655a_ff).into(),
    }
}

fn builtin_light() -> Palette {
    Palette {
        bg: gpui::rgba(0xffffff_ff).into(),
        surface: gpui::rgba(0xffffff_ff).into(),
        surface_muted: gpui::rgba(0xf5f5f5_ff).into(),
        hover: gpui::rgba(0xf5f5f5_ff).into(),
        selected: gpui::rgba(0xebebeb_ff).into(),
        line: gpui::rgba(0x000000_ff).into(),
        line_muted: gpui::rgba(0xd4d4d4_ff).into(),
        text: gpui::rgba(0x000000_ff).into(),
        text_2: gpui::rgba(0x555555_ff).into(),
        muted: gpui::rgba(0x767676_ff).into(),
        link: gpui::rgba(0x000000_ff).into(),
        primary: gpui::rgba(0x000000_ff).into(),
        primary_hover: gpui::rgba(0x333333_ff).into(),
        on_primary: gpui::rgba(0xffffff_ff).into(),
        ok: gpui::rgba(0x1f6b3a_ff).into(),
        warn: gpui::rgba(0x8a5a00_ff).into(),
        danger: gpui::rgba(0xb42318_ff).into(),
    }
}

// ---------------------------------------------------------------------------
// gpui-component theme bridge
// ---------------------------------------------------------------------------

fn color_hex(color: Hsla) -> gpui::SharedString {
    let rgba: gpui::Rgba = color.into();
    let channel = |value: f32| (value.clamp(0.0, 1.0) * 255.0).round() as u8;
    format!(
        "#{:02x}{:02x}{:02x}{:02x}",
        channel(rgba.r),
        channel(rgba.g),
        channel(rgba.b),
        channel(rgba.a)
    )
    .into()
}

fn apply_component_colors(colors: &mut gpui_component::theme::ThemeConfigColors, p: &Palette) {
    fn set(slot: &mut Option<gpui::SharedString>, color: Hsla) {
        *slot = Some(color_hex(color));
    }

    let transparent: gpui::SharedString = "#00000000".into();

    // Keep the window root transparent across appearance switches: the
    // launcher paints its own floating card, and the control panel paints its
    // own opaque page. Sharing the page colour here would fill the launcher's
    // transparent window rectangle after a light/dark switch.
    colors.background = Some(transparent.clone());
    set(&mut colors.foreground, p.text);
    set(&mut colors.border, p.line);
    set(&mut colors.input, p.line);
    set(&mut colors.caret, p.text);
    set(&mut colors.ring, p.text);
    set(&mut colors.muted, p.surface_muted);
    set(&mut colors.muted_foreground, p.muted);

    set(&mut colors.primary, p.primary);
    set(&mut colors.primary_hover, p.primary_hover);
    set(&mut colors.primary_active, p.primary_hover);
    set(&mut colors.primary_foreground, p.on_primary);
    set(&mut colors.secondary, p.surface);
    set(&mut colors.secondary_hover, p.hover);
    set(&mut colors.secondary_active, p.selected);
    set(&mut colors.secondary_foreground, p.text);
    set(&mut colors.accent, p.surface_muted);
    set(&mut colors.accent_foreground, p.text);

    set(&mut colors.list, p.surface);
    set(&mut colors.list_active, p.selected);
    colors.list_active_border = Some(transparent.clone());
    set(&mut colors.list_hover, p.hover);
    set(&mut colors.list_even, p.surface);
    set(&mut colors.list_head, p.surface_muted);
    set(&mut colors.selection, p.selected);

    set(&mut colors.link, p.link);
    set(&mut colors.link_hover, p.link);
    set(&mut colors.link_active, p.link);
    set(&mut colors.popover, p.surface);
    set(&mut colors.popover_foreground, p.text);

    set(&mut colors.switch, p.line_muted);
    set(&mut colors.switch_thumb, p.on_primary);
    set(&mut colors.slider_bar, p.primary);
    set(&mut colors.slider_thumb, p.primary);
    set(&mut colors.progress_bar, p.selected);
    set(&mut colors.scrollbar, p.bg);
    set(&mut colors.scrollbar_thumb, p.line_muted);
    set(&mut colors.scrollbar_thumb_hover, p.muted);

    set(&mut colors.success, p.ok);
    set(&mut colors.success_foreground, p.on_primary);
    set(&mut colors.success_hover, p.primary_hover);
    set(&mut colors.success_active, p.primary_hover);
    set(&mut colors.danger, p.danger);
    set(&mut colors.danger_foreground, p.on_primary);
    set(&mut colors.danger_hover, p.danger);
    set(&mut colors.danger_active, p.danger);
    set(&mut colors.warning, p.warn);
    set(&mut colors.warning_foreground, p.on_primary);
    set(&mut colors.warning_hover, p.warn);
    set(&mut colors.warning_active, p.warn);
    set(&mut colors.info, p.link);
    set(&mut colors.info_foreground, p.on_primary);
    set(&mut colors.info_hover, p.primary_hover);
    set(&mut colors.info_active, p.primary_hover);

    set(&mut colors.table, p.surface);
    set(&mut colors.table_head, p.surface_muted);
    set(&mut colors.table_head_foreground, p.muted);
    set(&mut colors.table_row_border, p.line_muted);
    set(&mut colors.table_hover, p.hover);
    set(&mut colors.table_active, p.selected);
    colors.table_active_border = Some(transparent.clone());
    set(&mut colors.table_even, p.surface);
    set(&mut colors.tab, p.surface);
    set(&mut colors.tab_active, p.selected);
    set(&mut colors.tab_active_foreground, p.text);
    set(&mut colors.tab_foreground, p.text_2);
    set(&mut colors.tab_bar, p.surface);
    set(&mut colors.tab_bar_segmented, p.surface_muted);

    set(&mut colors.sidebar, p.bg);
    set(&mut colors.sidebar_foreground, p.text_2);
    set(&mut colors.sidebar_border, p.line);
    set(&mut colors.sidebar_accent, p.selected);
    set(&mut colors.sidebar_accent_foreground, p.text);
    set(&mut colors.sidebar_primary, p.primary);
    set(&mut colors.sidebar_primary_foreground, p.on_primary);
    set(&mut colors.skeleton, p.surface_muted);
    set(&mut colors.title_bar, p.surface);
    set(&mut colors.title_bar_border, p.line);
    set(&mut colors.tiles, p.surface);
    set(&mut colors.window_border, p.line);
    set(&mut colors.accordion, p.surface);
    set(&mut colors.accordion_hover, p.hover);
    set(&mut colors.group_box, p.surface);
    set(&mut colors.group_box_foreground, p.text);
    set(&mut colors.group_box_title_foreground, p.text);
    set(&mut colors.description_list_label, p.surface_muted);
    set(&mut colors.description_list_label_foreground, p.muted);
    set(&mut colors.drag_border, p.line);
    set(&mut colors.drop_target, p.selected);
    set(&mut colors.chart_1, p.text);
    set(&mut colors.chart_2, p.text);
    set(&mut colors.chart_3, p.text);
    set(&mut colors.chart_4, p.text);
    set(&mut colors.chart_5, p.text);
    set(&mut colors.bullish, p.ok);
    set(&mut colors.bearish, p.danger);
}

fn apply_component_config(config: &mut gpui_component::theme::ThemeConfig, palette: &Palette) {
    config.font_family = Some("Noto Serif SC".into());
    config.mono_font_family = Some("Menlo".into());
    config.font_size = Some(14.0);
    config.mono_font_size = Some(13.0);
    config.radius = Some(0);
    config.radius_lg = Some(0);
    config.shadow = Some(false);
    apply_component_colors(&mut config.colors, palette);
}

/// Make gpui-component's built-in controls (buttons, switches, sliders, inputs
/// and lists) obey the same Industrial Desktop tokens as the hand-built UI.
///
/// It patches both appearance configs so a later light/dark switch cannot
/// silently restore the stock rounded, shadowed component theme.
pub fn configure_gpui_components(cx: &mut gpui::App) {
    use gpui_component::theme::Theme;
    use std::rc::Rc;

    let mut light = (*Theme::global(cx).light_theme).clone();
    let mut dark = (*Theme::global(cx).dark_theme).clone();
    apply_component_config(&mut light, &builtin_light());
    apply_component_config(&mut dark, &builtin_dark());
    light.name = "Industrial Desktop Light".into();
    dark.name = "Industrial Desktop Dark".into();

    let theme = Theme::global_mut(cx);
    theme.light_theme = Rc::new(light);
    theme.dark_theme = Rc::new(dark);
    let active = if theme.is_dark() {
        theme.dark_theme.clone()
    } else {
        theme.light_theme.clone()
    };
    theme.apply_config(&active);
}

// ---------------------------------------------------------------------------
// Theme files
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct UserTheme {
    /// File stem; used as the config key.
    pub stem: String,
    /// Optional display name from the Lua table (`name` field).
    pub name: String,
    pub light: PartialPalette,
    pub dark: PartialPalette,
}

/// Config value / file stem reserved for the built-in palette. A user theme
/// file with this stem would be selectable but could never stay active
/// (`init` reads the value back as "no user theme"), and its settings row id
/// would collide with the built-in row.
pub const BUILTIN_STEM: &str = "builtin";

impl UserTheme {
    pub fn display_name(&self) -> &str {
        if self.name.is_empty() {
            &self.stem
        } else {
            &self.name
        }
    }
}

pub fn themes_dir() -> Option<PathBuf> {
    data_root().map(|root| root.join("themes"))
}

/// Parse "#rgb", "#rrggbb" or "#rrggbbaa" into an Hsla.
fn parse_hex(s: &str) -> anyhow::Result<Hsla> {
    let s = s.trim().trim_start_matches('#');
    let value: u64 =
        u64::from_str_radix(s, 16).map_err(|_| anyhow::anyhow!("invalid hex color: #{s}"))?;
    // gpui rgba() takes 0xRRGGBBAA.
    let rgba: u32 = match s.len() {
        3 => {
            let expand = |n: u64| (n << 4) | n;
            let r = expand((value >> 8) & 0xf);
            let g = expand((value >> 4) & 0xf);
            let b = expand(value & 0xf);
            (((r << 24) | (g << 16) | (b << 8)) as u32) | 0xff
        }
        6 => ((value as u32) << 8) | 0xff,
        8 => value as u32,
        _ => anyhow::bail!("unsupported hex color length: #{s} (use #rgb/#rrggbb/#rrggbbaa)"),
    };
    Ok(gpui::rgba(rgba).into())
}

/// Parse one `light`/`dark` table. Unknown keys and invalid values are logged
/// and skipped: the documented contract is that one bad entry never discards
/// the other keys, let alone the whole theme.
fn parse_mode_table(table: &Table, stem: &str, mode: &str) -> PartialPalette {
    let mut partial = PartialPalette::default();
    for pair in table.pairs::<mlua::Value, mlua::Value>() {
        let (key, value) = match pair {
            Ok(pair) => pair,
            Err(e) => {
                eprintln!("[theme:{stem}] cannot iterate the `{mode}` table: {e}");
                break;
            }
        };
        let mlua::Value::String(key) = key else {
            eprintln!("[theme:{stem}] ignoring a non-string key in `{mode}`");
            continue;
        };
        let key = key.to_string_lossy();
        if !PartialPalette::accepts(&key) {
            eprintln!("[theme:{stem}] ignoring unknown color key `{key}`");
            continue;
        }
        let mlua::Value::String(raw) = value else {
            eprintln!("[theme:{stem}] ignoring {mode}.{key}: expected a '#rrggbb' string");
            continue;
        };
        match parse_hex(&raw.to_string_lossy()) {
            Ok(value) => partial.set(&key, value),
            Err(e) => eprintln!("[theme:{stem}] ignoring {mode}.{key}: {e}"),
        }
    }
    partial
}

/// Load one theme file. The chunk must `return { name?, light?, dark? }`.
pub fn load_theme_file(path: &std::path::Path) -> anyhow::Result<UserTheme> {
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .ok_or_else(|| anyhow::anyhow!("no file stem"))?;
    if stem == BUILTIN_STEM {
        anyhow::bail!("`{BUILTIN_STEM}` is reserved for the built-in theme; rename the file");
    }
    let source = std::fs::read_to_string(path)?;

    let lua = Lua::new_with(
        StdLib::TABLE | StdLib::STRING | StdLib::MATH | StdLib::JIT,
        Default::default(),
    )?;
    // Themes are arbitrary Lua too: a runaway chunk used to hang startup
    // before the tray or the global hotkey existed. Bound it like plugins.
    crate::lua_budget::disable_jit(&lua);
    let table: Table =
        crate::lua_budget::with_budget(&lua, || lua.load(&source).set_name(stem.clone()).eval())
            .map_err(|e| anyhow::anyhow!("chunk must return a theme table: {e}"))?;

    let name: Option<String> = table.get("name").ok();
    let mut theme = UserTheme {
        stem,
        name: name.unwrap_or_default(),
        light: PartialPalette::default(),
        dark: PartialPalette::default(),
    };

    for (mode_key, target) in [("light", &mut theme.light), ("dark", &mut theme.dark)] {
        match table.get::<Option<Table>>(mode_key)? {
            Some(t) => *target = parse_mode_table(&t, &theme.stem, mode_key),
            None => eprintln!(
                "[theme:{}] no `{mode_key}` table; falling back to built-in",
                theme.stem
            ),
        }
    }

    Ok(theme)
}

// ---------------------------------------------------------------------------
// Global state + resolution
// ---------------------------------------------------------------------------

pub struct ThemeState {
    pub user_themes: Vec<UserTheme>,
    pub active_stem: Option<String>,
}

impl gpui::Global for ThemeState {}

/// Scan the themes directory and build the global state; validates the
/// configured active theme against what was actually loaded.
pub fn init(cx: &mut gpui::App) {
    let active_from_config = crate::config::Config::load().theme;
    let mut user_themes = Vec::new();

    if let Some(dir) = themes_dir() {
        if let Ok(entries) = std::fs::read_dir(&dir) {
            let mut paths: Vec<PathBuf> = entries
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|ext| ext == "lua"))
                .collect();
            paths.sort();

            for path in paths {
                match load_theme_file(&path) {
                    Ok(theme) => {
                        if theme.light.is_empty() && theme.dark.is_empty() {
                            eprintln!("[theme:{}] defines no colors; skipped", theme.stem);
                            continue;
                        }
                        user_themes.push(theme);
                    }
                    Err(e) => eprintln!("[theme] failed to load {}: {e:#}", path.display()),
                }
            }
        }
    }

    let active_stem = match active_from_config {
        stem if stem == BUILTIN_STEM => None,
        stem => user_themes.iter().any(|t| &t.stem == &stem).then_some(stem),
    };

    cx.set_global(ThemeState {
        user_themes,
        active_stem,
    });
}

/// Resolve the effective palette for the current system appearance at this
/// instant. Called from render, so light/dark switches are honored on the
/// next frame without any explicit subscription.
pub fn palette(cx: &gpui::App) -> Palette {
    use gpui::WindowAppearance::{Dark, VibrantDark};

    let dark = matches!(cx.window_appearance(), Dark | VibrantDark);

    let mut palette = if dark {
        builtin_dark()
    } else {
        builtin_light()
    };

    let state = cx.global::<ThemeState>();
    if let Some(active) = &state.active_stem {
        if let Some(theme) = state.user_themes.iter().find(|t| &t.stem == active) {
            let partial = if dark { &theme.dark } else { &theme.light };
            partial.apply_to(&mut palette);
        }
    }
    palette
}

/// Switch the active theme by stem (`None` = built-in); persists to config.
pub fn set_active(cx: &mut gpui::App, stem: Option<String>) -> anyhow::Result<()> {
    let previous_stem;
    {
        let state = cx.global_mut::<ThemeState>();
        if let Some(stem) = &stem {
            if stem == BUILTIN_STEM {
                anyhow::bail!("`{BUILTIN_STEM}` is reserved for the built-in theme");
            }
            if !state.user_themes.iter().any(|t| &t.stem == stem) {
                anyhow::bail!("unknown theme: {stem}");
            }
        }
        previous_stem = state.active_stem.clone();
        state.active_stem = stem.clone();
    }
    let result = crate::config::modify(|config| {
        config.theme = stem.unwrap_or_else(|| BUILTIN_STEM.to_string());
    });
    if let Err(e) = result {
        // Rollback global state on save failure.
        let state = cx.global_mut::<ThemeState>();
        state.active_stem = previous_stem;
        return Err(e.into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_parsing() {
        let white = parse_hex("#ffffff").unwrap();
        assert_eq!(white, gpui::rgba(0xffffff_ff).into());

        let translucent = parse_hex("#1a1a1ef0").unwrap();
        assert_eq!(translucent, gpui::rgba(0x1a1a1e_f0).into());

        let short = parse_hex("#abc").unwrap();
        assert_eq!(short, gpui::rgba(0xaabbcc_ff).into());
    }

    #[test]
    fn lua_theme_loading() {
        let dir = std::env::temp_dir().join("touchery-theme-test");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("sample.lua");
        std::fs::write(
            &path,
            r##"
            return {
                name = "Sample",
                light = { card_bg = "#f5f5f8", accent_error = "#c00" },
                -- no dark table: full fallback
            }
            "##,
        )
        .unwrap();

        let theme = load_theme_file(&path).unwrap();
        assert_eq!(theme.stem, "sample");
        assert_eq!(theme.name, "Sample");
        assert!(theme.light.surface.is_some());
        assert!(theme.light.danger.is_some());
        assert!(theme.light.text.is_none()); // falls back
        assert!(theme.dark.is_empty()); // whole-mode fallback
    }

    #[test]
    fn canonical_industrial_keys_parse() {
        let dir = std::env::temp_dir().join("touchery-theme-industrial-test");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("industrial.lua");
        std::fs::write(
            &path,
            r##"
            return {
                light = {
                    bg = "#111111",
                    surface = "#222222",
                    surface_muted = "#333333",
                    hover = "#444444",
                    selected = "#555555",
                    line = "#666666",
                    line_muted = "#777777",
                    text = "#888888",
                    text_2 = "#999999",
                    muted = "#aaaaaa",
                    link = "#bbbbbb",
                    primary = "#cccccc",
                    primary_hover = "#dddddd",
                    on_primary = "#eeeeee",
                    ok = "#112233",
                    warn = "#445566",
                    danger = "#778899",
                },
            }
            "##,
        )
        .unwrap();

        let theme = load_theme_file(&path).unwrap();
        let partial = &theme.light;
        assert_eq!(partial.bg, Some(parse_hex("#111111").unwrap()));
        assert_eq!(partial.selected, Some(parse_hex("#555555").unwrap()));
        assert_eq!(partial.line_muted, Some(parse_hex("#777777").unwrap()));
        assert_eq!(partial.primary, Some(parse_hex("#cccccc").unwrap()));
        assert_eq!(partial.on_primary, Some(parse_hex("#eeeeee").unwrap()));
        assert_eq!(partial.warn, Some(parse_hex("#445566").unwrap()));
        assert!(!partial.is_empty());
        assert!(theme.dark.is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn invalid_entries_do_not_discard_the_rest_of_the_theme() {
        let dir = std::env::temp_dir().join("touchery-theme-tolerance-test");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("tolerant.lua");
        std::fs::write(
            &path,
            r##"
            return {
                light = {
                    card_bg = "#123456",
                    text_primary = "bad-color",
                    not_a_color_key = "#ffffff",
                    accent_ok = 42,
                },
            }
            "##,
        )
        .unwrap();

        let theme = load_theme_file(&path).unwrap();
        assert_eq!(
            theme.light.surface,
            Some(parse_hex("#123456").unwrap()),
            "valid colors must survive neighbouring mistakes"
        );
        assert!(theme.light.text.is_none());
        assert!(theme.light.ok.is_none());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn runaway_theme_is_rejected_without_hanging() {
        let dir = std::env::temp_dir().join("touchery-theme-runaway-test");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("runaway.lua");
        std::fs::write(&path, "while true do end").unwrap();

        let started = std::time::Instant::now();
        let err = load_theme_file(&path).unwrap_err().to_string();
        assert!(
            started.elapsed() < std::time::Duration::from_secs(5),
            "theme loading must not hang startup"
        );
        assert!(err.contains("theme table"), "unexpected error: {err}");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reserved_builtin_stem_is_rejected() {
        let dir = std::env::temp_dir().join("touchery-theme-reserved-test");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("builtin.lua");
        std::fs::write(&path, r##"return { light = { card_bg = "#123456" } }"##).unwrap();

        let err = load_theme_file(&path).unwrap_err().to_string();
        assert!(err.contains("reserved"), "unexpected error: {err}");

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn resolution_fallback() {
        let mut cx_test_theme = UserTheme {
            stem: "t".into(),
            name: String::new(),
            light: PartialPalette {
                surface: Some(parse_hex("#010203").unwrap()),
                ..Default::default()
            },
            dark: PartialPalette::default(),
        };
        let _ = &mut cx_test_theme;

        let mut palette = builtin_light();
        cx_test_theme.light.apply_to(&mut palette);
        // overridden
        assert_eq!(palette.surface, parse_hex("#010203").unwrap());
        // untouched keys keep builtin values
        assert_eq!(palette.text, builtin_light().text);
    }
}
