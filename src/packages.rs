//! The Packages screen: what the application is built from, read from its `Cargo.lock`.
//!
//! A Rust application's packages are compiled in, so the screen only shows them. Adding and
//! removing one is an edit of `Cargo.toml` and a build.

use std::borrow::Cow;
use std::fmt;

use laravel::prelude::Request;

use crate::capability::LIST_PACKAGES;
use crate::lock_file::{Kind, Line};
use crate::registry::Admin;
use crate::resource::{Action, Column, ListQuery, Listing, Resource, Row, View};

/// The key of the view that shows the framework and the Laravel packages only.
const LARAVEL: &str = "laravel";

/// The application's direct dependencies, as [`packages!`](crate::packages) reads them when the
/// application is built.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Packages {
    /// Their names and versions, one behind the other.
    pub(crate) text: Cow<'static, str>,
    pub(crate) lines: Cow<'static, [Line]>,
}

/// One of them, as the screen shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Package<'a> {
    name: &'a str,
    version: &'a str,
    source: &'static str,
    kind: Kind,
}

impl fmt::Debug for Packages {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.each()).finish()
    }
}

impl Packages {
    /// In the order the screen has them: the framework, the Laravel packages, then the rest, each by name.
    fn each(&self) -> impl Iterator<Item = Package<'_>> {
        self.lines.iter().map(|line| Package {
            name: line.name.read(&self.text),
            version: line.version.read(&self.text),
            source: line.source,
            kind: line.kind,
        })
    }

    /// How many packages there are.
    #[must_use]
    pub fn len(&self) -> usize {
        self.lines.len()
    }

    /// Whether there are no packages.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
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
/// higher up: `packages!("../Cargo.lock")`. Another file stops the build, with a sentence that says what is wrong with it:
///
/// ```compile_fail
/// otwdesign_admin::packages!("Cargo.toml");
/// ```
///
/// It is the compiler that reads the file. The program holds what the screen shows: each name and version, and in a word
/// what it is and where it came from.
#[macro_export]
macro_rules! packages {
    () => {
        $crate::packages!("Cargo.lock")
    };
    ($lock:literal) => {{
        // All of these are the compiler's: only what the last one holds gets into the program.
        const LOCK: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/", $lock));
        const FOUND: $crate::__lock_file::Found<{ $crate::__lock_file::room(LOCK) }> =
            match $crate::__lock_file::Found::read(env!("CARGO_PKG_NAME"), LOCK) {
                Ok(found) => found,
                Err($crate::__lock_file::Unread::NoLockFile) => panic!(
                    "{}",
                    concat!(
                        "`",
                        $lock,
                        "` is no lock file: it names no package. `packages!` takes the `Cargo.lock` of the application, by its \
                         way from the folder of the application's Cargo.toml, such as `../Cargo.lock` in a workspace."
                    )
                ),
                Err($crate::__lock_file::Unread::NotInIt) => panic!(
                    "{}",
                    concat!(
                        "`",
                        $lock,
                        "` is the lock file of something else: it doesn't name `",
                        env!("CARGO_PKG_NAME"),
                        "`. `packages!` takes the `Cargo.lock` of the application, by its way from the folder of the \
                         application's Cargo.toml, such as `../Cargo.lock` in a workspace."
                    )
                ),
            };
        const KEPT: $crate::__lock_file::Kept<{ FOUND.lines() }, { FOUND.bytes() }> =
            $crate::__lock_file::Kept::of(&FOUND, LOCK);
        const PACKAGES: $crate::Packages = KEPT.packages();
        PACKAGES
    }};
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
            .each()
            .filter(|package| package.kind != Kind::Crate)
            .count();

        Ok(vec![View::new(LARAVEL, "Laravel packages").count(laravel as u64)])
    }

    async fn list(&self, _: &Request, query: &ListQuery) -> laravel::Result<Listing> {
        let admin = laravel::resolve::<Admin>().await?;
        let search = query.search.as_deref().map(str::to_lowercase);
        let mut shown: Vec<Package<'_>> = admin
            .installed()
            .each()
            .filter(|package| query.view.as_deref() != Some(LARAVEL) || package.kind != Kind::Crate)
            .filter(|package| {
                search
                    .as_deref()
                    .is_none_or(|search| package.name.to_lowercase().contains(search))
            })
            .collect();
        match &query.sort {
            Some(sort) if sort.descending => shown.sort_by(|a, b| b.name.cmp(a.name)),
            Some(_) => shown.sort_by(|a, b| a.name.cmp(b.name)),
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
                    .cell("name", package.name)
                    .cell("version", package.version)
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

    #[test]
    fn what_the_compiler_reads_is_what_the_program_would() {
        let lock = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.lock")).unwrap();
        let packages = crate::packages!();

        assert_eq!(packages, Packages::from_lock(env!("CARGO_PKG_NAME"), &lock));
        let names: Vec<&str> = packages.each().map(|package| package.name).collect();
        assert_eq!(names[0], "laravel-rust");
        assert!(names.contains(&"serde"), "{packages:?}");
        assert_eq!(packages.len(), names.len());
    }
}
