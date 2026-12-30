//! The Packages screen: what the application is built from, read from its `Cargo.lock`.
//!
//! A Rust application's packages are compiled in, so the screen only shows them. Adding and
//! removing one is an edit of `Cargo.toml` and a build.

use laravel::prelude::Request;

use crate::capability::LIST_PACKAGES;
use crate::registry::Admin;
use crate::resource::{Action, Column, ListQuery, Listing, Resource, Row, View};

/// The framework's own crate. A crate that depends on it is a Laravel package.
const FRAMEWORK: &str = "laravel-rust";

/// What this crate's publisher puts before the names of its crates: this crate's own name up to
/// its first hyphen. The screen shows those crates without it, so that an admin running under
/// another name doesn't say on this screen whose it is.
fn publisher() -> &'static str {
    let name = env!("CARGO_PKG_NAME");
    name.find('-').map_or("", |hyphen| &name[..=hyphen])
}

/// The name a crate is shown by.
fn shown(name: &str) -> &str {
    match name.strip_prefix(publisher()) {
        Some(rest) if !rest.is_empty() => rest,
        _ => name,
    }
}

/// The key of the view that shows the framework and the Laravel packages only.
const LARAVEL: &str = "laravel";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    Framework,
    Laravel,
    Crate,
}

impl Kind {
    const fn label(self) -> &'static str {
        match self {
            Self::Framework => "Framework",
            Self::Laravel => "Laravel package",
            Self::Crate => "Rust crate",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Package {
    name: String,
    version: String,
    source: &'static str,
    kind: Kind,
}

/// The application's direct dependencies, as [`packages!`](crate::packages) reads them when the
/// application is built.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Packages(Vec<Package>);

/// One `[[package]]` of a lock file.
#[derive(Default)]
struct Entry<'a> {
    name: &'a str,
    version: &'a str,
    source: Option<&'a str>,
    dependencies: Vec<&'a str>,
}

fn quoted(text: &str) -> Option<&str> {
    text.strip_prefix('"')?.strip_suffix('"')
}

/// The packages of a `Cargo.lock`. Cargo writes the file itself, in one fixed layout: a
/// `[[package]]` line, then `key = "value"` lines and a `dependencies` list with one name on
/// each line.
fn entries(lock: &str) -> Vec<Entry<'_>> {
    let mut entries: Vec<Entry<'_>> = Vec::new();
    let (mut inside, mut listing) = (false, false);
    for line in lock.lines().map(str::trim) {
        if line.starts_with('[') {
            // Another table, such as `[metadata]`, ends the packages.
            inside = line == "[[package]]";
            listing = false;
            if inside {
                entries.push(Entry::default());
            }
            continue;
        }
        let Some(entry) = entries.last_mut().filter(|_| inside) else {
            continue;
        };
        if listing {
            match quoted(line.trim_end_matches(',')) {
                Some(dependency) => entry.dependencies.push(dependency),
                None => listing = false,
            }
            continue;
        }
        match line.split_once(" = ") {
            Some(("name", value)) => entry.name = quoted(value).unwrap_or_default(),
            Some(("version", value)) => entry.version = quoted(value).unwrap_or_default(),
            Some(("source", value)) => entry.source = quoted(value),
            Some(("dependencies", "[")) => listing = true,
            _ => {}
        }
    }

    entries
}

/// Where a package came from, in a word.
fn source(source: Option<&str>) -> &'static str {
    match source {
        None => "local",
        Some("registry+https://github.com/rust-lang/crates.io-index" | "sparse+https://index.crates.io/") => {
            "crates.io"
        }
        Some(source) if source.starts_with("git+") => "git",
        Some(source) if source.starts_with("path+") => "local",
        Some(source) if source.starts_with("registry+") || source.starts_with("sparse+") => "registry",
        Some(_) => "other",
    }
}

impl Packages {
    /// The direct dependencies of the package named `application`, from the text of the
    /// `Cargo.lock` it was built with. Use [`packages!`](crate::packages), which fills in both.
    #[must_use]
    pub fn from_lock(application: &str, lock: &str) -> Self {
        let entries = entries(lock);
        // The application is built from its own folder, so its entry names no source. A
        // package of the same name from a registry or a repository is another package.
        let Some(root) = entries
            .iter()
            .find(|entry| entry.name == application && entry.source.is_none())
        else {
            return Self::default();
        };
        let mut packages: Vec<Package> = root
            .dependencies
            .iter()
            .filter_map(|dependency| {
                // A dependency is written `name`, or `name version` when two versions are in use.
                let mut parts = dependency.split_whitespace();
                let (name, version) = (parts.next()?, parts.next());
                let entry = entries
                    .iter()
                    .find(|entry| entry.name == name && version.is_none_or(|version| entry.version == version))?;
                let kind = if entry.name == FRAMEWORK {
                    Kind::Framework
                } else if entry
                    .dependencies
                    .iter()
                    .any(|needed| needed.split_whitespace().next() == Some(FRAMEWORK))
                {
                    Kind::Laravel
                } else {
                    Kind::Crate
                };

                Some(Package {
                    name: shown(entry.name).to_owned(),
                    version: entry.version.to_owned(),
                    source: source(entry.source),
                    kind,
                })
            })
            .collect();
        packages.sort_by(|a, b| (a.kind, &a.name).cmp(&(b.kind, &b.name)));

        Self(packages)
    }

    /// How many packages there are.
    #[must_use]
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Whether there are no packages.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// Reads the application's direct dependencies from its `Cargo.lock` while it is built, for the
/// admin's Packages screen:
///
/// ```ignore
/// .with_services(|app| {
///     app.admin().packages(otwdesign_admin::packages!());
/// })
/// ```
///
/// The lock file is looked for beside the application's `Cargo.toml`. In a workspace it sits
/// higher up: `packages!("../Cargo.lock")`.
#[macro_export]
macro_rules! packages {
    () => {
        $crate::packages!("Cargo.lock")
    };
    ($lock:literal) => {
        $crate::Packages::from_lock(
            env!("CARGO_PKG_NAME"),
            include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/", $lock)),
        )
    };
}

/// The packages, at `{admin}/packages`. A list only: nothing here can be changed.
pub(crate) struct Screen;

impl Resource for Screen {
    fn slug(&self) -> &str {
        "packages"
    }

    fn label(&self) -> &str {
        "Packages"
    }

    fn noun(&self) -> (&str, &str) {
        ("package", "packages")
    }

    fn capability(&self, _: Action<'_>) -> &str {
        LIST_PACKAGES
    }

    fn columns(&self) -> Vec<Column> {
        vec![
            Column::new("name", "Package").sortable(),
            Column::new("version", "Version"),
            Column::new("kind", "Kind"),
            Column::new("source", "Source"),
        ]
    }

    fn searchable(&self) -> bool {
        true
    }

    async fn views(&self, _: &Request) -> laravel::Result<Vec<View>> {
        let admin = laravel::resolve::<Admin>().await?;
        let laravel = admin
            .installed()
            .0
            .iter()
            .filter(|package| package.kind != Kind::Crate)
            .count();

        Ok(vec![View::new(LARAVEL, "Laravel packages").count(laravel as u64)])
    }

    async fn list(&self, _: &Request, query: &ListQuery) -> laravel::Result<Listing> {
        let admin = laravel::resolve::<Admin>().await?;
        let search = query.search.as_deref().map(str::to_lowercase);
        let mut shown: Vec<&Package> = admin
            .installed()
            .0
            .iter()
            .filter(|package| query.view.as_deref() != Some(LARAVEL) || package.kind != Kind::Crate)
            .filter(|package| {
                search
                    .as_deref()
                    .is_none_or(|search| package.name.to_lowercase().contains(search))
            })
            .collect();
        match &query.sort {
            Some(sort) if sort.descending => shown.sort_by(|a, b| b.name.cmp(&a.name)),
            Some(_) => shown.sort_by(|a, b| a.name.cmp(&b.name)),
            None => {}
        }
        let total = shown.len() as u64;
        let rows = shown
            .into_iter()
            .enumerate()
            .skip(query.offset() as usize)
            .take(query.per_page as usize)
            .map(|(place, package)| {
                // The row's id is its place in the list: the list offers nothing to do with a
                // row, and two crates can be shown by one name, which would make one id of two.
                Row::new(place + 1)
                    .cell("name", &package.name)
                    .cell("version", &package.version)
                    .cell("kind", package.kind.label())
                    .cell("source", package.source)
            })
            .collect();

        Ok(Listing { rows, total })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOCK: &str = r#"# This file is automatically @generated by Cargo.
version = 4

[[package]]
name = "blog"
version = "0.1.0"
dependencies = [
 "laravel-rust",
 "serde 1.0.200",
 "shop-admin",
 "spatie-laravel-permission",
 "widgets",
 "gone",
]

[[package]]
name = "laravel-rust"
version = "0.4.0"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "aa"
dependencies = [
 "serde 1.0.200",
]

[[package]]
name = "serde"
version = "0.9.0"
source = "registry+https://github.com/rust-lang/crates.io-index"

[[package]]
name = "serde"
version = "1.0.200"
source = "registry+https://github.com/rust-lang/crates.io-index"

[[package]]
name = "shop-admin"
version = "0.2.0"
dependencies = [
 "laravel-rust",
]

[[package]]
name = "spatie-laravel-permission"
version = "0.1.7"
source = "registry+https://github.com/rust-lang/crates.io-index"
dependencies = [
 "laravel-rust",
 "serde 1.0.200",
]

[[package]]
name = "transitive-only"
version = "9.9.9"
source = "registry+https://github.com/rust-lang/crates.io-index"

[[package]]
name = "widgets"
version = "3.1.4"
source = "git+https://example.test/widgets#abc123"

[metadata]
name = "not-a-package"
"#;

    fn shown(packages: &Packages) -> Vec<(&str, &str, &str, &str)> {
        packages
            .0
            .iter()
            .map(|package| {
                (
                    package.name.as_str(),
                    package.version.as_str(),
                    package.kind.label(),
                    package.source,
                )
            })
            .collect()
    }

    #[test]
    fn a_source_is_named_for_what_it_is_and_not_for_how_it_starts() {
        for (written, shown) in [
            (None, "local"),
            (
                Some("registry+https://github.com/rust-lang/crates.io-index"),
                "crates.io",
            ),
            (Some("sparse+https://index.crates.io/"), "crates.io"),
            // An address that begins as the public registry's does is another registry.
            (
                Some("registry+https://github.com/rust-lang/crates.io-index-evil"),
                "registry",
            ),
            (Some("sparse+https://crates.example.test/index/"), "registry"),
            (Some("git+https://example.test/crate.git#0123abc"), "git"),
            (Some("path+file:///srv/crates/thing"), "local"),
            (Some("something else"), "other"),
        ] {
            assert_eq!(source(written), shown, "{written:?}");
        }
    }

    #[test]
    fn the_applications_direct_dependencies_are_read_from_its_lock_file() {
        let packages = Packages::from_lock("blog", LOCK);

        assert_eq!(
            shown(&packages),
            [
                ("laravel-rust", "0.4.0", "Framework", "crates.io"),
                ("shop-admin", "0.2.0", "Laravel package", "local"),
                ("spatie-laravel-permission", "0.1.7", "Laravel package", "crates.io"),
                ("serde", "1.0.200", "Rust crate", "crates.io"),
                ("widgets", "3.1.4", "Rust crate", "git"),
            ],
            "the framework, then the Laravel packages, then the rest; the version named is the one shown"
        );
    }

    #[test]
    fn an_application_the_lock_file_does_not_name_has_no_packages() {
        assert!(Packages::from_lock("shop", LOCK).is_empty());
        assert!(Packages::from_lock("blog", "").is_empty());
        assert!(Packages::from_lock("not-a-package", LOCK).is_empty());
        assert_eq!(Packages::from_lock("blog", LOCK).len(), 5);
    }

    #[test]
    fn this_crates_own_lock_file_is_read() {
        let packages = crate::packages!();
        // This crate is among them too: its own tests ask for it with the tools for tests.
        let names: Vec<&str> = packages
            .0
            .iter()
            .map(|package| package.name.as_str())
            .filter(|name| *name != super::shown(env!("CARGO_PKG_NAME")))
            .collect();

        assert_eq!(names[..2], ["laravel-rust", "spatie-laravel-permission"]);
        assert!(names.contains(&"serde"));
    }
}
