//! The admin's settings.

use laravel::config::Section;

/// The admin's settings, which an application overrides with environment variables or with
/// `config.section_mut::<AdminConfig>()` in `with_config`.
#[derive(Debug, Clone, Section)]
pub struct AdminConfig {
    /// The path the admin lives under, without slashes around it.
    #[env("ADMIN_PATH", default = "admin")]
    pub path: String,
    /// The name shown in the admin, which a white-labelled site replaces.
    #[env("ADMIN_NAME", default = "OTW Admin")]
    pub name: String,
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
}

/// First segments the framework serves itself. An admin under one of them would be hidden
/// behind it, or hide it.
const RESERVED: [&str; 1] = ["vendor"];

fn plain(part: &str) -> bool {
    !part.is_empty() && part.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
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
            login: login.map(str::to_owned),
            cookie_sessions: false,
            confirm_password: true,
            unfiltered_html: true,
        }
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
