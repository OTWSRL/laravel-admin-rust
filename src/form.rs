//! A resource's add and edit screens.
//!
//! What a form sends is read and checked here, by hand. The framework's own answer to invalid
//! input keeps what was typed in the session for the next page, and it would keep a password
//! that sits inside `values`. So nothing here returns the framework's validation error: every
//! problem goes back as messages only.

use std::collections::BTreeMap;

use laravel::inertia::{self, props};
use laravel::prelude::*;
use laravel::validation::InvalidInput;
use serde::Serialize;

use crate::access::authorize;
use crate::http::{NOTICE, settings};
use crate::list::resource;
use crate::resource::{Action, AnyResource, Field, FieldKind, Invalid, MAX_ID, Notice, Values};

/// What a form sends: its fields' values, by field key.
#[laravel::input]
pub struct Save {
    values: Option<BTreeMap<String, Option<String>>>,
}

fn has_control(value: &str, allowed: &[char]) -> bool {
    value.chars().any(|c| c.is_control() && !allowed.contains(&c))
}

/// Whether `value` has the shape of an email address. The resource has the last word.
fn looks_like_email(value: &str) -> bool {
    let Some((local, domain)) = value.rsplit_once('@') else {
        return false;
    };
    let plain = |part: &str| !part.is_empty() && !part.chars().any(|c| c.is_whitespace() || c == '@');

    plain(local) && plain(domain) && !domain.starts_with('.') && !domain.ends_with('.')
}

/// What is wrong with `value` as the field's value, if anything.
fn problem(field: &Field, value: &str, adding: bool) -> Option<String> {
    let label = &field.label;
    if value.is_empty() {
        // A password is asked for when adding. An edit screen leaves it empty to keep it.
        let needed = field.required && (adding || field.kind != FieldKind::Password);
        return needed.then(|| format!("{label} is required."));
    }
    if value.chars().count() > field.max {
        return Some(format!("{label} can be at most {} characters.", field.max));
    }
    match &field.kind {
        FieldKind::Textarea if has_control(value, &['\n', '\r', '\t']) => {
            Some(format!("{label} has characters that can't be used."))
        }
        FieldKind::Text | FieldKind::Email if has_control(value, &[]) => {
            Some(format!("{label} has characters that can't be used."))
        }
        FieldKind::Email if !looks_like_email(value) => Some("Enter a valid email address.".to_owned()),
        FieldKind::Select(options) if !options.iter().any(|(option, _)| option == value) => {
            Some(format!("Choose one of the options for {label}."))
        }
        _ => None,
    }
}

/// The values a resource is given: one for each of its fields and for nothing else, each within
/// its field's kind. Anything else that was sent is dropped.
fn clean(fields: &[Field], mut sent: BTreeMap<String, Option<String>>, adding: bool) -> Result<Values, Invalid> {
    let mut values = Values::new();
    let mut invalid = Invalid::default();
    for field in fields {
        let typed = sent.remove(&field.key).flatten().unwrap_or_default();
        // A disabled field is shown, never read: whatever the browser sent for it is dropped.
        if field.disabled {
            values.insert(field.key.clone(), String::new());
            continue;
        }
        let value = match field.kind {
            // A password is taken as typed: its spaces are part of it.
            FieldKind::Password => typed,
            FieldKind::Checkbox => {
                let ticked = matches!(typed.trim(), "1" | "true" | "on");
                if ticked { "1" } else { "" }.to_owned()
            }
            _ => typed.trim().to_owned(),
        };
        if let Some(problem) = problem(field, &value, adding) {
            invalid = invalid.and(&field.key, problem);
        }
        values.insert(field.key.clone(), value);
    }

    if invalid.0.is_empty() { Ok(values) } else { Err(invalid) }
}

/// What the form screen knows about its resource.
#[derive(Serialize)]
struct About<'a> {
    slug: &'a str,
    label: &'a str,
    noun: (&'a str, &'a str),
}

impl<'a> About<'a> {
    fn of(slug: &'a str, resource: &'a dyn AnyResource) -> Self {
        Self {
            slug,
            label: resource.label(),
            noun: resource.noun(),
        }
    }
}

/// `user` as a heading's word: `User`.
fn capitalised(noun: &str) -> String {
    let mut letters = noun.chars();
    letters
        .next()
        .map(|first| first.to_uppercase().chain(letters).collect())
        .unwrap_or_default()
}

fn edit_address(slug: &str, id: &str) -> String {
    let id: String = form_urlencoded::byte_serialize(id.as_bytes()).collect();

    settings().url(&format!("{slug}/{id}/edit"))
}

/// Sends the person back to the form with what was wrong, and nothing of what they typed.
fn refuse(form: String, invalid: &Invalid) -> Redirect {
    let mut errors = InvalidInput::new();
    for (key, message) in &invalid.0 {
        errors.add(key, message);
    }

    Redirect::to(form).with_errors(&errors)
}

fn misshapen() -> Invalid {
    Invalid::form("That form can't be read. Reload the page and try again.")
}

/// An id from the address is passed on only when it is short enough to be one.
fn bounded(id: &str) -> bool {
    !id.is_empty() && id.len() <= MAX_ID
}

/// A resource's own failure may be the framework's validation error. Passed on, it would keep
/// what was typed in the session. It goes back as a message instead.
fn contained<T>(result: laravel::Result<T>) -> laravel::Result<Result<T, Invalid>> {
    match result {
        Ok(value) => Ok(Ok(value)),
        Err(error) => match error.downcast_ref::<InvalidInput>() {
            Some(invalid) => {
                let mut ours = Invalid::default();
                for (key, messages) in invalid.errors() {
                    ours = ours.and(key, messages.join(" "));
                }
                Ok(Err(ours))
            }
            None => Err(error),
        },
    }
}

/// `GET {admin}/{resource}/new`: the screen that adds a record.
pub async fn new(Params(slug): Params<String>, request: Request) -> laravel::Result<inertia::Page> {
    let resource = resource(&slug).await?;
    authorize(&request, resource.capability(Action::Create)).await?;
    if !resource.creatable() {
        laravel::abort!(404);
    }
    let fields = resource.fields(&request, None).await?;
    let values: Values = fields
        .iter()
        .map(|field| {
            let value = match field.kind {
                FieldKind::Password => String::new(),
                _ => field.initial.clone(),
            };
            (field.key.clone(), value)
        })
        .collect();

    Ok(inertia::render(
        "Edit",
        props! { resource => About::of(&slug, &*resource), fields => fields, values => values, id => None::<String> },
    ))
}

/// `POST {admin}/{resource}`: adds a record, then shows the list with what happened.
pub async fn create(Params(slug): Params<String>, request: Request) -> laravel::Result<Redirect> {
    let resource = resource(&slug).await?;
    authorize(&request, resource.capability(Action::Create)).await?;
    if !resource.creatable() {
        laravel::abort!(404);
    }
    let form = settings().url(&format!("{slug}/new"));
    let Ok(sent) = request.parse::<Save>() else {
        return Ok(refuse(form, &misshapen()));
    };
    let fields = resource.fields(&request, None).await?;
    let values = match clean(&fields, sent.values.unwrap_or_default(), true) {
        Ok(values) => values,
        Err(invalid) => return Ok(refuse(form, &invalid)),
    };
    match contained(resource.create(&request, &values).await)? {
        Ok(Ok(_)) => {}
        Ok(Err(invalid)) | Err(invalid) => return Ok(refuse(form, &invalid)),
    }
    let added = format!("{} added.", capitalised(resource.noun().0));
    request.session()?.flash(NOTICE, Notice::success(added));

    Ok(Redirect::to(settings().url(&slug)))
}

/// `GET {admin}/{resource}/{id}/edit`: the screen that edits a record.
pub async fn edit(Params((slug, id)): Params<(String, String)>, request: Request) -> laravel::Result<inertia::Page> {
    let resource = resource(&slug).await?;
    authorize(&request, resource.capability(Action::Edit)).await?;
    if !resource.editable() || !bounded(&id) {
        laravel::abort!(404);
    }
    let Some(found) = resource.find(&request, &id).await? else {
        laravel::abort!(404);
    };
    let fields = resource.fields(&request, Some(&id)).await?;
    // Only the resource's fields reach the browser, and never a password's value.
    let values: Values = fields
        .iter()
        .map(|field| {
            let value = match field.kind {
                FieldKind::Password => String::new(),
                _ => found.get(&field.key).cloned().unwrap_or_default(),
            };
            (field.key.clone(), value)
        })
        .collect();

    Ok(inertia::render(
        "Edit",
        props! { resource => About::of(&slug, &*resource), fields => fields, values => values, id => Some(id) },
    ))
}

/// `PUT {admin}/{resource}/{id}/edit`: saves a record, then shows its edit screen again.
pub async fn update(Params((slug, id)): Params<(String, String)>, request: Request) -> laravel::Result<Redirect> {
    let resource = resource(&slug).await?;
    authorize(&request, resource.capability(Action::Edit)).await?;
    if !resource.editable() || !bounded(&id) {
        laravel::abort!(404);
    }
    // Whether the record is there, and this person's to edit, comes before anything is said
    // about the values.
    if resource.find(&request, &id).await?.is_none() {
        laravel::abort!(404);
    }
    let form = edit_address(&slug, &id);
    let Ok(sent) = request.parse::<Save>() else {
        return Ok(refuse(form, &misshapen()));
    };
    let fields = resource.fields(&request, Some(&id)).await?;
    let values = match clean(&fields, sent.values.unwrap_or_default(), false) {
        Ok(values) => values,
        Err(invalid) => return Ok(refuse(form, &invalid)),
    };
    match contained(resource.update(&request, &id, &values).await)? {
        Ok(Some(Ok(()))) => {}
        Ok(None) => laravel::abort!(404),
        Ok(Some(Err(invalid))) | Err(invalid) => return Ok(refuse(form, &invalid)),
    }
    let updated = format!("{} updated.", capitalised(resource.noun().0));
    request.session()?.flash(NOTICE, Notice::success(updated));

    Ok(Redirect::to(form))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sent<const N: usize>(pairs: [(&str, &str); N]) -> BTreeMap<String, Option<String>> {
        pairs
            .into_iter()
            .map(|(key, value)| (key.to_owned(), Some(value.to_owned())))
            .collect()
    }

    fn fields() -> Vec<Field> {
        vec![
            Field::text("name", "Name").required().max(10),
            Field::email("email", "Email").required(),
            Field::password("password", "Password"),
            Field::textarea("bio", "Bio"),
            Field::select("plan", "Plan", [("free", "Free"), ("pro", "Pro")]),
            Field::checkbox("active", "Active"),
        ]
    }

    fn problems(pairs: &[(&str, &str)], adding: bool) -> Vec<String> {
        let sent = pairs
            .iter()
            .map(|(key, value)| ((*key).to_owned(), Some((*value).to_owned())))
            .collect();
        match clean(&fields(), sent, adding) {
            Ok(_) => Vec::new(),
            Err(invalid) => invalid.0.into_keys().collect(),
        }
    }

    #[test]
    fn a_resource_gets_a_value_for_each_of_its_fields_and_nothing_else() {
        let values = clean(
            &fields(),
            sent([
                ("name", "  Ada  "),
                ("email", "ada@example.test"),
                ("password", "  spaces kept  "),
                ("is_admin", "1"),
                ("id", "1"),
            ]),
            true,
        )
        .unwrap();

        assert_eq!(
            values.keys().collect::<Vec<_>>(),
            ["active", "bio", "email", "name", "password", "plan"]
        );
        assert_eq!(values["name"], "Ada");
        assert_eq!(values["password"], "  spaces kept  ");
        assert_eq!(values["active"], "");
    }

    #[test]
    fn required_fields_must_be_filled_in() {
        assert_eq!(problems(&[], true), ["email", "name", "password"]);
        assert_eq!(
            problems(&[("name", "   "), ("email", "a@b.test"), ("password", "x")], true),
            ["name"]
        );
    }

    #[test]
    fn a_password_may_stay_empty_when_editing() {
        let filled = [("name", "Ada"), ("email", "a@b.test")];

        assert_eq!(problems(&filled, true), ["password"]);
        assert!(problems(&filled, false).is_empty());
    }

    #[test]
    fn each_value_is_held_to_its_fields_kind() {
        let with = |key: &'static str, value: &'static str| {
            let mut pairs = vec![("name", "Ada"), ("email", "a@b.test"), ("password", "x")];
            pairs.retain(|(existing, _)| *existing != key);
            pairs.push((key, value));
            problems(&pairs, true)
        };

        assert_eq!(with("name", "eleven chars"), ["name"]);
        assert!(with("name", "ten chars!").is_empty());
        assert_eq!(with("name", "a\nb"), ["name"]);
        assert!(with("bio", "line one\nline two").is_empty());
        assert_eq!(with("bio", "a\u{0}b"), ["bio"]);
        assert_eq!(with("plan", "enterprise"), ["plan"]);
        assert!(with("plan", "pro").is_empty());
        assert!(with("plan", "").is_empty(), "an optional choice may stay empty");
        for wrong in [
            "plain",
            "@b.test",
            "a@",
            "a b@c.test",
            "a@b.test.",
            "a@@b.test",
            "a@b\n.test",
        ] {
            assert_eq!(with("email", wrong), ["email"], "{wrong:?}");
        }
    }

    #[test]
    fn a_tick_box_is_ticked_or_not() {
        let active = |value: &str| {
            let sent = sent([
                ("name", "Ada"),
                ("email", "a@b.test"),
                ("password", "x"),
                ("active", value),
            ]);
            clean(&fields(), sent, true).unwrap()["active"].clone()
        };

        assert_eq!(
            (active("1"), active("true"), active("on")),
            ("1".into(), "1".into(), "1".into())
        );
        assert_eq!(
            (active(""), active("0"), active("yes please")),
            (String::new(), String::new(), String::new())
        );
    }

    #[test]
    fn headings_capitalise_the_noun() {
        assert_eq!(capitalised("user"), "User");
        assert_eq!(capitalised("élève"), "Élève");
        assert_eq!(capitalised(""), "");
    }
}
