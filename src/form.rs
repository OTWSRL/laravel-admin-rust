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

use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};

use crate::access::authorize;
use crate::http::{NOTICE, settings};
use crate::list::resource;
use crate::resource::{Action, AnyResource, Field, FieldKind, Invalid, MAX_ID, Notice, Values, is_key};

/// What a form sends: its fields' values, by field key.
#[laravel::input]
pub struct Save {
    values: Option<BTreeMap<String, Option<String>>>,
}

fn has_control(value: &str, allowed: &[char]) -> bool {
    value.chars().any(|c| c.is_control() && !allowed.contains(&c))
}

/// Characters that don't show, or that change the order text is read in. With one of them, two
/// names that are different read the same, and text can be made to read as something it isn't.
/// The joiners that some scripts and emoji are written with (U+200C, U+200D) are not among them.
fn is_deceptive(c: char) -> bool {
    matches!(
        c,
        '\u{00AD}'
            | '\u{034F}'
            | '\u{061C}'
            | '\u{115F}'
            | '\u{1160}'
            | '\u{17B4}'
            | '\u{17B5}'
            | '\u{180B}'..='\u{180F}'
            | '\u{200B}'
            | '\u{200E}'
            | '\u{200F}'
            | '\u{2028}'..='\u{202E}'
            | '\u{2060}'..='\u{206F}'
            | '\u{3164}'
            | '\u{FEFF}'
            | '\u{FFA0}'
            | '\u{FFF9}'..='\u{FFFB}'
    )
}

/// The longest an email address may be, and the longest part before its `@`, in bytes.
const MAX_EMAIL: usize = 254;
const MAX_EMAIL_LOCAL: usize = 64;

/// Whether `value` is an email address the admin takes: `name@host.example` in plain ASCII.
///
/// Only what is known to be an address passes. The part before the `@` is letters, digits and
/// the punctuation an address may carry, with dots only between them. The host is at least two
/// labels of letters, digits and inner hyphens. An address in another script is written in its
/// ASCII form. The resource has the last word.
pub(crate) fn looks_like_email(value: &str) -> bool {
    let Some((local, domain)) = value.rsplit_once('@') else {
        return false;
    };
    let atom = |part: &str| {
        !part.is_empty()
            && part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "!#$%&'*+/=?^_`{|}~-".contains(c))
    };
    let label = |part: &str| {
        !part.is_empty()
            && part.len() <= 63
            && !part.starts_with('-')
            && !part.ends_with('-')
            && part.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
    };

    value.len() <= MAX_EMAIL
        && local.len() <= MAX_EMAIL_LOCAL
        && local.split('.').all(atom)
        && domain.split('.').count() >= 2
        && domain.split('.').all(label)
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
        // A password is hashed up to its first NUL by some hashers, and a line break in one
        // can't be typed at sign-in.
        FieldKind::Text | FieldKind::Email | FieldKind::Password if has_control(value, &[]) => {
            Some(format!("{label} has characters that can't be used."))
        }
        FieldKind::Text | FieldKind::Textarea | FieldKind::Email if value.chars().any(is_deceptive) => {
            Some(format!("{label} has characters that don't show and can't be used."))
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
            // A password is taken as typed: its spaces are part of it. The page sends it as a
            // JSON string, quotes and all, because the framework trims every other string it
            // reads and would trim this one too.
            FieldKind::Password if typed.is_empty() => typed,
            FieldKind::Password => match serde_json::from_str::<String>(&typed) {
                Ok(password) => password,
                Err(_) => {
                    invalid = invalid.and(&field.key, format!("{} can't be read. Type it again.", field.label));
                    String::new()
                }
            },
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

/// Everything but letters, digits and `-`, `_`, `.`, `~` is encoded in a path segment.
const SEGMENT: &AsciiSet = &NON_ALPHANUMERIC.remove(b'-').remove(b'_').remove(b'.').remove(b'~');

/// The address of a record's edit screen. The id is encoded as a path segment: encoded as a
/// form value, a space would come back as `+`, which is another id.
fn edit_address(slug: &str, id: &str) -> String {
    let id = utf8_percent_encode(id, SEGMENT);

    settings().url(&format!("{slug}/{id}/edit"))
}

/// A resource's fields, once their keys are known to be plain. A key is a name in the form's
/// data and in the page's own objects, where `__proto__` or `constructor` would name something
/// else.
async fn fields_of(resource: &dyn AnyResource, request: &Request, id: Option<&str>) -> laravel::Result<Vec<Field>> {
    let fields = resource.fields(request, id).await?;
    if let Some(field) = fields.iter().find(|field| !is_key(&field.key)) {
        return Err(laravel::Error::msg(format!(
            "the admin resource `{}` has a field named `{}`, but a field's name is lowercase letters, digits and `_`, \
             starting with a letter",
            resource.slug(),
            field.key
        )));
    }

    Ok(fields)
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
    let resource = resource(&request, &slug).await?;
    authorize(&request, resource.capability(Action::Create)).await?;
    if !resource.creatable() {
        laravel::abort!(404);
    }
    let fields = fields_of(&*resource, &request, None).await?;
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
    let resource = resource(&request, &slug).await?;
    authorize(&request, resource.capability(Action::Create)).await?;
    if !resource.creatable() {
        laravel::abort!(404);
    }
    let form = settings().url(&format!("{slug}/new"));
    let Ok(sent) = request.parse::<Save>() else {
        return Ok(refuse(form, &misshapen()));
    };
    let fields = fields_of(&*resource, &request, None).await?;
    let values = match clean(&fields, sent.values.unwrap_or_default(), true) {
        Ok(values) => values,
        Err(invalid) => return Ok(refuse(form, &invalid)),
    };
    let id = match contained(resource.create(&request, &values).await)? {
        Ok(Ok(id)) => id,
        Ok(Err(invalid)) | Err(invalid) => return Ok(refuse(form, &invalid)),
    };
    let added = format!("{} added.", capitalised(resource.noun().0));
    request.session()?.flash(NOTICE, Notice::success(added));
    // Back to the list for whoever may see it. Someone who may only add, or add and edit, goes
    // where they are let in, so the message has a page to show on.
    let access = authorize(&request, resource.capability(Action::Create)).await?;
    let next = if access.can(resource.capability(Action::List)).await? {
        settings().url(&slug)
    } else if resource.editable() && bounded(&id) && access.can(resource.capability(Action::Edit)).await? {
        edit_address(&slug, &id)
    } else {
        form
    };

    Ok(Redirect::to(next))
}

/// `GET {admin}/{resource}/{id}/edit`: the screen that edits a record.
pub async fn edit(Params((slug, id)): Params<(String, String)>, request: Request) -> laravel::Result<inertia::Page> {
    let resource = resource(&request, &slug).await?;
    authorize(&request, resource.capability(Action::Edit)).await?;
    if !resource.editable() || !bounded(&id) {
        laravel::abort!(404);
    }
    let Some(found) = resource.find(&request, &id).await? else {
        laravel::abort!(404);
    };
    let fields = fields_of(&*resource, &request, Some(&id)).await?;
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
    let resource = resource(&request, &slug).await?;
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
    let fields = fields_of(&*resource, &request, Some(&id)).await?;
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
                // As the page sends it: a JSON string, so that nothing trims it on the way.
                ("password", "\"  spaces kept  \""),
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
            problems(&[("name", "   "), ("email", "a@b.test"), ("password", "\"x\"")], true),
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
            let mut pairs = vec![("name", "Ada"), ("email", "a@b.test"), ("password", "\"x\"")];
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
            // What the first review got through: markup, quotes, a host with no dot, a list.
            "<img/src=x>@a,b;c",
            "\"@\"",
            "a@b",
            "x@y.test,z",
            "a@.b.test",
            "a@b..test",
            ".a@b.test",
            "a.@b.test",
            "a..b@c.test",
            "a@-b.test",
            "a@b-.test",
            // An address that reads like another: a character that doesn't show, another script.
            "admin@example.test\u{200B}",
            "admin@ex\u{0430}mple.test",
            "\u{0430}dmin@example.test",
        ] {
            assert_eq!(with("email", wrong), ["email"], "{wrong:?}");
        }
        for right in [
            "a@b.test",
            "first.last+tag@sub.example.co",
            "o'neil_1@xn--bcher-kva.example",
        ] {
            assert!(with("email", right).is_empty(), "{right}");
        }
        let long_local = format!("{}@b.test", "a".repeat(MAX_EMAIL_LOCAL + 1));
        assert_eq!(with("email", Box::leak(long_local.into_boxed_str())), ["email"]);
    }

    #[test]
    fn text_that_reads_as_something_else_is_refused() {
        let name = |value: &str| problems(&[("name", value), ("email", "a@b.test"), ("password", "\"x\"")], true);

        for hidden in [
            "Ada\u{200B}",
            "Ada\u{202E}nimdA",
            "Ada\u{2066}",
            "A\u{2028}da",
            "\u{FEFF}Ada",
            "Ad\u{00AD}a",
        ] {
            assert_eq!(name(hidden), ["name"], "{hidden:?}");
        }
        // Scripts and emoji that are written with joiners are text like any other.
        for written in ["می\u{200C}خواهم", "Zoë", "李雷", "👩\u{200D}🚀"] {
            assert!(name(written).is_empty(), "{written}");
        }
        // A note of several lines is held to the same rule.
        let bio = problems(
            &[
                ("name", "Ada"),
                ("email", "a@b.test"),
                ("password", "\"x\""),
                ("bio", "one\ntwo\u{202E}"),
            ],
            true,
        );
        assert_eq!(bio, ["bio"]);
    }

    #[test]
    fn a_password_is_read_as_typed_and_holds_no_control_character() {
        let password = |sent: &str| {
            let pairs = [("name", "Ada"), ("email", "a@b.test"), ("password", sent)];
            clean(
                &fields(),
                pairs
                    .iter()
                    .map(|(key, value)| ((*key).to_owned(), Some((*value).to_owned())))
                    .collect(),
                true,
            )
        };

        assert_eq!(password("\"  two spaces  \"").unwrap()["password"], "  two spaces  ");
        assert_eq!(password("\"a\\\"b\"").unwrap()["password"], "a\"b");
        // Not the page's JSON string: a password the server can't be sure it read whole.
        for unread in ["plain", "\"open", "7", "[\"x\"]"] {
            assert!(password(unread).is_err(), "{unread}");
        }
        // A NUL would end the password early for some hashers; a line break can't be typed.
        for control in ["\"p\\u0000w\"", "\"p\\nw\"", "\"p\\tw\""] {
            assert!(password(control).is_err(), "{control}");
        }
    }

    #[test]
    fn a_disabled_field_is_shown_and_never_read() {
        let fields = vec![
            Field::text("name", "Name").required().disabled(),
            Field::checkbox("on", "On").disabled(),
        ];
        let values = clean(&fields, sent([("name", "Mallory"), ("on", "1")]), false).unwrap();

        assert_eq!(values["name"], "");
        assert_eq!(values["on"], "");
    }

    #[test]
    fn an_id_is_a_path_segment_in_its_edit_address() {
        let encoded = |id: &str| utf8_percent_encode(id, SEGMENT).to_string();

        assert_eq!(encoded("7"), "7");
        assert_eq!(encoded("a-b_c.d~e"), "a-b_c.d~e");
        // A space is `%20`. As `+` it would come back as another id.
        assert_eq!(encoded("n 3"), "n%203");
        assert_eq!(encoded("n+3"), "n%2B3");
        assert_eq!(encoded("a/b?c#d"), "a%2Fb%3Fc%23d");
        assert_eq!(encoded("é"), "%C3%A9");
    }

    #[test]
    fn an_id_from_the_address_is_bounded() {
        assert!(bounded("7"));
        assert!(bounded(&"x".repeat(MAX_ID)));
        assert!(!bounded(&"x".repeat(MAX_ID + 1)));
        assert!(!bounded(""));
    }

    #[test]
    fn a_tick_box_is_ticked_or_not() {
        let active = |value: &str| {
            let sent = sent([
                ("name", "Ada"),
                ("email", "a@b.test"),
                ("password", "\"x\""),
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
