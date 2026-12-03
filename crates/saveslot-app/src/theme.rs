//! Theme helpers: light/dark selection and environment-tag colours (none/dev/staging/prod).

use gpui_kit::component::theme::{Theme, ThemeMode};
use gpui_kit::{App, Hsla, Window, hsla};
use saveslot_core::EnvTag;

/// Follow the OS appearance when the platform exposes it; GPUI does, via
/// `Window::appearance`, so the app starts in the system's mode (ADR-002).
pub fn init_theme(window: &mut Window, saved_dark: Option<bool>, cx: &mut App) {
    match saved_dark {
        Some(dark) => set_dark(dark, cx),
        None => Theme::sync_system_appearance(Some(window), cx),
    }
}

pub fn is_dark(cx: &App) -> bool {
    Theme::global(cx).mode.is_dark()
}

pub fn set_dark(dark: bool, cx: &mut App) {
    Theme::change(
        if dark {
            ThemeMode::Dark
        } else {
            ThemeMode::Light
        },
        None,
        cx,
    );
}

pub fn toggle(cx: &mut App) -> bool {
    let dark = !is_dark(cx);
    set_dark(dark, cx);
    dark
}

/// Environment-tag colour. `None` has no colour.
pub fn env_color(tag: EnvTag, dark: bool) -> Option<Hsla> {
    if let EnvTag::Custom([r, g, b]) = tag {
        return Some(gpui_kit::rgb(u32::from_be_bytes([0, r, g, b])).into());
    }
    // (hue, saturation, lightness light, lightness dark)
    let (h, s, l_light, l_dark) = match tag {
        EnvTag::None | EnvTag::Custom(_) => return None,
        EnvTag::Dev => (0.38, 0.55, 0.38, 0.55),
        EnvTag::Staging => (0.11, 0.85, 0.45, 0.58),
        EnvTag::Prod => (0.0, 0.72, 0.46, 0.60),
    };
    Some(hsla(h, s, if dark { l_dark } else { l_light }, 1.0))
}

pub fn env_label(tag: EnvTag) -> &'static str {
    match tag {
        EnvTag::None => "none",
        EnvTag::Custom(_) => "custom",
        EnvTag::Dev => "dev",
        EnvTag::Staging => "staging",
        EnvTag::Prod => "prod",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn none_has_no_colour_others_do() {
        assert!(env_color(EnvTag::None, false).is_none());
        for t in [EnvTag::Dev, EnvTag::Staging, EnvTag::Prod] {
            assert!(env_color(t, false).is_some());
            assert_ne!(env_color(t, false), env_color(t, true));
        }
    }
}
