//! Colour schemes and custom CSS themes.
//!
//! ORIGIN: the original's `options.themes`: CSS files you import from the
//! menu (Options > Visual Tweaks > Theme), injected into every page load
//! (index.ts). Ported as-is.
//!
//! NEW IN THIS PORT: four built-in colour schemes ([`ColorTheme`]). YouTube
//! Music itself only has a dark look, so:
//! * **Dark** is YouTube Music unchanged.
//! * **Dark blue** and **Gray** recolour YouTube Music's background
//!   variables, blending each default colour towards a key colour with CSS
//!   `color-mix()`; the same technique (and variable list) as the original's
//!   "album-color-theme" plugin.
//! * **Light** inverts the page and turns pictures and video back, because
//!   YouTube Music hard-codes many white texts that variables cannot reach.
//!
//! main.rs puts [`page_css`] into the page with [`style_script`] on every
//! load, and again whenever the menu changes the theme (no restart needed).

use serde::{Deserialize, Serialize};
use std::path::Path;

/// A built-in colour scheme (`options.colorTheme`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ColorTheme {
    /// YouTube Music's own dark look.
    #[default]
    Dark,
    /// Light backgrounds, dark text.
    Light,
    /// Dark, tinted navy blue.
    DarkBlue,
    /// Dark gray instead of near-black.
    Gray,
}

impl ColorTheme {
    /// Every scheme, in menu order.
    pub const ALL: [ColorTheme; 4] = [
        ColorTheme::Dark,
        ColorTheme::Light,
        ColorTheme::DarkBlue,
        ColorTheme::Gray,
    ];

    /// The colour a dark scheme's backgrounds are blended towards, and by
    /// how many percent; `None` for plain Dark and for Light. Shared by the
    /// page CSS and the settings window, so both get the same tint.
    pub const fn tint(self) -> Option<([u8; 3], u8)> {
        match self {
            ColorTheme::DarkBlue => Some(([0x1a, 0x3a, 0x7a], 30)),
            ColorTheme::Gray => Some(([0x5a, 0x5a, 0x5a], 35)),
            ColorTheme::Dark | ColorTheme::Light => None,
        }
    }

    /// The name shown in the menu.
    pub fn label(self) -> &'static str {
        match self {
            ColorTheme::Dark => "Dark",
            ColorTheme::Light => "Light",
            ColorTheme::DarkBlue => "Dark blue",
            ColorTheme::Gray => "Gray",
        }
    }

    /// Whether window chrome (title bar, menu bar) should be dark.
    pub fn is_dark(self) -> bool {
        self != ColorTheme::Light
    }
}

/// YouTube Music's background colours with their default values (from the
/// original's album-color-theme plugin).
const BACKGROUNDS: [(&str, &str); 30] = [
    ("--ytmusic-color-black1", "#212121"),
    ("--ytmusic-color-black2", "#181818"),
    ("--ytmusic-color-black3", "#030303"),
    ("--ytmusic-color-black4", "#030303"),
    ("--ytmusic-color-blackpure", "#000"),
    ("--dark-theme-background-color", "#212121"),
    ("--yt-spec-base-background", "#0f0f0f"),
    ("--yt-spec-raised-background", "#212121"),
    ("--yt-spec-menu-background", "#282828"),
    ("--yt-spec-static-brand-black", "#212121"),
    ("--yt-spec-static-overlay-background-solid", "#000"),
    ("--yt-spec-general-background-a", "#181818"),
    ("--yt-spec-general-background-b", "#0f0f0f"),
    ("--yt-spec-general-background-c", "#030303"),
    ("--yt-spec-snackbar-background", "#030303"),
    ("--yt-spec-filled-button-text", "#030303"),
    ("--yt-spec-black-1", "#282828"),
    ("--yt-spec-black-2", "#1f1f1f"),
    ("--yt-spec-black-3", "#161616"),
    ("--yt-spec-black-4", "#0d0d0d"),
    ("--yt-spec-black-pure", "#000"),
    ("--yt-spec-black-1-alpha-98", "rgba(40,40,40,0.98)"),
    ("--yt-spec-black-1-alpha-95", "rgba(40,40,40,0.95)"),
    ("--paper-toast-background-color", "#323232"),
    ("--ytmusic-search-background", "#030303"),
    ("--paper-dialog-background-color", "#212121"),
    ("--ytmusic-background", "#030303"),
    ("--ytmusic-nav-bar-background", "#030303"),
    ("--ytmusic-player-bar-background", "#212121"),
    ("--ytmusic-guide-background", "#030303"),
];

/// Backgrounds blended `share` percent towards `key`.
fn tinted([r, g, b]: [u8; 3], share: u8) -> String {
    let key = format!("#{r:02x}{g:02x}{b:02x}");
    let rest = 100 - share;
    let mut css = String::from("html{");
    for (variable, default) in BACKGROUNDS {
        css.push_str(&format!(
            "{variable}:color-mix(in srgb,{default} {rest}%,{key} {share}%)!important;"
        ));
    }
    css.push_str(&format!(
        "}}body,ytmusic-app{{background:color-mix(in srgb,#030303 {rest}%,{key} {share}%)!important}}"
    ));
    css
}

/// The CSS for a scheme (empty for Dark: nothing to change).
pub fn scheme_css(theme: ColorTheme) -> String {
    match theme {
        ColorTheme::Dark => String::new(),
        ColorTheme::DarkBlue | ColorTheme::Gray => theme
            .tint()
            .map_or_else(String::new, |(key, share)| tinted(key, share)),
        // Invert the page, and invert pictures and video again so they keep
        // their real colours (inverting twice is exact; `hue-rotate` is not,
        // so it is not used for them). Only the media elements themselves:
        // a wrapper too would invert a third time. Then two fix-ups:
        // * the logo (white text) gets only a hue turn, so its text ends up
        //   dark and its red icon stays red;
        // * the red progress bar is set to cyan, which the page inversion
        //   turns back into red.
        ColorTheme::Light => concat!(
            "html{filter:invert(1)!important;background:#fff!important}",
            "img,video,canvas{filter:invert(1)!important}",
            "img.logo{filter:hue-rotate(180deg)!important}",
            "#progress-bar,ytmusic-player-bar{--paper-progress-active-color:#00ffcc!important;",
            "--paper-slider-active-color:#00ffcc!important;--paper-slider-knob-color:#00ffcc!important}"
        )
        .to_owned(),
    }
}

/// The custom CSS files, joined. Files that cannot be read are skipped
/// with a warning.
pub fn custom_css<P: AsRef<Path>>(paths: &[P]) -> String {
    paths
        .iter()
        .filter_map(|path| match std::fs::read_to_string(path.as_ref()) {
            Ok(css) => Some(css),
            Err(e) => {
                eprintln!("[themes] cannot read {}: {e}", path.as_ref().display());
                None
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Everything to add to the page: the scheme, then the custom files (so a
/// custom file can override the scheme).
pub fn page_css<P: AsRef<Path>>(theme: ColorTheme, custom: &[P]) -> String {
    let scheme = scheme_css(theme);
    let files = custom_css(custom);
    match (scheme.is_empty(), files.is_empty()) {
        (true, _) => files,
        (false, true) => scheme,
        (false, false) => format!("{scheme}\n{files}"),
    }
}

/// Ask for a CSS file to add as a theme (Options > Visual tweaks > Theme,
/// and the settings window). `None` if cancelled. Call it on the main thread.
pub fn pick_css_file() -> Option<std::path::PathBuf> {
    #[cfg(windows)]
    {
        rfd::FileDialog::new()
            .set_title("Import a CSS theme")
            .add_filter("CSS", &["css"])
            .pick_file()
    }
    // Linux: GTK's file chooser. The settings window process has not
    // loaded GTK yet, so it is started here if needed.
    #[cfg(not(windows))]
    {
        use gtk::prelude::{DialogExt, FileChooserExt, GtkWindowExt};
        if !gtk::is_initialized_main_thread() && gtk::init().is_err() {
            eprintln!("[themes] no display for the file dialog");
            return None;
        }
        let dialog = gtk::FileChooserDialog::with_buttons(
            Some("Import a CSS theme"),
            None::<&gtk::Window>,
            gtk::FileChooserAction::Open,
            &[
                ("Cancel", gtk::ResponseType::Cancel),
                ("Open", gtk::ResponseType::Accept),
            ],
        );
        let filter = gtk::FileFilter::new();
        filter.set_name(Some("CSS"));
        filter.add_pattern("*.css");
        dialog.add_filter(filter);
        let picked = (dialog.run() == gtk::ResponseType::Accept)
            .then(|| dialog.filename())
            .flatten();
        dialog.close();
        // Let GTK remove the closed dialog from the screen.
        while gtk::events_pending() {
            gtk::main_iteration();
        }
        picked
    }
}

/// JavaScript that puts `css` into the page as `<style id="perry-theme">`,
/// replacing an earlier one, on YouTube Music only (not the Google sign-in
/// pages). Safe for any CSS text: it travels as a JSON
/// string. Works before `<head>` exists (it waits for the DOM).
pub fn style_script(css: &str) -> String {
    let css = serde_json::Value::from(css);
    format!(
        "(() => {{ if (location.hostname !== 'music.youtube.com') return; \
         const css = {css}; const apply = () => {{ \
         let s = document.getElementById('perry-theme'); \
         if (!s) {{ s = document.createElement('style'); s.id = 'perry-theme'; \
         document.head.appendChild(s); }} s.textContent = css; }}; \
         if (document.head) apply(); \
         else document.addEventListener('DOMContentLoaded', apply, {{ once: true }}); }})();"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_tinted_dark_themes_have_a_tint() {
        assert_eq!(ColorTheme::DarkBlue.tint(), Some(([0x1a, 0x3a, 0x7a], 30)));
        assert_eq!(ColorTheme::Gray.tint(), Some(([0x5a, 0x5a, 0x5a], 35)));
        assert_eq!(
            (ColorTheme::Dark.tint(), ColorTheme::Light.tint()),
            (None, None)
        );
        assert!(scheme_css(ColorTheme::DarkBlue).contains("#1a3a7a 30%"));
    }

    #[test]
    fn dark_changes_nothing() {
        assert_eq!(scheme_css(ColorTheme::Dark), "");
        assert_eq!(page_css::<&str>(ColorTheme::Dark, &[]), "");
    }

    #[test]
    fn tinted_schemes_mix_every_background() {
        for theme in [ColorTheme::DarkBlue, ColorTheme::Gray] {
            let css = scheme_css(theme);
            for (variable, _) in BACKGROUNDS {
                assert!(
                    css.contains(&format!("{variable}:color-mix(")),
                    "{theme:?} {variable}"
                );
            }
        }
        assert!(scheme_css(ColorTheme::DarkBlue).contains("#1a3a7a 30%"));
    }

    #[test]
    fn light_inverts_the_page_but_not_pictures() {
        let css = scheme_css(ColorTheme::Light);
        assert!(css.starts_with("html{filter:invert(1)"));
        assert!(css.contains("img,video"));
        assert!(!ColorTheme::Light.is_dark());
        assert!(ColorTheme::Gray.is_dark());
    }

    #[test]
    fn custom_files_follow_the_scheme_and_missing_ones_are_skipped() {
        let dir = std::env::temp_dir().join(format!("perry-themes-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let file = dir.join("mine.css");
        std::fs::write(&file, "body{color:red}").expect("write");

        let css = page_css(ColorTheme::Gray, &[file.clone(), dir.join("missing.css")]);
        assert!(css.ends_with("\nbody{color:red}"));
        assert!(css.starts_with("html{"));
        assert_eq!(page_css(ColorTheme::Dark, &[file]), "body{color:red}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn style_script_carries_css_safely() {
        let js = style_script("a{content:\"</style>\"}");
        assert!(js.contains(r#"const css = "a{content:\"</style>\"}";"#));
        assert!(js.contains("perry-theme"));
    }

    #[test]
    fn config_names() {
        let json = serde_json::to_value(ColorTheme::DarkBlue).expect("json");
        assert_eq!(json, "darkBlue");
        let back: ColorTheme = serde_json::from_str("\"gray\"").expect("parse");
        assert_eq!(back, ColorTheme::Gray);
        assert_eq!(
            ColorTheme::ALL.map(ColorTheme::label),
            ["Dark", "Light", "Dark blue", "Gray"]
        );
    }
}
