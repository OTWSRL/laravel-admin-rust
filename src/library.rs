//! The admin's library of files, as a form of any package asks it.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use laravel::prelude::Request;

use crate::access::Access;
use crate::form::bounded;
use crate::registry::Admin;
use crate::resource::{Action, AnyResource, Attachment, Field, FieldKind};
use crate::user::IntegerKey;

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
///
/// A page of the site shows such a file with [`for_visitors`](Self::for_visitors).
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
        Ok(match named().await? {
            Some(library) if access.can(library.capability(Action::List)).await? => Some(Self(library)),
            _ => None,
        })
    }

    /// The library, when it is the resource at `slug`. Whoever calls this has asked for the right to see its list.
    pub(crate) async fn under(slug: &str) -> laravel::Result<Option<Self>> {
        Ok(named().await?.filter(|library| library.slug() == slug).map(Self))
    }

    /// The resource it is.
    pub(crate) fn as_resource(&self) -> &dyn AnyResource {
        &*self.0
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

    /// The files behind the records `ids` of the library, each by its id, for the person `request` is from: what
    /// [`attachment`](Self::attachment) says of each of them, in one question for up to 200. An id without a file isn't in
    /// the answer, and an id that is named twice is asked for once.
    ///
    /// It is for a form that shows several files. A page that anybody may open asks with
    /// [`for_visitors`](Self::for_visitors), and a list has its own files on its rows.
    ///
    /// # Errors
    ///
    /// The library's own error, when it can't say. Pass it on: none of them is known to be gone.
    pub async fn attachments(
        &self,
        request: &Request,
        ids: &[String],
    ) -> laravel::Result<BTreeMap<String, Attachment>> {
        let asked: BTreeSet<&String> = ids.iter().filter(|id| bounded(id)).collect();
        let asked: Vec<String> = asked.into_iter().cloned().collect();
        let mut files = BTreeMap::new();
        for ids in asked.chunks(AT_ONCE) {
            let answer = self.0.attachments(request, ids).await?;
            // Its answer is held to the question, as every library's is.
            files.extend(answer.into_iter().filter(|(id, _)| ids.contains(id)));
        }

        Ok(files)
    }

    /// The files that the records `ids` of the library stand for, each by its id, for a page of the site that anybody may open.
    ///
    /// **The ids come from your own published records, and never from the request.** Nobody's rights are asked. A page that
    /// passed on an id from its address would hand out every file that the library shows to visitors, one number after the
    /// other: the picture of a draft, next week's price list.
    ///
    /// So the page looks its record up first, among those that are published:
    ///
    /// ```ignore
    /// // `/albums/{name}`
    /// async fn album(Params(name): Params<String>) -> laravel::Result<View> {
    ///     let published = Album::query().filter(Album::name.eq(&name)).filter(Album::is_public.eq(true));
    ///     let Some(album) = published.first().await? else {
    ///         laravel::abort!(404);
    ///     };
    ///     let covers = Library::for_visitors(album.cover_id.as_slice()).await?;
    ///     let cover = album.cover_id.and_then(|id| covers.get(&id));
    ///
    ///     Ok(view("album", data! { album, cover }))
    /// }
    /// ```
    ///
    /// A list of twenty albums asks once, with the ids of all of them. The library is asked in one go, and the admin asks
    /// the database nothing. More than 200 different ids are an error: ask for a page of them.
    ///
    /// An id without a file for visitors isn't in the answer: the file was deleted, it can't be reached at the moment, or the
    /// library keeps it to itself. A library whose resource says nothing of
    /// [`for_visitors`](crate::Resource::for_visitors) keeps all of them, and without a library there are none. The page shows
    /// its record without a picture then.
    ///
    /// Everything in an [`Attachment`] is text to escape where it is printed. Its title is what the library calls the file,
    /// which is often the name it had on somebody's computer.
    ///
    /// # Errors
    ///
    /// The library's own error, when it can't say.
    pub async fn for_visitors(ids: &[i64]) -> laravel::Result<BTreeMap<i64, Attachment>> {
        let asked: BTreeSet<i64> = ids.iter().copied().collect();
        if asked.is_empty() {
            return Ok(BTreeMap::new());
        }
        if asked.len() > AT_ONCE {
            return Err(laravel::Error::msg(format!(
                "the library is asked for {} files at once, and {AT_ONCE} is the most: ask for a page of them",
                asked.len()
            )));
        }
        let Some(library) = named().await? else {
            return Ok(BTreeMap::new());
        };
        let ids: Vec<String> = asked.iter().map(ToString::to_string).collect();
        let mut files = BTreeMap::new();
        for (id, file) in library.for_visitors(&ids).await? {
            // Its answer is held to the question: what a page prints is what the page asked for.
            if let Some(id) = i64::spelled(&id).filter(|id| asked.contains(id))
                && !file.url.is_empty()
            {
                files.insert(id, file);
            }
        }

        Ok(files)
    }
}

/// Whether any of `fields` takes a file of the admin's library.
pub(crate) fn take_files<'a>(fields: impl IntoIterator<Item = &'a Field>) -> bool {
    fields.into_iter().any(|field| field.kind == FieldKind::Attachment)
}

/// The library that `fields` choose from, as `access` may see it. Nothing is asked where none of them takes a file.
pub(crate) async fn library_of<'a>(
    fields: impl IntoIterator<Item = &'a Field>,
    access: &Access,
) -> laravel::Result<Option<Library>> {
    if take_files(fields) {
        Library::of(access).await
    } else {
        Ok(None)
    }
}

/// The most files that the library is asked for at once. Their ids are named in one statement.
const AT_ONCE: usize = 200;

/// The resource that the application named as its library.
async fn named() -> laravel::Result<Option<Arc<dyn AnyResource>>> {
    let admin = laravel::resolve::<Admin>().await?;

    Ok(admin
        .library_slug()
        .and_then(|slug| admin.find(slug))
        .filter(|library| library.grid()))
}
