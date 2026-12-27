use std::fs;
use std::path::PathBuf;

use eframe::egui::{self, Color32, Rounding, Stroke, Vec2};
use serde::{Deserialize, Serialize};

use crate::config::AppConfig;

#[allow(dead_code)]
pub(crate) const DEFAULT_THEME_NAME: &str = "Midnight Studio";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ThemeColors {
    /// Main window title bar and outer frame background
    #[serde(default = "def_chrome_bg")]
    pub(crate) chrome_bg: [u8; 3],
    /// Secondary panels, toolbars, buttons, and cards
    #[serde(default = "def_chrome_surface")]
    pub(crate) chrome_surface: [u8; 3],
    /// Structural borders and dividers
    #[serde(default = "def_chrome_border")]
    pub(crate) chrome_border: [u8; 3],
    /// Primary text on chrome surfaces
    #[serde(default = "def_chrome_text")]
    pub(crate) chrome_text: [u8; 3],
    /// Primary interactive accent color (active tabs, checkboxes, sliders, focus)
    #[serde(default = "def_accent")]
    pub(crate) accent: [u8; 3],
    /// Mixer console backdrop behind channel strips
    #[serde(default = "def_console_bg")]
    pub(crate) console_bg: [u8; 3],
    /// Individual mixer channel strip background
    #[serde(default = "def_strip_bg")]
    pub(crate) strip_bg: [u8; 3],
    /// Channel strip border stroke
    #[serde(default = "def_strip_border")]
    pub(crate) strip_border: [u8; 3],
    /// Text drawn on channel strips and transport deck
    #[serde(default = "def_strip_text")]
    pub(crate) strip_text: [u8; 3],
    /// SoundFont channel header box
    #[serde(default = "def_ch_header_bg")]
    pub(crate) ch_header_bg: [u8; 3],
    /// VSTi channel header box
    #[serde(default = "def_vsti_header_bg")]
    pub(crate) vsti_header_bg: [u8; 3],
    /// LCD display backdrop (MIDI player / preset displays)
    #[serde(default = "def_lcd_bg")]
    pub(crate) lcd_bg: [u8; 3],
    /// LCD readout text color
    #[serde(default = "def_lcd_text")]
    pub(crate) lcd_text: [u8; 3],
    /// Active LED / note activity indicator color
    #[serde(default = "def_led_active")]
    pub(crate) led_active: [u8; 3],
    /// Workspace backdrop for SF Explorer, MIDI Player, and Config tabs
    #[serde(default = "def_panel_bg")]
    pub(crate) panel_bg: [u8; 3],
}

fn def_chrome_bg() -> [u8; 3] {
    [22, 25, 32]
}
fn def_chrome_surface() -> [u8; 3] {
    [38, 43, 54]
}
fn def_chrome_border() -> [u8; 3] {
    [60, 53, 65]
}
fn def_chrome_text() -> [u8; 3] {
    [241, 245, 249]
}
fn def_accent() -> [u8; 3] {
    [109, 134, 167]
}
fn def_console_bg() -> [u8; 3] {
    [20, 22, 26]
}
fn def_strip_bg() -> [u8; 3] {
    [109, 115, 129]
}
fn def_strip_border() -> [u8; 3] {
    [47, 54, 68]
}
fn def_strip_text() -> [u8; 3] {
    [235, 240, 248]
}
fn def_ch_header_bg() -> [u8; 3] {
    [18, 46, 66]
}
fn def_vsti_header_bg() -> [u8; 3] {
    [48, 30, 82]
}
fn def_lcd_bg() -> [u8; 3] {
    [11, 22, 32]
}
fn def_lcd_text() -> [u8; 3] {
    [255, 227, 255]
}
fn def_led_active() -> [u8; 3] {
    [232, 200, 249]
}
fn def_panel_bg() -> [u8; 3] {
    [18, 22, 30]
}

impl Default for ThemeColors {
    fn default() -> Self {
        Self {
            chrome_bg: def_chrome_bg(),
            chrome_surface: def_chrome_surface(),
            chrome_border: def_chrome_border(),
            chrome_text: def_chrome_text(),
            accent: def_accent(),
            console_bg: def_console_bg(),
            strip_bg: def_strip_bg(),
            strip_border: def_strip_border(),
            strip_text: def_strip_text(),
            ch_header_bg: def_ch_header_bg(),
            vsti_header_bg: def_vsti_header_bg(),
            lcd_bg: def_lcd_bg(),
            lcd_text: def_lcd_text(),
            led_active: def_led_active(),
            panel_bg: def_panel_bg(),
        }
    }
}

impl ThemeColors {
    pub(crate) fn c(rgb: [u8; 3]) -> Color32 {
        Color32::from_rgb(rgb[0], rgb[1], rgb[2])
    }

    #[allow(dead_code)]
    pub(crate) fn ca(rgb: [u8; 3], alpha: u8) -> Color32 {
        Color32::from_rgba_unmultiplied(rgb[0], rgb[1], rgb[2], alpha)
    }

    pub(crate) fn luminance(rgb: [u8; 3]) -> f32 {
        (0.2126 * (rgb[0] as f32) + 0.7152 * (rgb[1] as f32) + 0.0722 * (rgb[2] as f32)) / 255.0
    }

    fn srgb_channel_linear(c: u8) -> f32 {
        let v = (c as f32) / 255.0;
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    }

    pub(crate) fn relative_luminance(rgb: [u8; 3]) -> f32 {
        0.2126 * Self::srgb_channel_linear(rgb[0])
            + 0.7152 * Self::srgb_channel_linear(rgb[1])
            + 0.0722 * Self::srgb_channel_linear(rgb[2])
    }

    #[allow(dead_code)]
    pub(crate) fn contrast_ratio(a: [u8; 3], b: [u8; 3]) -> f32 {
        let la = Self::relative_luminance(a);
        let lb = Self::relative_luminance(b);
        let (hi, lo) = if la >= lb { (la, lb) } else { (lb, la) };
        (hi + 0.05) / (lo + 0.05)
    }

    pub(crate) fn lerp_rgb(a: [u8; 3], b: [u8; 3], t: f32) -> [u8; 3] {
        let t = t.clamp(0.0, 1.0);
        [
            (a[0] as f32 + (b[0] as f32 - a[0] as f32) * t)
                .round()
                .clamp(0.0, 255.0) as u8,
            (a[1] as f32 + (b[1] as f32 - a[1] as f32) * t)
                .round()
                .clamp(0.0, 255.0) as u8,
            (a[2] as f32 + (b[2] as f32 - a[2] as f32) * t)
                .round()
                .clamp(0.0, 255.0) as u8,
        ]
    }

    pub(crate) fn contrast_fg(bg: [u8; 3]) -> Color32 {
        if Self::relative_luminance(bg) > 0.36 {
            Color32::from_rgb(15, 23, 42)
        } else {
            Color32::from_rgb(248, 250, 252)
        }
    }

    pub(crate) fn is_light_rgb(rgb: [u8; 3]) -> bool {
        Self::luminance(rgb) > 0.52
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Theme {
    pub(crate) name: String,
    #[serde(default)]
    pub(crate) built_in: bool,
    #[serde(default)]
    pub(crate) colors: ThemeColors,
}

impl Default for Theme {
    fn default() -> Self {
        Self::midnight_studio()
    }
}

impl Theme {
    /// Default built-in "Midnight Studio" theme using the customized rSynth palette.
    pub(crate) fn midnight_studio() -> Self {
        Self {
            name: "Midnight Studio".to_string(),
            built_in: true,
            colors: ThemeColors {
                chrome_bg: [22, 25, 32],
                chrome_surface: [38, 43, 54],
                chrome_border: [60, 53, 65],
                chrome_text: [241, 245, 249],
                accent: [109, 134, 167],
                console_bg: [20, 22, 26],
                strip_bg: [109, 115, 129],
                strip_border: [47, 54, 68],
                strip_text: [235, 240, 248],
                ch_header_bg: [18, 46, 66],
                vsti_header_bg: [48, 30, 82],
                lcd_bg: [11, 22, 32],
                lcd_text: [255, 227, 255],
                led_active: [232, 200, 249],
                panel_bg: [18, 22, 30],
            },
        }
    }

    /// Preserves the classic rSynth look (dark chrome + light studio mixer strips).
    pub(crate) fn rsynth_classic() -> Self {
        Self {
            name: "rSynth Classic".to_string(),
            built_in: true,
            colors: ThemeColors {
                chrome_bg: [32, 35, 42],
                chrome_surface: [48, 52, 62],
                chrome_border: [68, 74, 86],
                chrome_text: [238, 242, 248],
                accent: [36, 118, 178],
                console_bg: [122, 126, 134],
                strip_bg: [150, 154, 162],
                strip_border: [92, 97, 106],
                strip_text: [24, 28, 34],
                ch_header_bg: [18, 52, 64],
                vsti_header_bg: [44, 28, 72],
                lcd_bg: [12, 42, 54],
                lcd_text: [90, 228, 245],
                led_active: [55, 245, 145],
                panel_bg: [30, 34, 42],
            },
        }
    }

    /// Rabit-inspired obsidian theme with signature magenta accent.
    pub(crate) fn rabit_magenta() -> Self {
        Self {
            name: "Rabit Magenta".to_string(),
            built_in: true,
            colors: ThemeColors {
                chrome_bg: [20, 18, 26],
                chrome_surface: [30, 27, 40],
                chrome_border: [54, 46, 70],
                chrome_text: [244, 242, 250],
                accent: [224, 40, 192],
                console_bg: [14, 13, 20],
                strip_bg: [26, 23, 36],
                strip_border: [52, 44, 68],
                strip_text: [238, 235, 246],
                ch_header_bg: [32, 24, 58],
                vsti_header_bg: [62, 20, 68],
                lcd_bg: [14, 10, 24],
                lcd_text: [245, 110, 210],
                led_active: [245, 40, 175],
                panel_bg: [16, 15, 24],
            },
        }
    }

    /// Clean daylight theme for bright studios.
    pub(crate) fn classic_light() -> Self {
        Self {
            name: "Classic Light".to_string(),
            built_in: true,
            colors: ThemeColors {
                chrome_bg: [228, 232, 240],
                chrome_surface: [243, 245, 249],
                chrome_border: [194, 202, 216],
                chrome_text: [24, 30, 42],
                accent: [37, 99, 235],
                console_bg: [214, 220, 230],
                strip_bg: [240, 243, 248],
                strip_border: [182, 192, 208],
                strip_text: [24, 30, 42],
                ch_header_bg: [24, 58, 76],
                vsti_header_bg: [64, 42, 108],
                lcd_bg: [18, 42, 54],
                lcd_text: [100, 235, 225],
                led_active: [16, 185, 129],
                panel_bg: [234, 238, 244],
            },
        }
    }

    pub(crate) fn builtin_themes() -> Vec<Self> {
        vec![
            Self::midnight_studio(),
            Self::rsynth_classic(),
            Self::rabit_magenta(),
            Self::classic_light(),
        ]
    }

    pub(crate) fn themes_dir() -> PathBuf {
        let dir = AppConfig::data_dir().join("themes");
        let _ = fs::create_dir_all(&dir);
        dir
    }

    pub(crate) fn sanitize_filename(name: &str) -> String {
        let mut out = String::with_capacity(name.len());
        for ch in name.chars() {
            if ch.is_ascii_alphanumeric() || ch == ' ' || ch == '-' || ch == '_' {
                out.push(ch);
            } else {
                out.push('_');
            }
        }
        let trimmed = out.trim().trim_matches('.').to_string();
        if trimmed.is_empty() {
            "Custom Theme".to_string()
        } else {
            trimmed
        }
    }

    pub(crate) fn theme_file_path(name: &str) -> PathBuf {
        Self::themes_dir().join(format!("{}.json", Self::sanitize_filename(name)))
    }

    pub(crate) fn save_theme_file(&self) -> Result<PathBuf, String> {
        let path = Self::theme_file_path(&self.name);
        let json = serde_json::to_string_pretty(self)
            .map_err(|e| format!("Failed to serialize theme '{}': {}", self.name, e))?;
        fs::write(&path, json)
            .map_err(|e| format!("Failed to write '{}': {}", path.display(), e))?;
        Ok(path)
    }

    pub(crate) fn delete_theme_file(name: &str) -> Result<(), String> {
        let path = Self::theme_file_path(name);
        if path.exists() {
            fs::remove_file(&path)
                .map_err(|e| format!("Failed to delete '{}': {}", path.display(), e))?;
        }
        Ok(())
    }

    /// Loads built-in themes (auto-exporting any missing JSON files so users can inspect/edit them)
    /// plus any custom `.json` theme files inside `%APPDATA%\rSynth\themes\`.
    pub(crate) fn load_themes_from_disk() -> Vec<Self> {
        let dir = Self::themes_dir();
        let builtins = Self::builtin_themes();
        for b in &builtins {
            let p = Self::theme_file_path(&b.name);
            if !p.exists() {
                let _ = b.save_theme_file();
            }
        }

        let mut themes = builtins;
        if let Ok(entries) = fs::read_dir(&dir) {
            let mut paths: Vec<PathBuf> = entries
                .filter_map(|e| e.ok().map(|ent| ent.path()))
                .filter(|p| {
                    p.extension()
                        .and_then(|s| s.to_str())
                        .map(|s| s.eq_ignore_ascii_case("json"))
                        .unwrap_or(false)
                })
                .collect();
            paths.sort();

            for path in paths {
                if let Ok(raw) = fs::read_to_string(&path) {
                    if let Ok(mut parsed) = serde_json::from_str::<Theme>(&raw) {
                        if parsed.name.trim().is_empty() {
                            if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                                parsed.name = stem.to_string();
                            }
                        }
                        if let Some(existing) = themes
                            .iter_mut()
                            .find(|t| t.name.eq_ignore_ascii_case(&parsed.name))
                        {
                            // Allow user overrides in built-in JSON files only if they differ;
                            // keep built_in flag true for shipped names so Delete remains guarded.
                            if existing.built_in {
                                continue;
                            }
                        } else {
                            parsed.built_in = false;
                            themes.push(parsed);
                        }
                    }
                }
            }
        }
        themes
    }
}

/// Derived semantic color tokens computed dynamically from a `ThemeColors` definition.
/// Mirrors Rabit's `ThemePalette` for consistent contrast across dark and light themes.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ThemePalette {
    pub(crate) is_light: bool,
    pub(crate) bg: Color32,
    pub(crate) surface: Color32,
    pub(crate) header_bg: Color32,
    pub(crate) tab_strip_bg: Color32,
    pub(crate) input_bg: Color32,
    pub(crate) footer_bg: Color32,
    pub(crate) border: Color32,
    pub(crate) border_subtle: Color32,
    pub(crate) border_hover: Color32,
    pub(crate) text: Color32,
    pub(crate) text_muted: Color32,
    pub(crate) accent: Color32,
    pub(crate) accent_hover: Color32,
    pub(crate) accent_fg: Color32,
    pub(crate) danger: Color32,
    pub(crate) danger_hover: Color32,
    // rSynth-specific semantic tokens
    pub(crate) console_bg: Color32,
    pub(crate) strip_bg: Color32,
    pub(crate) strip_border: Color32,
    pub(crate) strip_text: Color32,
    #[allow(dead_code)]
    pub(crate) strip_text_muted: Color32,
    #[allow(dead_code)]
    pub(crate) strip_is_light: bool,
    pub(crate) ch_header_bg: Color32,
    pub(crate) vsti_header_bg: Color32,
    pub(crate) lcd_bg: Color32,
    pub(crate) lcd_text: Color32,
    pub(crate) led_active: Color32,
    pub(crate) led_idle: Color32,
    pub(crate) panel_bg: Color32,
    #[allow(dead_code)]
    pub(crate) panel_card: Color32,
}

impl ThemePalette {
    pub(crate) fn from_colors(c: &ThemeColors) -> Self {
        let is_light = ThemeColors::is_light_rgb(c.chrome_bg);
        let strip_is_light = ThemeColors::is_light_rgb(c.strip_bg);

        let bg = ThemeColors::c(c.chrome_bg);
        let surface = ThemeColors::c(c.chrome_surface);
        let border = ThemeColors::c(c.chrome_border);
        let text = ThemeColors::c(c.chrome_text);
        let accent = ThemeColors::c(c.accent);
        let accent_fg = ThemeColors::contrast_fg(c.accent);

        let header_bg = ThemeColors::c(if is_light {
            ThemeColors::lerp_rgb(c.chrome_surface, c.chrome_bg, 0.35)
        } else {
            ThemeColors::lerp_rgb(c.chrome_bg, c.chrome_surface, 0.55)
        });
        let tab_strip_bg = ThemeColors::c(if is_light {
            ThemeColors::lerp_rgb(c.chrome_bg, [205, 212, 224], 0.35)
        } else {
            ThemeColors::lerp_rgb(c.chrome_bg, [6, 8, 12], 0.35)
        });
        let input_bg = ThemeColors::c(if is_light {
            [255, 255, 255]
        } else {
            ThemeColors::lerp_rgb(c.chrome_bg, [4, 6, 10], 0.42)
        });
        let footer_bg = header_bg;
        let border_subtle = ThemeColors::c(ThemeColors::lerp_rgb(c.chrome_bg, c.chrome_border, 0.55));
        let border_hover = ThemeColors::c(if is_light {
            ThemeColors::lerp_rgb(c.chrome_border, c.chrome_text, 0.25)
        } else {
            ThemeColors::lerp_rgb(c.chrome_border, c.chrome_text, 0.30)
        });
        let text_muted = ThemeColors::c(ThemeColors::lerp_rgb(c.chrome_text, c.chrome_bg, 0.38));
        let accent_hover = ThemeColors::c(if is_light {
            ThemeColors::lerp_rgb(c.accent, [15, 23, 42], 0.14)
        } else {
            ThemeColors::lerp_rgb(c.accent, [255, 255, 255], 0.16)
        });
        let danger = Color32::from_rgb(198, 52, 62);
        let danger_hover = Color32::from_rgb(220, 62, 72);

        let strip_text_muted =
            ThemeColors::c(ThemeColors::lerp_rgb(c.strip_text, c.strip_bg, 0.36));
        let led_idle = ThemeColors::c(if is_light {
            ThemeColors::lerp_rgb(c.chrome_border, [100, 110, 125], 0.25)
        } else {
            ThemeColors::lerp_rgb(c.chrome_bg, c.chrome_border, 0.45)
        });
        let panel_card = ThemeColors::c(ThemeColors::lerp_rgb(c.panel_bg, c.chrome_surface, 0.72));

        Self {
            is_light,
            bg,
            surface,
            header_bg,
            tab_strip_bg,
            input_bg,
            footer_bg,
            border,
            border_subtle,
            border_hover,
            text,
            text_muted,
            accent,
            accent_hover,
            accent_fg,
            danger,
            danger_hover,
            console_bg: ThemeColors::c(c.console_bg),
            strip_bg: ThemeColors::c(c.strip_bg),
            strip_border: ThemeColors::c(c.strip_border),
            strip_text: ThemeColors::c(c.strip_text),
            strip_text_muted,
            strip_is_light,
            ch_header_bg: ThemeColors::c(c.ch_header_bg),
            vsti_header_bg: ThemeColors::c(c.vsti_header_bg),
            lcd_bg: ThemeColors::c(c.lcd_bg),
            lcd_text: ThemeColors::c(c.lcd_text),
            led_active: ThemeColors::c(c.led_active),
            led_idle,
            panel_bg: ThemeColors::c(c.panel_bg),
            panel_card,
        }
    }

    pub(crate) fn window_shadow(&self) -> egui::epaint::Shadow {
        egui::epaint::Shadow {
            offset: Vec2::new(0.0, 8.0),
            blur: 24.0,
            spread: 0.0,
            color: if self.is_light {
                Color32::from_black_alpha(38)
            } else {
                Color32::from_black_alpha(120)
            },
        }
    }

    pub(crate) fn popup_shadow(&self) -> egui::epaint::Shadow {
        egui::epaint::Shadow {
            offset: Vec2::new(0.0, 4.0),
            blur: 14.0,
            spread: 0.0,
            color: if self.is_light {
                Color32::from_black_alpha(32)
            } else {
                Color32::from_black_alpha(105)
            },
        }
    }
}

/// Applies the active rSynth theme globally to egui 0.29 visuals and spacing.
pub(crate) fn apply_theme_to_egui(ctx: &egui::Context, colors: &ThemeColors) {
    let pal = ThemePalette::from_colors(colors);
    ctx.options_mut(|o| {
        o.theme_preference = if pal.is_light {
            egui::ThemePreference::Light
        } else {
            egui::ThemePreference::Dark
        };
    });
    ctx.set_theme(if pal.is_light {
        egui::Theme::Light
    } else {
        egui::Theme::Dark
    });

    let mut style = (*ctx.style()).clone();
    let mut visuals = if pal.is_light {
        egui::Visuals::light()
    } else {
        egui::Visuals::dark()
    };

    visuals.dark_mode = !pal.is_light;
    visuals.panel_fill = pal.bg;
    visuals.window_fill = pal.bg;
    visuals.extreme_bg_color = pal.input_bg;
    visuals.faint_bg_color = pal.header_bg;
    visuals.override_text_color = Some(pal.text);
    visuals.window_stroke = Stroke::new(1.0_f32, pal.border);
    visuals.window_rounding = Rounding::same(6.0);
    visuals.menu_rounding = Rounding::same(5.0);
    visuals.window_shadow = pal.window_shadow();
    visuals.popup_shadow = pal.popup_shadow();

    visuals.widgets.noninteractive.bg_fill = pal.surface;
    visuals.widgets.noninteractive.weak_bg_fill = pal.surface;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, pal.border_subtle);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, pal.text);
    visuals.widgets.noninteractive.rounding = Rounding::same(4.0);

    visuals.widgets.inactive.bg_fill = pal.surface;
    visuals.widgets.inactive.weak_bg_fill = pal.surface;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, pal.border);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, pal.text);
    visuals.widgets.inactive.rounding = Rounding::same(4.0);

    visuals.widgets.hovered.bg_fill = pal.accent_hover;
    visuals.widgets.hovered.weak_bg_fill = pal.header_bg;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, pal.border_hover);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, pal.text);
    visuals.widgets.hovered.rounding = Rounding::same(4.0);
    visuals.widgets.hovered.expansion = 0.0;

    visuals.widgets.active.bg_fill = pal.accent;
    visuals.widgets.active.weak_bg_fill = pal.accent;
    visuals.widgets.active.bg_stroke = Stroke::new(1.2_f32, pal.accent);
    visuals.widgets.active.fg_stroke = Stroke::new(1.4_f32, pal.accent_fg);
    visuals.widgets.active.rounding = Rounding::same(4.0);
    visuals.widgets.active.expansion = 0.0;

    visuals.widgets.open.bg_fill = pal.surface;
    visuals.widgets.open.weak_bg_fill = pal.surface;
    visuals.widgets.open.bg_stroke = Stroke::new(1.0_f32, pal.accent);
    visuals.widgets.open.fg_stroke = Stroke::new(1.0_f32, pal.text);
    visuals.widgets.open.rounding = Rounding::same(4.0);

    visuals.selection.bg_fill = pal.accent;
    visuals.selection.stroke = Stroke::new(1.0_f32, pal.accent_fg);
    visuals.hyperlink_color = pal.accent_hover;

    style.spacing.item_spacing = Vec2::new(6.0, 4.0);
    style.spacing.button_padding = Vec2::new(8.0, 3.0);
    style.spacing.window_margin = egui::Margin::same(10.0);
    style.spacing.menu_margin = egui::Margin::same(5.0);
    style.spacing.interact_size.y = 20.0;
    let mut scroll_style = egui::style::ScrollStyle::solid();
    scroll_style.bar_width = 8.0;
    scroll_style.bar_inner_margin = 4.0;
    scroll_style.bar_outer_margin = 2.0;
    style.spacing.scroll = scroll_style;
    style.visuals = visuals;
    ctx.set_style(style);
}

pub(crate) fn format_hex_rgb(rgb: [u8; 3]) -> String {
    format!("#{:02X}{:02X}{:02X}", rgb[0], rgb[1], rgb[2])
}

/// Parses `#RRGGBB`, `RRGGBB`, `#RGB`, or `r, g, b` text into an RGB triplet.
pub(crate) fn parse_hex_or_rgb_color(input: &str) -> Option<[u8; 3]> {
    let s = input.trim();
    if s.is_empty() {
        return None;
    }
    let hex = s.strip_prefix('#').unwrap_or(s);
    if hex.len() == 6 && hex.chars().all(|c| c.is_ascii_hexdigit()) {
        let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
        let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
        let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
        return Some([r, g, b]);
    }
    if hex.len() == 3 && hex.chars().all(|c| c.is_ascii_hexdigit()) {
        let r = u8::from_str_radix(&hex[0..1], 16).ok()? * 17;
        let g = u8::from_str_radix(&hex[1..2], 16).ok()? * 17;
        let b = u8::from_str_radix(&hex[2..3], 16).ok()? * 17;
        return Some([r, g, b]);
    }
    let parts: Vec<&str> = s
        .trim_matches(|c: char| c == '[' || c == ']' || c == '(' || c == ')')
        .split(|c: char| c == ',' || c.is_whitespace())
        .filter(|p| !p.is_empty())
        .collect();
    if parts.len() == 3 {
        let r = parts[0].parse::<u8>().ok()?;
        let g = parts[1].parse::<u8>().ok()?;
        let b = parts[2].parse::<u8>().ok()?;
        return Some([r, g, b]);
    }
    None
}

/// Opens a folder in the native file manager without requiring extra crates.
pub(crate) fn open_folder_in_file_manager(path: &std::path::Path) {
    let _ = fs::create_dir_all(path);
    #[cfg(target_os = "windows")]
    {
        let _ = std::process::Command::new("explorer").arg(path).spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open").arg(path).spawn();
    }
    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    {
        let _ = std::process::Command::new("xdg-open").arg(path).spawn();
    }
}
