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
}

impl AdminConfig {
    /// Whether the path is made of plain segments: letters, digits, `-` and `_`, with single
    /// slashes between them.
    #[must_use]
    pub fn has_plain_path(&self) -> bool {
        self.path
            .split('/')
            .all(|part| !part.is_empty() && part.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'))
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
