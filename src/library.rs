//! The admin's library of files, as a form of any package asks it.

use std::sync::Arc;

use laravel::prelude::Request;

use crate::access::Access;
use crate::form::bounded;
use crate::registry::Admin;
use crate::resource::{Action, AnyResource, Attachment};

/// The admin's library of files, for someone who may choose from it: the resource named with
/// [`Admin::library`](crate::Admin::library), whichever package it came with.
///
/// It is how a package keeps a file of the library without knowing the library: the record's
/// id, in a column of the package's own.
///
/// ```ignore
/// // In `Resource::fields`, with the id the record holds now, if any:
/// if let Some(access) = Access::of(request)
///     && let Some(library) = Library::of(&access).await?
/// {
///     let mut cover = Field::attachment("cover", "Cover").pictures();
///     if let Some(id) = held
///         && let Some(file) = library.attachment(request, &id.to_string()).await?
///     {
///         cover = cover.shows(file);
///     }
///     fields.push(cover);
/// }
/// ```
#[derive(Clone, Debug)]
pub struct Library(Arc<dyn AnyResource>);

impl Library {
    /// The library, when the application has one and `access` may see its list, which is what
    /// lets a person choose from it. `None` otherwise: a form then has nothing to offer them.
    ///
    /// Asked of [`Access::of`], it is what the person might do when the request arrived. A save
    /// that waits for a row asks it again behind that row, of the person read again there.
    ///
    /// # Errors
    ///
    /// Fails when what the person may do can't be read.
    pub async fn of(access: &Access) -> laravel::Result<Option<Self>> {
        let admin = laravel::resolve::<Admin>().await?;
        let library = admin
            .library_slug()
            .and_then(|slug| admin.find(slug))
            .filter(|library| library.grid());

        Ok(match library {
            Some(library) if access.can(library.capability(Action::List)).await? => Some(Self(library)),
            _ => None,
        })
    }

    /// The file behind the record `id` of the library, for the person `request` is from, or
    /// `None` where there is no such file. Text that can't be a record's id names none, and the
    /// library isn't asked.
    ///
    /// # Errors
    ///
    /// The library's own error, when it can't say. Pass it on: taken for `None`, it would show
    /// the field empty, and the next save would take the file off the record.
    pub async fn attachment(&self, request: &Request, id: &str) -> laravel::Result<Option<Attachment>> {
        if !bounded(id) {
            return Ok(None);
        }

        self.0.attachment(request, id).await
    }
}
