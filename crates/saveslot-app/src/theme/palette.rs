//! Theme palettes: a small set of named colours per theme ([`Palette`]) and the one mapping from a
//! palette onto gpui-component's theme keys ([`Palette::to_config`]), so every theme (the
//! hue-generated pastel ones and the classic schemes) styles the same parts the same way.
//!
//! The classic schemes use their published palettes (all MIT-licensed projects; see ADR-015).
//!
//! The pixel family ([`pixel`]) is the one exception to ADR-032 decision 3: its radius is 0, so its
//! controls are square.

use std::rc::Rc;

use gpui_kit::component::theme::ThemeConfig;
use serde_json::{Map, Value, json};

use saveslot_store::{
    PASTEL_DARK_THEME as PASTEL_DARK, PASTEL_LIGHT_THEME as PASTEL_LIGHT, PIXEL_DARK_THEME,
    PIXEL_LIGHT_THEME,
};

/// Corner radius of controls in px (ADR-032); the window itself stays square.
pub const CONTROL_RADIUS: u8 = 4;

/// Accent colours by role. Status colours (danger, warning, success, info) and syntax colours are
/// taken from these.
#[derive(Debug, Clone, PartialEq)]
pub struct Accents {
    pub blue: String,
    pub cyan: String,
    pub green: String,
    pub orange: String,
    pub magenta: String,
    pub yellow: String,
    pub red: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Palette {
    pub name: &'static str,
    pub dark: bool,
    pub bg: String,
    /// Panels, popovers, table heads.
    pub surface: String,
    /// Secondary buttons and hovered rows, at rest / hover / pressed.
    pub raised: String,
    pub raised_hover: String,
    pub raised_active: String,
    pub border: String,
    pub fg: String,
    pub muted: String,
    /// Title bar, sidebar, tab bar, status bar.
    pub chrome: String,
    pub primary: String,
    pub primary_hover: String,
    pub primary_active: String,
    /// Text on `primary`.
    pub on_primary: String,
    /// Text on the status colours.
    pub on_status: String,
    /// Status colours and the base colour set (also used as text, so they must read on `bg`).
    pub status: Accents,
    /// Syntax colours.
    pub syntax: Accents,
    /// Colour of SQL keywords.
    pub keyword: String,
    /// The SaveSlot Pixel family: square controls (radius 0) instead of [`CONTROL_RADIUS`].
    pub pixel: bool,
}

impl Palette {
    /// The theme this palette describes. `base` is gpui-component's default theme of the same mode:
    /// keys the mapping does not set (and the highlight styles it does not touch) come from it.
    pub fn to_config(&self, base: &ThemeConfig) -> Option<Rc<ThemeConfig>> {
        let mut v = serde_json::to_value(base).ok()?;
        let o = v.as_object_mut()?;
        o.insert("name".into(), json!(self.name));
        o.insert(
            "mode".into(),
            json!(if self.dark { "dark" } else { "light" }),
        );
        o.insert("is_default".into(), json!(false));
        let radius = if self.pixel { 0 } else { CONTROL_RADIUS };
        o.insert("radius".into(), json!(radius));
        o.insert("radius.lg".into(), json!(radius));
        o.insert("window.radius".into(), json!(0));
        o.insert("shadow".into(), json!(false));
        merge(o, "colors", self.colors());
        let mut highlight = self.highlight();
        let syntax = self.syntax_colors();
        if let Some(h) = o.get_mut("highlight").and_then(Value::as_object_mut) {
            for (k, val) in std::mem::take(&mut highlight) {
                h.insert(k, val);
            }
            let s = h
                .entry("syntax")
                .or_insert_with(|| Value::Object(Map::new()));
            if let Some(s) = s.as_object_mut() {
                for (k, color) in syntax {
                    let entry = s.entry(k).or_insert_with(|| Value::Object(Map::new()));
                    if let Some(e) = entry.as_object_mut() {
                        e.insert("color".into(), json!(color));
                    }
                }
            }
        }
        serde_json::from_value(v).ok().map(Rc::new)
    }

    fn colors(&self) -> Map<String, Value> {
        let (s, a) = (&self.status, self);
        let alpha = |c: &str, aa: &str| format!("{c}{aa}");
        let stripe = alpha(&self.fg, "08");
        // Grid rows alternate; a touch stronger than lists so long rows stay easy to follow.
        let table_stripe = alpha(&self.fg, "0d");
        let overlay = if self.dark { "#00000066" } else { "#0000001a" };
        let pairs: Vec<(&str, String)> = vec![
            ("background", a.bg.clone()),
            ("foreground", a.fg.clone()),
            ("caret", a.fg.clone()),
            ("border", a.border.clone()),
            ("input.border", a.border.clone()),
            ("window.border", a.border.clone()),
            ("ring", a.primary.clone()),
            ("accent.background", a.raised.clone()),
            ("accent.foreground", a.fg.clone()),
            ("accordion.background", a.bg.clone()),
            ("group_box.background", a.surface.clone()),
            ("group_box.foreground", a.fg.clone()),
            ("description_list_label.background", a.surface.clone()),
            ("description_list_label.foreground", a.fg.clone()),
            ("muted.background", a.surface.clone()),
            ("muted.foreground", a.muted.clone()),
            ("popover.background", a.surface.clone()),
            ("popover.foreground", a.fg.clone()),
            ("overlay", overlay.into()),
            ("primary.background", a.primary.clone()),
            ("primary.hover.background", a.primary_hover.clone()),
            ("primary.active.background", a.primary_active.clone()),
            ("primary.foreground", a.on_primary.clone()),
            ("secondary.background", a.raised.clone()),
            ("secondary.hover.background", a.raised_hover.clone()),
            ("secondary.active.background", a.raised_active.clone()),
            ("secondary.foreground", a.fg.clone()),
            ("danger.background", s.red.clone()),
            ("danger.foreground", a.on_status.clone()),
            ("warning.background", s.yellow.clone()),
            ("warning.foreground", a.on_status.clone()),
            ("success.background", s.green.clone()),
            ("success.foreground", a.on_status.clone()),
            ("info.background", s.blue.clone()),
            ("info.foreground", a.on_status.clone()),
            ("link", s.blue.clone()),
            ("link.hover", a.primary.clone()),
            ("link.active", a.primary.clone()),
            ("drag_border", a.primary.clone()),
            ("drop_target.background", alpha(&a.primary, "33")),
            ("selection.background", alpha(&a.primary, "55")),
            ("list.background", a.bg.clone()),
            ("list.even.background", stripe.clone()),
            ("list.head.background", a.surface.clone()),
            ("list.hover.background", a.raised_hover.clone()),
            ("list.active.background", alpha(&a.primary, "33")),
            ("list.active.border", a.primary.clone()),
            ("list.highlight.foreground", s.blue.clone()),
            ("table.background", a.bg.clone()),
            ("table.even.background", table_stripe),
            ("table.head.background", a.surface.clone()),
            ("table.head.foreground", a.muted.clone()),
            ("table.hover.background", a.raised_hover.clone()),
            ("table.active.background", alpha(&a.primary, "33")),
            ("table.active.border", a.primary.clone()),
            ("table.row.border", a.border.clone()),
            ("progress_bar.background", a.primary.clone()),
            ("skeleton.background", a.surface.clone()),
            ("slider.bar.background", a.primary.clone()),
            ("slider.thumb.background", a.bg.clone()),
            ("switch.background", a.raised_active.clone()),
            ("scrollbar.background", "#00000000".into()),
            ("scrollbar.thumb.background", alpha(&a.muted, "99")),
            ("scrollbar.thumb.hover.background", a.muted.clone()),
            ("sidebar.background", a.chrome.clone()),
            ("sidebar.foreground", a.fg.clone()),
            ("sidebar.border", a.border.clone()),
            ("sidebar.accent.background", a.raised.clone()),
            ("sidebar.accent.foreground", a.fg.clone()),
            ("sidebar.primary.background", a.primary.clone()),
            ("sidebar.primary.foreground", a.on_primary.clone()),
            ("tab.background", "#00000000".into()),
            ("tab.foreground", a.muted.clone()),
            ("tab.active.background", a.bg.clone()),
            ("tab.active.foreground", a.fg.clone()),
            ("tab_bar.background", a.chrome.clone()),
            ("tab_bar.segmented.background", a.surface.clone()),
            ("title_bar.background", a.chrome.clone()),
            ("title_bar.border", a.border.clone()),
            ("status_bar.background", a.chrome.clone()),
            ("status_bar.border", a.border.clone()),
            ("chart.1", a.primary.clone()),
            ("chart.2", s.blue.clone()),
            ("chart.3", s.green.clone()),
            ("chart.4", s.orange.clone()),
            ("chart.5", s.magenta.clone()),
            ("chart.bullish", s.green.clone()),
            ("chart.bearish", s.red.clone()),
            ("chart.grid", a.border.clone()),
            ("base.red", s.red.clone()),
            ("base.red.light", s.red.clone()),
            ("base.green", s.green.clone()),
            ("base.green.light", s.green.clone()),
            ("base.blue", s.blue.clone()),
            ("base.blue.light", s.blue.clone()),
            ("base.yellow", s.yellow.clone()),
            ("base.yellow.light", s.yellow.clone()),
            ("base.magenta", s.magenta.clone()),
            ("base.magenta.light", s.magenta.clone()),
            ("base.cyan", s.cyan.clone()),
            ("base.cyan.light", s.cyan.clone()),
        ];
        pairs
            .into_iter()
            .map(|(k, v)| (k.into(), json!(v)))
            .collect()
    }

    fn highlight(&self) -> Map<String, Value> {
        let s = &self.status;
        [
            ("editor.foreground", &self.fg),
            ("editor.background", &self.bg),
            ("editor.active_line.background", &self.surface),
            ("editor.line_number", &self.muted),
            ("editor.active_line_number", &self.fg),
            ("created", &s.green),
            ("deleted", &s.red),
            ("modified", &s.yellow),
            ("hint", &self.primary),
            ("conflict", &s.orange),
        ]
        .into_iter()
        .map(|(k, v)| (k.into(), json!(v)))
        .collect()
    }

    fn syntax_colors(&self) -> Vec<(&'static str, String)> {
        let y = &self.syntax;
        vec![
            ("keyword", self.keyword.clone()),
            ("function", y.blue.clone()),
            ("string", y.green.clone()),
            ("string.escape", y.cyan.clone()),
            ("string.regex", y.cyan.clone()),
            ("string.special", y.green.clone()),
            ("string.special.symbol", y.green.clone()),
            ("text.literal", y.green.clone()),
            ("text.code.span", y.green.clone()),
            ("number", y.orange.clone()),
            ("boolean", y.orange.clone()),
            ("constant", y.orange.clone()),
            ("title", y.orange.clone()),
            ("type", y.yellow.clone()),
            ("constructor", y.yellow.clone()),
            ("attribute", y.cyan.clone()),
            ("tag", y.red.clone()),
            ("variable.special", y.red.clone()),
            ("link_text", y.blue.clone()),
            ("link_uri", y.blue.clone()),
            ("property", self.fg.clone()),
            ("embedded", self.fg.clone()),
            ("comment", self.muted.clone()),
            ("comment.doc", self.muted.clone()),
        ]
    }
}

fn merge(o: &mut Map<String, Value>, key: &str, extra: Map<String, Value>) {
    let slot = o.entry(key).or_insert_with(|| Value::Object(Map::new()));
    if let Some(m) = slot.as_object_mut() {
        m.extend(extra);
    }
}

/// `#rrggbb` for a colour given as hue (degrees), saturation and lightness (0–1).
pub fn hsl_hex(h: f32, s: f32, l: f32) -> String {
    let h = h.rem_euclid(360.0) / 360.0;
    let (s, l) = (s.clamp(0.0, 1.0), l.clamp(0.0, 1.0));
    let q = if l < 0.5 {
        l * (1.0 + s)
    } else {
        l + s - l * s
    };
    let p = 2.0 * l - q;
    let channel = |t: f32| {
        let t = t.rem_euclid(1.0);
        let v = if t < 1.0 / 6.0 {
            p + (q - p) * 6.0 * t
        } else if t < 0.5 {
            q
        } else if t < 2.0 / 3.0 {
            p + (q - p) * (2.0 / 3.0 - t) * 6.0
        } else {
            p
        };
        (v * 255.0).round().clamp(0.0, 255.0) as u8
    };
    let (r, g, b) = (channel(h + 1.0 / 3.0), channel(h), channel(h - 1.0 / 3.0));
    format!("#{r:02x}{g:02x}{b:02x}")
}

/// The SaveSlot pastel theme for `hue` (degrees). The primary colour is a pastel of the hue; the
/// status and syntax colours keep fixed hues so red always means danger. The dark theme's
/// neutrals are black and grey, whatever the hue; the light theme's are tinted with it. In light mode status and syntax colours are deep tones of the same hues: they are
/// used as text, and pale pastels on near-white do not read.
pub fn pastel(hue: u16, dark: bool) -> Palette {
    let h = f32::from(hue % 360);
    let c = |s: f32, l: f32| hsl_hex(h, s, l);
    let fixed = |hh: f32, s: f32, l: f32| hsl_hex(hh, s, l);
    let set = |s: f32, l: f32| Accents {
        blue: fixed(205.0, s, l),
        cyan: fixed(175.0, s, l),
        green: fixed(145.0, s, l),
        orange: fixed(25.0, s, l),
        magenta: fixed(325.0, s, l),
        yellow: fixed(45.0, s, l),
        red: fixed(355.0, s, l),
    };
    if dark {
        let grey = |l: f32| hsl_hex(0.0, 0.0, l);
        let bg = grey(0.0);
        Palette {
            name: PASTEL_DARK,
            dark: true,
            surface: grey(0.06),
            raised: grey(0.10),
            raised_hover: grey(0.14),
            raised_active: grey(0.18),
            border: grey(0.17),
            fg: grey(0.91),
            muted: grey(0.64),
            chrome: grey(0.0),
            primary: c(0.75, 0.81),
            primary_hover: c(0.80, 0.85),
            primary_active: c(0.70, 0.76),
            on_primary: bg.clone(),
            on_status: bg.clone(),
            status: set(0.70, 0.79),
            syntax: set(0.70, 0.79),
            keyword: c(0.75, 0.81),
            pixel: false,
            bg,
        }
    } else {
        let fg = c(0.18, 0.19);
        Palette {
            name: PASTEL_LIGHT,
            dark: false,
            bg: c(0.60, 0.99),
            surface: c(0.35, 0.96),
            raised: c(0.30, 0.93),
            raised_hover: c(0.28, 0.90),
            raised_active: c(0.25, 0.86),
            border: c(0.25, 0.88),
            muted: c(0.10, 0.47),
            chrome: c(0.45, 0.975),
            primary: c(0.80, 0.86),
            primary_hover: c(0.75, 0.82),
            primary_active: c(0.70, 0.78),
            on_primary: fg.clone(),
            on_status: "#ffffff".into(),
            status: set(0.55, 0.40),
            syntax: set(0.55, 0.38),
            keyword: c(0.50, 0.45),
            pixel: false,
            fg,
        }
    }
}

/// The SaveSlot Pixel theme: the logo's cream, near-black and orange, with square controls. Status
/// and syntax colours keep fixed hues (they are used as text, so each reads on `bg`).
pub fn pixel(dark: bool) -> Palette {
    let accents = |[blue, cyan, green, orange, magenta, yellow, red]: [&str; 7]| Accents {
        blue: blue.into(),
        cyan: cyan.into(),
        green: green.into(),
        orange: orange.into(),
        magenta: magenta.into(),
        yellow: yellow.into(),
        red: red.into(),
    };
    let primary = "#ff6b3d";
    if dark {
        let a = accents([
            "#6cb6ff", "#4fd1c5", "#7fd962", "#ff9a3d", "#e58bd0", "#ffc233", "#ff6b6b",
        ]);
        Palette {
            name: PIXEL_DARK_THEME,
            dark: true,
            bg: "#14110f".into(),
            surface: "#1d1916".into(),
            raised: "#26201c".into(),
            raised_hover: "#2f2822".into(),
            raised_active: "#3a322b".into(),
            border: "#3a322b".into(),
            fg: "#f6efd9".into(),
            muted: "#cdbe93".into(),
            chrome: "#0e0c0a".into(),
            primary: primary.into(),
            primary_hover: format!("{primary}e6"),
            primary_active: format!("{primary}cc"),
            on_primary: "#14110f".into(),
            on_status: "#14110f".into(),
            status: a.clone(),
            syntax: a,
            keyword: primary.into(),
            pixel: true,
        }
    } else {
        let a = accents([
            "#1c5fa8", "#0f6b66", "#2e6b1f", "#a34a00", "#8f3a7e", "#7a5200", "#b3261e",
        ]);
        Palette {
            name: PIXEL_LIGHT_THEME,
            dark: false,
            bg: "#f6efd9".into(),
            surface: "#fffdf5".into(),
            raised: "#ece3c4".into(),
            raised_hover: "#e3d8b3".into(),
            raised_active: "#d8cba0".into(),
            border: "#bfae7c".into(),
            fg: "#14110f".into(),
            muted: "#5e5233".into(),
            chrome: "#efe6c9".into(),
            primary: primary.into(),
            primary_hover: format!("{primary}e6"),
            primary_active: format!("{primary}cc"),
            on_primary: "#14110f".into(),
            on_status: "#ffffff".into(),
            status: a.clone(),
            syntax: a,
            keyword: "#b5381b".into(),
            pixel: true,
        }
    }
}

/// Classic colour schemes, light and dark, from their published palettes.
pub fn classics() -> Vec<Palette> {
    struct P {
        name: &'static str,
        dark: bool,
        // bg, surface, raised, raised_hover, raised_active, border, fg, muted, chrome
        n: [&'static str; 9],
        // primary, on_primary, on_status
        p: [&'static str; 3],
        // blue, cyan, green, orange, magenta, yellow, red
        a: [&'static str; 7],
        keyword: &'static str,
    }
    let list = [
        P {
            name: "Solarized Dark",
            dark: true,
            n: [
                "#002b36", "#073642", "#0b3e4a", "#104652", "#164f5c", "#0f4552", "#93a1a1",
                "#6c8088", "#00232c",
            ],
            p: ["#268bd2", "#fdf6e3", "#fdf6e3"],
            a: [
                "#268bd2", "#2aa198", "#859900", "#cb4b16", "#d33682", "#b58900", "#dc322f",
            ],
            keyword: "#859900",
        },
        P {
            name: "Solarized Light",
            dark: false,
            n: [
                "#fdf6e3", "#eee8d5", "#e8e1cc", "#e0d9c3", "#d6cfb8", "#ddd6c1", "#586e75",
                "#839496", "#f5efdc",
            ],
            p: ["#268bd2", "#fdf6e3", "#fdf6e3"],
            a: [
                "#268bd2", "#2aa198", "#859900", "#cb4b16", "#d33682", "#b58900", "#dc322f",
            ],
            keyword: "#859900",
        },
        P {
            name: "Gruvbox Dark",
            dark: true,
            n: [
                "#282828", "#32302f", "#3c3836", "#504945", "#665c54", "#504945", "#ebdbb2",
                "#a89984", "#1d2021",
            ],
            p: ["#fabd2f", "#282828", "#282828"],
            a: [
                "#83a598", "#8ec07c", "#b8bb26", "#fe8019", "#d3869b", "#fabd2f", "#fb4934",
            ],
            keyword: "#fb4934",
        },
        P {
            name: "Gruvbox Light",
            dark: false,
            n: [
                "#fbf1c7", "#f2e5bc", "#ebdbb2", "#d5c4a1", "#bdae93", "#d5c4a1", "#3c3836",
                "#7c6f64", "#f9f5d7",
            ],
            p: ["#af3a03", "#fbf1c7", "#fbf1c7"],
            a: [
                "#076678", "#427b58", "#79740e", "#af3a03", "#8f3f71", "#b57614", "#9d0006",
            ],
            keyword: "#9d0006",
        },
        P {
            name: "Nord",
            dark: true,
            n: [
                "#2e3440", "#3b4252", "#434c5e", "#4c566a", "#56617a", "#434c5e", "#eceff4",
                "#a3acbd", "#292e39",
            ],
            p: ["#88c0d0", "#2e3440", "#2e3440"],
            a: [
                "#81a1c1", "#8fbcbb", "#a3be8c", "#d08770", "#b48ead", "#ebcb8b", "#bf616a",
            ],
            keyword: "#81a1c1",
        },
        P {
            name: "Dracula",
            dark: true,
            n: [
                "#282a36", "#2f3241", "#44475a", "#4d5066", "#565a71", "#44475a", "#f8f8f2",
                "#9aa2c8", "#21222c",
            ],
            p: ["#bd93f9", "#282a36", "#282a36"],
            a: [
                "#8be9fd", "#8be9fd", "#50fa7b", "#ffb86c", "#ff79c6", "#f1fa8c", "#ff5555",
            ],
            keyword: "#ff79c6",
        },
        P {
            name: "One Dark",
            dark: true,
            n: [
                "#282c34", "#2c313a", "#353b45", "#3e4451", "#4b5263", "#3e4451", "#abb2bf",
                "#7f848e", "#21252b",
            ],
            p: ["#61afef", "#282c34", "#282c34"],
            a: [
                "#61afef", "#56b6c2", "#98c379", "#d19a66", "#c678dd", "#e5c07b", "#e06c75",
            ],
            keyword: "#c678dd",
        },
        P {
            name: "One Light",
            dark: false,
            n: [
                "#fafafa", "#f0f0f1", "#e5e5e6", "#dbdbdc", "#cfcfd0", "#dbdbdc", "#383a42",
                "#696c77", "#f3f3f4",
            ],
            p: ["#4078f2", "#ffffff", "#ffffff"],
            a: [
                "#4078f2", "#0184bc", "#50a14f", "#986801", "#a626a4", "#c18401", "#e45649",
            ],
            keyword: "#a626a4",
        },
        P {
            name: "Tokyo Night",
            dark: true,
            n: [
                "#1a1b26", "#1f2335", "#292e42", "#2f354d", "#3b4261", "#292e42", "#c0caf5",
                "#737aa2", "#16161e",
            ],
            p: ["#7aa2f7", "#1a1b26", "#1a1b26"],
            a: [
                "#7aa2f7", "#7dcfff", "#9ece6a", "#ff9e64", "#bb9af7", "#e0af68", "#f7768e",
            ],
            keyword: "#bb9af7",
        },
        P {
            name: "Catppuccin Mocha",
            dark: true,
            n: [
                "#1e1e2e", "#181825", "#313244", "#45475a", "#585b70", "#313244", "#cdd6f4",
                "#a6adc8", "#11111b",
            ],
            p: ["#cba6f7", "#1e1e2e", "#1e1e2e"],
            a: [
                "#89b4fa", "#94e2d5", "#a6e3a1", "#fab387", "#f5c2e7", "#f9e2af", "#f38ba8",
            ],
            keyword: "#cba6f7",
        },
        P {
            name: "Catppuccin Latte",
            dark: false,
            n: [
                "#eff1f5", "#e6e9ef", "#ccd0da", "#bcc0cc", "#acb0be", "#ccd0da", "#4c4f69",
                "#6c6f85", "#dce0e8",
            ],
            p: ["#8839ef", "#eff1f5", "#eff1f5"],
            a: [
                "#1e66f5", "#179299", "#40a02b", "#fe640b", "#ea76cb", "#df8e1d", "#d20f39",
            ],
            keyword: "#8839ef",
        },
        P {
            name: "GitHub Dark",
            dark: true,
            n: [
                "#0d1117", "#161b22", "#21262d", "#292e36", "#30363d", "#30363d", "#e6edf3",
                "#8d96a0", "#010409",
            ],
            p: ["#58a6ff", "#0d1117", "#0d1117"],
            a: [
                "#58a6ff", "#39c5cf", "#3fb950", "#db6d28", "#bc8cff", "#d29922", "#f85149",
            ],
            keyword: "#ff7b72",
        },
        P {
            name: "GitHub Light",
            dark: false,
            n: [
                "#ffffff", "#f6f8fa", "#eaeef2", "#e1e6eb", "#d0d7de", "#d0d7de", "#1f2328",
                "#59636e", "#f6f8fa",
            ],
            p: ["#0969da", "#ffffff", "#ffffff"],
            a: [
                "#0969da", "#1b7c83", "#1a7f37", "#bc4c00", "#8250df", "#9a6700", "#d1242f",
            ],
            keyword: "#cf222e",
        },
    ];
    list.into_iter()
        .map(|p| {
            let accents = Accents {
                blue: p.a[0].into(),
                cyan: p.a[1].into(),
                green: p.a[2].into(),
                orange: p.a[3].into(),
                magenta: p.a[4].into(),
                yellow: p.a[5].into(),
                red: p.a[6].into(),
            };
            Palette {
                name: p.name,
                dark: p.dark,
                bg: p.n[0].into(),
                surface: p.n[1].into(),
                raised: p.n[2].into(),
                raised_hover: p.n[3].into(),
                raised_active: p.n[4].into(),
                border: p.n[5].into(),
                fg: p.n[6].into(),
                muted: p.n[7].into(),
                chrome: p.n[8].into(),
                primary: p.p[0].into(),
                // Hover/pressed shades of the primary: slightly see-through over the background.
                primary_hover: format!("{}e6", p.p[0]),
                primary_active: format!("{}cc", p.p[0]),
                on_primary: p.p[1].into(),
                on_status: p.p[2].into(),
                status: accents.clone(),
                syntax: accents,
                keyword: p.keyword.into(),
                pixel: false,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hsl_hex_matches_known_colours() {
        assert_eq!(hsl_hex(0.0, 1.0, 0.5), "#ff0000");
        assert_eq!(hsl_hex(120.0, 1.0, 0.5), "#00ff00");
        assert_eq!(hsl_hex(240.0, 1.0, 0.5), "#0000ff");
        assert_eq!(hsl_hex(0.0, 0.0, 1.0), "#ffffff");
        assert_eq!(hsl_hex(0.0, 0.0, 0.0), "#000000");
        assert_eq!(
            hsl_hex(360.0, 1.0, 0.5),
            hsl_hex(0.0, 1.0, 0.5),
            "hue wraps"
        );
    }

    #[test]
    fn the_pastel_hue_tints_the_theme_but_not_the_status_colours() {
        for dark in [false, true] {
            let a = pastel(250, dark);
            let b = pastel(120, dark);
            assert_ne!(a.primary, b.primary);
            assert_eq!(a.bg == b.bg, dark, "only the light background is tinted");
            assert_eq!(a.status, b.status, "red stays red whatever the hue");
            assert_eq!(pastel(250 + 360, dark), a, "hue is taken modulo 360");
        }
    }

    /// WCAG contrast ratio of two `#rrggbb` colours.
    fn contrast(a: &str, b: &str) -> f64 {
        let lum = |c: &str| {
            let ch = |i: usize| {
                let v = f64::from(u8::from_str_radix(&c[i..i + 2], 16).unwrap()) / 255.0;
                if v <= 0.03928 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * ch(1) + 0.7152 * ch(3) + 0.0722 * ch(5)
        };
        let (x, y) = (lum(a), lum(b));
        (x.max(y) + 0.05) / (x.min(y) + 0.05)
    }

    #[test]
    fn pixel_palettes_use_the_logo_colours() {
        let (d, l) = (pixel(true), pixel(false));
        assert_eq!(
            (d.bg.as_str(), d.fg.as_str(), d.muted.as_str()),
            ("#14110f", "#f6efd9", "#cdbe93")
        );
        assert_eq!(
            (d.primary.as_str(), l.primary.as_str()),
            ("#ff6b3d", "#ff6b3d")
        );
        assert!(d.pixel && l.pixel);
        assert_eq!((d.name, l.name), (PIXEL_DARK_THEME, PIXEL_LIGHT_THEME));
        assert!(!pastel(250, true).pixel && !classics().iter().any(|p| p.pixel));
    }

    #[test]
    fn pixel_text_roles_pass_contrast() {
        for dark in [false, true] {
            let p = pixel(dark);
            let s = &p.status;
            let pairs = [
                ("fg", &p.fg, &p.bg),
                ("muted", &p.muted, &p.bg),
                ("on_primary", &p.on_primary, &p.primary),
                ("red", &s.red, &p.bg),
                ("yellow", &s.yellow, &p.bg),
                ("green", &s.green, &p.bg),
                ("blue", &s.blue, &p.bg),
                ("cyan", &s.cyan, &p.bg),
                ("orange", &s.orange, &p.bg),
                ("magenta", &s.magenta, &p.bg),
                ("keyword", &p.keyword, &p.bg),
            ];
            for (role, fg, bg) in pairs {
                let r = contrast(fg, bg);
                assert!(r >= 4.5, "{} {role}: {r:.2}", p.name);
            }
        }
    }

    /// An icon needs 3:1 against what it sits on (WCAG 1.4.11): the page, the panels, the bars and
    /// the tile behind it in the connection list.
    #[test]
    fn engine_icon_colours_read_on_every_built_in_theme() {
        let mut themes = classics();
        for dark in [false, true] {
            themes.push(pixel(dark));
            themes.extend((0..360).step_by(30).map(|hue| pastel(hue, dark)));
        }
        let mut low = Vec::new();
        for p in &themes {
            for l in crate::engine_icon::LAYERS {
                let fg = format!("#{:06x}", if p.dark { l.on_dark } else { l.on_light });
                for bg in [&p.bg, &p.surface, &p.chrome, &p.raised] {
                    let r = contrast(&fg, bg);
                    if r < 3.0 {
                        low.push(format!("{} {} {fg} on {bg}: {r:.2}", p.name, l.stem));
                    }
                }
            }
        }
        assert!(low.is_empty(), "{low:#?}");
    }

    /// The status bar takes a tint of the database's colour. Its text must read at least as well as
    /// it did on the plain bar (or pass 4.5:1), and the engine's icon keep its 3:1.
    #[test]
    fn the_brand_tint_never_makes_status_bar_text_harder_to_read() {
        use gpui_kit::{Hsla, Rgba};
        let color = |hex: &str| Hsla::from(Rgba::try_from(hex).unwrap());
        let hex = |c: Hsla| {
            let c = Rgba::from(c);
            let [r, g, b] = [c.r, c.g, c.b].map(|v| (v * 255.0).round() as u8);
            format!("#{r:02x}{g:02x}{b:02x}")
        };
        let mut themes = classics();
        for dark in [false, true] {
            themes.push(pixel(dark));
            themes.extend((0..360).step_by(30).map(|hue| pastel(hue, dark)));
        }
        let mut low = Vec::new();
        for p in &themes {
            for brand in crate::engine_icon::LAYERS {
                let (bar, text) = crate::engine_icon::brand_bar(
                    brand.color(p.dark),
                    color(&p.chrome),
                    color(&p.muted),
                    color(&p.fg),
                    p.dark,
                );
                let (bar, text) = (hex(bar), hex(text));
                assert_ne!(bar, p.chrome, "{} {}: no tint", p.name, brand.stem);
                let (r, before) = (contrast(&text, &bar), contrast(&p.muted, &p.chrome));
                if r < before.min(4.5) {
                    low.push(format!(
                        "{} {} text: {before:.2} to {r:.2}",
                        p.name, brand.stem
                    ));
                }
                // An engine's overlays are named after its main drawing.
                let own = |l: &&crate::engine_icon::Layer| l.stem.starts_with(brand.stem);
                for l in crate::engine_icon::LAYERS.iter().filter(own) {
                    let icon = format!("#{:06x}", if p.dark { l.on_dark } else { l.on_light });
                    let r = contrast(&icon, &bar);
                    if r < 3.0 {
                        low.push(format!("{} {}: {r:.2}", p.name, l.stem));
                    }
                }
            }
        }
        assert!(low.is_empty(), "{low:#?}");
    }

    #[test]
    fn pastel_dark_is_black_whatever_the_hue() {
        for hue in [0, 120, 250] {
            let p = pastel(hue, true);
            assert_eq!((p.bg.as_str(), p.chrome.as_str()), ("#000000", "#000000"));
        }
    }

    #[test]
    fn every_classic_has_a_unique_name_and_valid_colours() {
        let all = classics();
        let mut names: Vec<_> = all.iter().map(|p| p.name).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), all.len());
        let hex = |c: &str| {
            c.len() == 7 && c.starts_with('#') && c[1..].chars().all(|ch| ch.is_ascii_hexdigit())
        };
        for p in &all {
            for c in [&p.bg, &p.fg, &p.primary, &p.status.red, &p.keyword] {
                assert!(hex(c), "{}: {c}", p.name);
            }
        }
        assert!(all.iter().any(|p| p.dark) && all.iter().any(|p| !p.dark));
    }
}
