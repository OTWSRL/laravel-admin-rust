//! The admin's settings.

use laravel::config::Section;

/// The admin's settings, which an application overrides with environment variables or with
/// `config.section_mut::<AdminConfig>()` in `with_config`.
#[derive(Debug, Clone, Section)]
pub struct AdminConfig {
    /// The path the admin lives under, without slashes around it.
    #[env("ADMIN_PATH", default = "admin")]
    pub path: String,
    /// The name shown in the admin. Left unset, it is the name of the brand the crate ships
    /// with, as are the four settings below: the admin's provider fills each one a site leaves
    /// alone, so once the application has started the name is never empty.
    #[env("ADMIN_NAME", default = "")]
    pub name: String,
    /// A picture the application serves, such as `/images/logo.svg`, shown on the sign-in page
    /// in place of the name.
    #[env("ADMIN_LOGO")]
    pub logo: Option<String>,
    /// The browser tab's icon: a picture the application serves, such as `/images/icon.png`.
    #[env("ADMIN_ICON")]
    pub icon: Option<String>,
    /// The colour of buttons, links and the current menu item, as `#rrggbb`.
    #[env("ADMIN_COLOR")]
    pub color: Option<String>,
    /// The line at the foot of every screen, in place of the admin's own.
    #[env("ADMIN_FOOTER")]
    pub footer: Option<String>,
    /// The application's own sign-in page, such as `/login`. When it is set the admin has no
    /// sign-in page of its own: a guest is sent to this one, and whatever it asks for, a second
    /// factor included, is asked of everyone who enters the admin.
    #[env("ADMIN_LOGIN")]
    pub login: Option<String>,
    /// Lets the admin run on cookie sessions. A cookie session lives in the browser alone, so
    /// signing out can't end a copy of it. The admin refuses to start on them unless this is
    /// set.
    #[env("ADMIN_COOKIE_SESSIONS", default = false)]
    pub cookie_sessions: bool,
    /// Whether the Users and Roles screens, and any screen that asks for it, take changes only
    /// from someone who typed their password in the last fifteen minutes. Switch it off only
    /// where users sign in without a password, and ask for whatever they sign in with instead,
    /// in the middleware given to the admin.
    #[env("ADMIN_CONFIRM_PASSWORD", default = true)]
    pub confirm_password: bool,
    /// Whether whoever holds the `unfiltered_html` capability saves the HTML they write as
    /// they wrote it, scripts and styles included, as in WordPress. Switched off, everyone's
    /// formatted text is filtered when it is saved, as WordPress's `DISALLOW_UNFILTERED_HTML`
    /// does. What is already stored stays as it is.
    #[env("ADMIN_UNFILTERED_HTML", default = true)]
    pub unfiltered_html: bool,
    /// How many uploads may be on their way at once in one copy of the application, for
    /// everyone together: a whole number from 1 up, written in digits. Each upload on its way
    /// can hold the largest file its resource takes in the copy's temporary folder. One person
    /// has two of these places at most, whatever this says.
    #[env("ADMIN_UPLOADS_AT_ONCE", default = "4")]
    pub uploads_at_once: String,
}

/// First segments the framework serves itself. An admin under one of them would be hidden
/// behind it, or hide it.
const RESERVED: [&str; 1] = ["vendor"];

fn plain(part: &str) -> bool {
    !part.is_empty() && part.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// The longest a picture's path or the footer's line may be.
const LONGEST: usize = 200;

/// Whether this is the path of a file on this site: a slash, then segments of letters, digits,
/// `-`, `_` and `.`, none of them made of dots alone. An address with a host, a scheme, a query
/// or anything to decode is not one.
fn file_here(path: &str) -> bool {
    path.len() <= LONGEST
        && path.strip_prefix('/').is_some_and(|rest| {
            rest.split('/').all(|part| {
                part.chars().any(|c| c != '.')
                    && part
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
            })
        })
}

impl AdminConfig {
    /// Whether the path is made of plain segments: letters, digits, `-` and `_`, with single
    /// slashes between them.
    #[must_use]
    pub fn has_plain_path(&self) -> bool {
        self.path.split('/').all(plain)
            && !RESERVED
                .iter()
                .any(|reserved| self.path.split('/').next() == Some(reserved))
    }

    /// Whether the application's own sign-in page, when one is named, is a plain path on this
    /// site such as `/login` or `/account/sign-in`.
    #[must_use]
    pub fn has_plain_login(&self) -> bool {
        self.login
            .as_deref()
            .is_none_or(|login| login.strip_prefix('/').is_some_and(|rest| rest.split('/').all(plain)))
    }

    /// Whether the logo and the icon, when they are named, are files on this site.
    #[must_use]
    pub fn has_pictures_here(&self) -> bool {
        [&self.logo, &self.icon]
            .into_iter()
            .all(|picture| picture.as_deref().is_none_or(file_here))
    }

    /// Whether the colour, when one is named, is `#` and six hexadecimal digits. It is written
    /// into the page's style, which takes nothing else.
    #[must_use]
    pub fn has_plain_color(&self) -> bool {
        self.color.as_deref().is_none_or(|color| {
            color
                .strip_prefix('#')
                .is_some_and(|digits| digits.len() == 6 && digits.chars().all(|c| c.is_ascii_hexdigit()))
        })
    }

    /// Whether the footer's line, when one is given, is a line: no longer than a line is, and
    /// with nothing in it but what is printed.
    #[must_use]
    pub fn has_plain_footer(&self) -> bool {
        self.footer
            .as_deref()
            .is_none_or(|footer| footer.chars().count() <= LONGEST && !footer.chars().any(char::is_control))
    }

    /// How many uploads may be on their way at once in one copy, when the setting says so in
    /// digits and the number is 1 or more. Anything else is no number of places: no sign, no
    /// space, no fraction, nothing a parser might read more kindly than a person would.
    #[must_use]
    pub fn uploads_at_once(&self) -> Option<usize> {
        let digits = !self.uploads_at_once.is_empty() && self.uploads_at_once.bytes().all(|byte| byte.is_ascii_digit());

        self.uploads_at_once
            .parse::<u32>()
            .ok()
            .filter(|places| digits && *places >= 1)
            .and_then(|places| usize::try_from(places).ok())
    }

    /// Whether the application's own sign-in page, when one is named, is outside the admin. A
    /// page inside it would need a signed-in user, and a guest sent there would be sent on to it
    /// again without end.
    #[must_use]
    pub fn has_login_outside(&self) -> bool {
        let root = self.root();

        self.login.as_deref().is_none_or(|login| {
            login
                .strip_prefix(&root)
                .is_none_or(|rest| !rest.is_empty() && !rest.starts_with('/'))
        })
    }

    /// Where a guest signs in: the application's own page when one is named, or the admin's.
    #[must_use]
    pub fn sign_in(&self) -> String {
        self.login.clone().unwrap_or_else(|| self.url("login"))
    }

    /// The admin's root, such as `/admin`.
    #[must_use]
    pub fn root(&self) -> String {
        format!("/{}", self.path)
    }

    /// A path inside the admin, such as `/admin/users` for `users`.
    #[must_use]
    pub fn url(&self, path: &str) -> String {
        let path = path.trim_matches('/');
        if path.is_empty() {
            self.root()
        } else {
            format!("{}/{path}", self.root())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(path: &str, login: Option<&str>) -> AdminConfig {
        AdminConfig {
            path: path.to_owned(),
            name: "Test".to_owned(),
            logo: None,
            icon: None,
            color: None,
            footer: None,
            login: login.map(str::to_owned),
            cookie_sessions: false,
            confirm_password: true,
            unfiltered_html: true,
            uploads_at_once: "4".to_owned(),
        }
    }

    #[test]
    fn the_places_for_uploads_are_a_whole_number_from_one_up_in_digits() {
        let places = |said: &str| {
            let mut named = settings("admin", None);
            named.uploads_at_once = said.to_owned();
            named.uploads_at_once()
        };

        for (said, expected) in [
            ("1", 1),
            ("4", 4),
            ("250", 250),
            ("007", 7),
            ("4294967295", 4_294_967_295),
        ] {
            assert_eq!(places(said), Some(expected), "{said}");
        }
        for other in [
            "",
            "0",
            "00",
            "-1",
            "+4",
            " 4",
            "4 ",
            "4.0",
            "4,000",
            "1e2",
            "0x4",
            "four",
            "true",
            "null",
            "４",
            "4294967296",
            "99999999999999999999",
        ] {
            assert_eq!(places(other), None, "{other:?}");
        }
    }

    #[test]
    fn a_picture_is_a_file_on_this_site() {
        for here in [
            "/logo.svg",
            "/images/brand/logo-2x.png",
            "/a_b/icon.ico",
            "/v1.2/logo.svg",
        ] {
            let mut named = settings("admin", None);
            named.logo = Some(here.to_owned());
            named.icon = Some(here.to_owned());
            assert!(named.has_pictures_here(), "{here}");
        }
        let long = format!("/{}.svg", "a".repeat(200));
        for elsewhere in [
            "",
            "logo.svg",
            "//cdn.example/logo.svg",
            "https://cdn.example/logo.svg",
            "/\\cdn.example/logo.svg",
            "/images/../../logo.svg",
            "/images/./logo.svg",
            "/images//logo.svg",
            "/images/",
            "/logo.svg?x=1",
            "/logo.svg?x",
            "/logo.svg?",
            "/logo;x.svg",
            "/logo.svg&x",
            "/@cdn.example/logo.svg",
            "/logo:8080.svg",
            "/logo.svg#x",
            "/logo%2esvg",
            "/lo go.svg",
            "/logo.svg\" onerror=\"x",
            "data:image/svg+xml,x",
            "javascript:alert(1)",
            "/logo\n.svg",
            long.as_str(),
        ] {
            for which in 0..2 {
                let mut named = settings("admin", None);
                let picture = Some(elsewhere.to_owned());
                if which == 0 {
                    named.logo = picture
                } else {
                    named.icon = picture
                }
                assert!(!named.has_pictures_here(), "{elsewhere:?}");
            }
        }
    }

    #[test]
    fn a_colour_is_six_hexadecimal_digits() {
        for colour in ["#3858e9", "#FFFFFF", "#000000", "#aB09cd"] {
            let mut named = settings("admin", None);
            named.color = Some(colour.to_owned());
            assert!(named.has_plain_color(), "{colour}");
        }
        for other in [
            "",
            "3858e9",
            "#fff",
            "#3858e9ff",
            "#3858eg",
            "red",
            "#3858e9;background:url(//x)",
            "rgb(1,2,3)",
            "var(--x)",
            " #3858e9",
            "#3858e9 ",
            "#３８５８e9",
        ] {
            let mut named = settings("admin", None);
            named.color = Some(other.to_owned());
            assert!(!named.has_plain_color(), "{other:?}");
        }
    }

    #[test]
    fn the_footer_is_one_line_of_text() {
        let mut named = settings("admin", None);
        named.footer = Some("Made by Gloo <b>&</b> friends. ".to_owned());
        assert!(named.has_plain_footer());
        named.footer = Some(String::new());
        assert!(named.has_plain_footer(), "an empty line is no footer");
        for other in ["two\nlines", "a\ttab", "a\u{0}b", "a\u{9b}b"] {
            named.footer = Some(other.to_owned());
            assert!(!named.has_plain_footer(), "{other:?}");
        }
        named.footer = Some("é".repeat(200));
        assert!(named.has_plain_footer());
        named.footer = Some("é".repeat(201));
        assert!(!named.has_plain_footer());
    }

    #[test]
    fn the_path_is_made_of_plain_segments() {
        for plain in ["admin", "site/admin", "back-office", "a_b/c-d"] {
            assert!(settings(plain, None).has_plain_path(), "{plain}");
        }
        for refused in [
            "",
            "/admin",
            "admin/",
            "admin//x",
            "admin/{id}",
            "admin/*",
            "ad min",
            "../admin",
            "admin?x",
        ] {
            assert!(!settings(refused, None).has_plain_path(), "{refused}");
        }
    }

    #[test]
    fn the_path_stays_out_of_the_frameworks_own() {
        // `/vendor/admin/app.js` is the admin's own script: an admin there would answer for it.
        assert!(!settings("vendor", None).has_plain_path());
        assert!(!settings("vendor/admin", None).has_plain_path());
        assert!(settings("my/vendor", None).has_plain_path());
        assert!(settings("vendors", None).has_plain_path());
    }

    #[test]
    fn the_applications_own_sign_in_is_a_plain_path_on_this_site() {
        assert!(settings("admin", None).has_plain_login());
        for plain in ["/login", "/account/sign-in"] {
            assert!(settings("admin", Some(plain)).has_plain_login(), "{plain}");
            assert_eq!(settings("admin", Some(plain)).sign_in(), plain);
        }
        for refused in [
            "login",
            "//evil.example",
            "https://evil.example/login",
            "/login?next=x",
            "/",
            "",
            "/a//b",
            "/a/../b",
        ] {
            assert!(!settings("admin", Some(refused)).has_plain_login(), "{refused}");
        }
        assert_eq!(settings("admin", None).sign_in(), "/admin/login");
    }

    #[test]
    fn the_applications_own_sign_in_is_outside_the_admin() {
        assert!(settings("admin", None).has_login_outside());
        for outside in ["/login", "/administrator", "/admin-login", "/account/admin"] {
            assert!(settings("admin", Some(outside)).has_login_outside(), "{outside}");
        }
        for inside in ["/admin", "/admin/login", "/admin/logout", "/admin/users/new"] {
            assert!(!settings("admin", Some(inside)).has_login_outside(), "{inside}");
        }
        assert!(!settings("site/admin", Some("/site/admin/login")).has_login_outside());
        assert!(settings("site/admin", Some("/site/login")).has_login_outside());
    }
}
