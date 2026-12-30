//! The brand the crate ships with: what the admin is called and how it looks on a site that
//! sets nothing.
//!
//! It is the folder `brand/` beside `src/`: `brand.json`, and in `brand/public/` the pictures
//! it names, which the frontend's build copies into `dist/` and the admin serves with its own
//! files. A crate published under another name ships another folder, and nothing else differs.
//! Each value is the default of a setting, so a site's own `ADMIN_…` variable still wins.

use serde::Deserialize;

use crate::config::AdminConfig;

/// `brand/brand.json`, as it was when the crate was built.
const SHIPPED: &str = include_str!("../brand/brand.json");

/// Where the admin's own files are served, the brand's pictures among them.
const FILES: &str = "/vendor/admin";

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Brand {
    /// The name every screen, page title and the footer show.
    name: String,
    /// The colour of buttons, links and the current menu item, as `#rrggbb`.
    color: Option<String>,
    /// The line at the foot of every screen, in place of the admin's own.
    footer: Option<String>,
    /// The sign-in page's picture: a file of `brand/public/`, such as `logo.svg`.
    logo: Option<String>,
    /// The browser tab's icon: a file of `brand/public/`, such as `icon.png`.
    icon: Option<String>,
}

/// Whether this names one file of the folder: letters, digits, `-`, `_` and `.`, and not dots
/// alone.
fn one_file(name: &str) -> bool {
    name.chars().any(|c| c != '.')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

impl Brand {
    /// The brand in `json`, when it is one: a name, and pictures named as files of the folder.
    /// The colour and the footer are judged with the settings they become.
    pub(crate) fn read(json: &str) -> laravel::Result<Self> {
        let brand: Self = serde_json::from_str(json)
            .map_err(|error| laravel::Error::msg(format!("the admin's brand/brand.json can't be read: {error}")))?;
        if brand.name.trim().is_empty() {
            return Err(laravel::Error::msg("the admin's brand/brand.json gives no name"));
        }
        for picture in [&brand.logo, &brand.icon].into_iter().flatten() {
            if !one_file(picture) {
                return Err(laravel::Error::msg(format!(
                    "the admin's brand/brand.json names `{picture}`, which is not a file of brand/public/"
                )));
            }
        }

        Ok(brand)
    }

    /// The brand the crate was built with.
    pub(crate) fn shipped() -> laravel::Result<Self> {
        Self::read(SHIPPED)
    }

    /// Gives each setting the site left alone the brand's value.
    pub(crate) fn fill(&self, settings: &mut AdminConfig) {
        if settings.name.trim().is_empty() {
            settings.name.clone_from(&self.name);
        }
        let served = |file: &String| format!("{FILES}/{file}");
        settings.logo = settings.logo.take().or_else(|| self.logo.as_ref().map(served));
        settings.icon = settings.icon.take().or_else(|| self.icon.as_ref().map(served));
        settings.color = settings.color.take().or_else(|| self.color.clone());
        settings.footer = settings.footer.take().or_else(|| self.footer.clone());
    }

    /// The pictures the brand names, as files of `brand/public/`.
    #[cfg(test)]
    fn pictures(&self) -> impl Iterator<Item = &String> {
        [&self.logo, &self.icon].into_iter().flatten()
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    fn unset() -> AdminConfig {
        AdminConfig {
            path: "admin".to_owned(),
            name: String::new(),
            logo: None,
            icon: None,
            color: None,
            footer: None,
            login: None,
            cookie_sessions: false,
            confirm_password: true,
            unfiltered_html: true,
            uploads_at_once: "4".to_owned(),
            lost_password: None,
            networks_inside: String::new(),
            timezone: "UTC".to_owned(),
        }
    }

    const ANOTHER: &str = r##"{
        "name": "Gloo Desk",
        "color": "#0a7d5c",
        "footer": "Made by Gloo.",
        "logo": "logo.svg",
        "icon": "icon-32.png"
    }"##;

    #[test]
    fn the_brand_the_crate_ships_is_whole() {
        let brand = Brand::shipped().expect("brand/brand.json");
        let mut settings = unset();
        brand.fill(&mut settings);
        assert!(!settings.name.is_empty());
        assert!(settings.has_pictures_here() && settings.has_plain_color() && settings.has_plain_footer());

        // Each picture it names is in the folder, and in `dist/`, where the frontend's build
        // puts it and the admin serves it from.
        let crate_folder = Path::new(env!("CARGO_MANIFEST_DIR"));
        for picture in brand.pictures() {
            for folder in ["brand/public", "dist"] {
                assert!(
                    crate_folder.join(folder).join(picture).is_file(),
                    "{folder}/{picture} is missing"
                );
            }
        }
    }

    #[test]
    fn a_brand_is_the_default_of_every_setting_a_site_leaves_alone() {
        let brand = Brand::read(ANOTHER).expect("a brand");

        let mut settings = unset();
        brand.fill(&mut settings);
        assert_eq!(settings.name, "Gloo Desk");
        assert_eq!(settings.logo.as_deref(), Some("/vendor/admin/logo.svg"));
        assert_eq!(settings.icon.as_deref(), Some("/vendor/admin/icon-32.png"));
        assert_eq!(settings.color.as_deref(), Some("#0a7d5c"));
        assert_eq!(settings.footer.as_deref(), Some("Made by Gloo."));
        assert!(settings.has_pictures_here() && settings.has_plain_color() && settings.has_plain_footer());

        // What the site set itself stays.
        let mut settings = unset();
        settings.name = "The Client".to_owned();
        settings.logo = Some("/images/client.svg".to_owned());
        settings.color = Some("#112233".to_owned());
        brand.fill(&mut settings);
        assert_eq!(settings.name, "The Client");
        assert_eq!(settings.logo.as_deref(), Some("/images/client.svg"));
        assert_eq!(settings.color.as_deref(), Some("#112233"));
        assert_eq!(settings.icon.as_deref(), Some("/vendor/admin/icon-32.png"));
        assert_eq!(settings.footer.as_deref(), Some("Made by Gloo."));
    }

    #[test]
    fn a_brand_that_is_not_one_is_refused() {
        for (broken, why) in [
            ("", "nothing"),
            ("{}", "no name"),
            (r##"{"name": "  "}"##, "an empty name"),
            (r##"{"name": "A", "colour": "#000000"}"##, "a key nobody reads"),
            (
                r##"{"name": "A", "logo": "../logo.svg"}"##,
                "a picture outside the folder",
            ),
            (
                r##"{"name": "A", "logo": "images/logo.svg"}"##,
                "a picture in a folder below",
            ),
            (
                r##"{"name": "A", "icon": "https://cdn.example/i.png"}"##,
                "a picture elsewhere",
            ),
            (r##"{"name": "A", "icon": ".."}"##, "dots alone"),
            (r##"{"name": "A", "icon": ""}"##, "no file"),
            (r##"{"name": "A", "logo": "logo.svg?x"}"##, "a query"),
        ] {
            assert!(Brand::read(broken).is_err(), "{why} was accepted");
        }
        // A colour that isn't one is read here and refused where every colour is judged.
        let brand = Brand::read(r##"{"name": "A", "color": "red"}"##).expect("a brand");
        let mut settings = unset();
        brand.fill(&mut settings);
        assert!(!settings.has_plain_color());
    }
}
