//! The order in which the admin looks at a request, and what every answer of its has on its way back. Several of its checks are
//! one layer of a route (`tests/depth.rs` says why), so a request that two of them refuse is what shows which comes first.

mod common;

use std::sync::{Arc, Mutex, PoisonError};

use common::*;
use laravel::http::{Method, Middleware, Next};
use laravel::model;
use laravel::testing::prelude::*;
use laravel::testing::{TestRequest, TestResponse};
use otwdesign_admin::{Access, RegistersAdmin, Unmade};
use serde_json::json;

/// What a change can be refused for, in the order the admin looks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fault {
    /// The admin isn't served on this application's settings.
    SwitchedOff,
    /// The address ends in a slash.
    OtherSpelling,
    /// A form with a file, at an address that takes none.
    FileNotTaken,
    /// A form with a file that doesn't prove where it comes from, at an address that takes one.
    FileUnproven,
    /// A long body, and nobody is signed in.
    LongFromAGuest,
    /// Another site sent it.
    FromElsewhere,
    /// The application's own rule for the admin turns it away.
    AgainstTheRule,
    /// Nobody is signed in.
    Guest,
}

use Fault::*;

/// What each is answered with, and words that no other of these answers has.
const FAULTS: [(Fault, u16, &str); 8] = [
    (SwitchedOff, 503, ""),
    (OtherSpelling, 404, ""),
    (FileNotTaken, 415, ""),
    (FileUnproven, 403, "doesn't prove that it comes from this site"),
    (LongFromAGuest, 413, ""),
    (FromElsewhere, 403, "<title>403 Forbidden"),
    (AgainstTheRule, 451, ""),
    (Guest, 302, ""),
];

/// What passes a layer, in the order it does.
#[derive(Clone, Default)]
struct Notes(Arc<Mutex<Vec<String>>>);

impl Notes {
    fn note(&self, what: String) {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).push(what);
    }

    fn taken(&self) -> Vec<String> {
        std::mem::take(&mut *self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

/// A layer of somebody else's: of the site, of what the application gave the admin, or of a package around its own pages. The
/// application's turns away a request with this header.
#[derive(Clone)]
struct Layer(&'static str, Notes);

const RULE: &str = "x-against-the-rule";

impl Middleware for Layer {
    async fn handle(&self, request: Request, next: Next) -> laravel::Result<Response> {
        let Self(whose, notes) = self;
        let has = [
            ("a session", request.session().is_ok()),
            ("who asks", Access::of(&request).is_some()),
        ];
        notes.note(format!("{whose}: in with {}", said(has)));
        if *whose == "application" && request.headers().contains_key(RULE) {
            return Ok("Against the rule."
                .into_response()
                .with_status(StatusCode::UNAVAILABLE_FOR_LEGAL_REASONS));
        }
        let response = next.run(request).await;
        let has = [
            (
                "the admin's headers",
                response.headers().contains_key("content-security-policy"),
            ),
            ("a cookie", response.headers().contains_key("set-cookie")),
            (
                "words for the page",
                response
                    .headers()
                    .get("content-type")
                    .is_some_and(|kind| kind == "application/json")
                    // That is a page of itself.
                    && !response.headers().contains_key("x-inertia"),
            ),
        ];
        notes.note(format!(
            "{whose}: out {} with {}",
            response.status().as_u16(),
            said(has)
        ));

        Ok(response)
    }
}

fn said<const N: usize>(has: [(&str, bool); N]) -> String {
    let has: Vec<&str> = has.iter().filter(|(_, is)| *is).map(|(what, _)| *what).collect();
    if has.is_empty() {
        return "nothing".to_owned();
    }

    has.join(", ")
}

async fn filed() -> &'static str {
    "Filed."
}

/// A change that others were in the way of.
async fn held_up() -> laravel::Result<&'static str> {
    Err(Unmade::WaitedInVain.said("Others were at it."))
}

/// `keeps_sessions` where the server can end one, which the admin asks for.
fn site(notes: &Notes, keeps_sessions: bool) -> Application {
    let (own, given, packages) = (notes.clone(), notes.clone(), notes.clone());

    base()
        .with_env("SESSION_DRIVER", if keeps_sessions { "database" } else { "cookie" })
        .with_auth(|auth, _| {
            auth.session::<model::Users<Account>>();
        })
        .with_middleware(move |middleware, _| {
            middleware.append(Layer("site", own));
        })
        .with_providers(move |providers| {
            let admin = otwdesign_admin::service_provider::<Account>();
            providers.add(admin.middleware(Layer("application", given)));
        })
        .with_services(move |app| {
            app.admin().routes(move |route| {
                route.middleware(Layer("package", packages)).group(|route| {
                    route.get("/files", filed);
                    route.post("/files", filed);
                    route.post("/files/held-up", held_up);
                    otwdesign_admin::takes_files(route.post("/files/import", filed), 1, "access_admin");
                });
            });
        })
        .create()
}

/// A change with every one of `faults` and no other, by whoever `adas` is the session of.
fn change(app: &Application, adas: &TestResponse, faults: &[Fault]) -> TestRequest {
    let has = |fault| faults.contains(&fault);
    let mut path = if has(FileUnproven) {
        "/admin/files/import"
    } else {
        "/admin/files"
    }
    .to_owned();
    if has(OtherSpelling) {
        path.push('/');
    }
    let mut request = app.post(&path);
    if !has(Guest) && !has(LongFromAGuest) {
        request = request.with_cookies_from(adas);
    }
    // A form with a file proves by a header that this site sent it. Any other can have its token among its fields as well.
    let from = if has(FromElsewhere) || has(FileUnproven) {
        "cross-site"
    } else {
        "same-origin"
    };
    request = request.header("sec-fetch-site", from);
    if has(AgainstTheRule) {
        request = request.header(RULE, "1");
    }
    let length = if has(LongFromAGuest) { 70_000 } else { 10 };
    if has(FileNotTaken) || has(FileUnproven) {
        // Whoever reads it finds that it is no form, so no answer below is one of a check that comes after the reading.
        return request
            .header("content-type", "multipart/form-data; boundary=never")
            .body(vec![b'x'; length]);
    }

    request.form([("words", "x".repeat(length))])
}

/// The first of two faults is what a change is answered for, whichever two they are.
#[laravel::test]
async fn a_change_is_refused_for_the_first_of_its_faults() -> laravel::Result<()> {
    let notes = Notes::default();
    let app = site(&notes, true);
    app.scope(async || {
        account("Ada", true).await?;
        let adas = enter(&app, "Ada").await;
        assert_eq!(change(&app, &adas, &[]).await.text(), "Filed.");
        let is_answered = async |faults: &[Fault], status: u16, words: &str| {
            // What switches the admin off is the application's settings, so that is a site of its own.
            let off = faults.contains(&SwitchedOff).then(|| site(&notes, false));
            let answer = change(off.as_ref().unwrap_or(&app), &adas, faults).await;
            let text = answer.text();
            assert!(
                answer.status().as_u16() == status && text.contains(words),
                "{faults:?}: {} {text}",
                answer.status()
            );
        };
        let mut pairs = 0;
        for (at, (first, status, words)) in FAULTS.into_iter().enumerate() {
            is_answered(&[first], status, words).await;
            for (second, ..) in &FAULTS[at + 1..] {
                // No address takes files and takes none.
                if (first, *second) == (FileNotTaken, FileUnproven) {
                    continue;
                }
                is_answered(&[first, *second], status, words).await;
                pairs += 1;
            }
        }
        assert_eq!(pairs, 27);

        Ok(())
    })
    .await
}

/// The site's own layer stands around the admin, what the application gave the admin behind its checks and in front of who asks,
/// and a package's around the package's pages alone. Each sees what it always saw, on the way in and on the way back.
#[laravel::test]
async fn the_layers_of_others_stand_where_they_were_put() -> laravel::Result<()> {
    let notes = Notes::default();
    let app = site(&notes, true);
    app.scope(async || {
        account("Ada", true).await?;
        let adas = enter(&app, "Ada").await;
        let site = |status: u16, with: &str| {
            [
                "site: in with nothing".to_owned(),
                format!("site: out {status} with the admin's headers{with}"),
            ]
        };
        let seen = async |request: TestRequest| {
            notes.taken();
            request.await;

            notes.taken()
        };

        // The answer of a page of the package's passes all three.
        let [site_in, site_out] = site(200, ", a cookie");
        let whole = [
            site_in.as_str(),
            "application: in with a session",
            "package: in with a session, who asks",
            "package: out 200 with nothing",
            "application: out 200 with nothing",
            &site_out,
        ];
        assert_eq!(seen(change(&app, &adas, &[])).await, whole);
        assert_eq!(seen(app.get("/admin/files").with_cookies_from(&adas)).await, whole);

        // What the admin's page has to be told of a change that wasn't made is said behind the package's own layer, which sees the
        // error, and in front of the application's.
        let held_up = app
            .post("/admin/files/held-up")
            .with_cookies_from(&adas)
            .header("x-inertia", "true")
            .header("x-inertia-version", admin_version(&app).await);
        let passed = seen(held_up).await;
        assert_eq!(passed.len(), 6, "{passed:?}");
        assert!(
            passed[3].starts_with("package: out 409") && !passed[3].contains("words for the page"),
            "{passed:?}"
        );
        assert!(
            passed[4].starts_with("application: out 409") && passed[4].ends_with("with words for the page"),
            "{passed:?}"
        );

        // Nobody else hears of what is refused in front of them.
        for (fault, status, _) in FAULTS {
            let (with, inside): (&str, &[&str]) = match fault {
                SwitchedOff => continue,
                OtherSpelling => ("", &[]),
                FileNotTaken | FileUnproven => (", words for the page", &[]),
                LongFromAGuest | FromElsewhere => (", a cookie", &[]),
                AgainstTheRule => (", a cookie", &["application: in with a session"]),
                Guest => (
                    ", a cookie",
                    &["application: in with a session", "application: out 302 with nothing"],
                ),
            };
            let [site_in, site_out] = site(status, with);
            let passed = seen(change(&app, &adas, &[fault])).await;
            assert_eq!(passed[0], site_in, "{fault:?}");
            assert_eq!(passed[1..passed.len() - 1], *inside, "{fault:?}");
            assert_eq!(passed[passed.len() - 1], site_out, "{fault:?}");
        }

        Ok(())
    })
    .await
}

/// An answer has all that the admin's have, whoever gives it: the first check, the last, or a page.
#[laravel::test]
async fn an_answer_has_what_the_admins_have_whoever_gives_it() -> laravel::Result<()> {
    let notes = Notes::default();
    let app = site(&notes, true);
    app.scope(async || {
        account("Ada", true).await?;
        let eve = account("Eve", false).await?;
        let version = admin_version(&app).await;
        let adas = enter(&app, "Ada").await;
        let visits = |path: &str| {
            app.get(path)
                .header("x-inertia", "true")
                .header("x-inertia-version", &version)
        };
        let is_the_admins = |answer: &TestResponse, status: u16, what: &str| {
            assert_eq!(answer.status().as_u16(), status, "{what}");
            for (name, value) in [
                ("cache-control", "no-store, private"),
                ("x-frame-options", "DENY"),
                ("x-content-type-options", "nosniff"),
                ("referrer-policy", "same-origin"),
            ] {
                let has = answer.headers().get(name).and_then(|value| value.to_str().ok());
                assert_eq!(has, Some(value), "{name} of {what}");
            }
            assert!(answer.headers().contains_key("content-security-policy"), "{what}");
        };
        let gives_a_session = |answer: &TestResponse| {
            answer
                .headers()
                .get_all("set-cookie")
                .iter()
                .any(|cookie| cookie.to_str().is_ok_and(|cookie| cookie.contains("session=")))
        };

        // The first check, for which no session is begun. An address under its own path has nothing of the host's in it.
        let other = app.get("/admin/users/").with_cookies_from(&adas).await;
        is_the_admins(&other, 302, "another spelling");
        assert_eq!(other.headers().get("location").unwrap(), "/admin/users");
        assert!(!gives_a_session(&other));
        let off = site(&Notes::default(), false);
        let off = off.get("/admin/users/").with_cookies_from(&adas).await;
        is_the_admins(&off, 503, "the admin switched off");
        assert!(!gives_a_session(&off));

        // A form with files that is refused leaves the browser the session it has, wherever it is refused.
        for (fault, status) in [(FileNotTaken, 415), (FileUnproven, 403)] {
            let refused = change(&app, &adas, &[fault]).await;
            is_the_admins(&refused, status, &format!("{fault:?}"));
            assert!(!gives_a_session(&refused), "{fault:?}");
        }
        let taken = change(&app, &adas, &[FileUnproven])
            .header("sec-fetch-site", "same-origin")
            .await;
        is_the_admins(&taken, 200, "a form with files that is taken");
        assert!(gives_a_session(&taken));

        // The last check: whoever isn't let in is told so, and the pages that the browser may still hold are locked.
        let guest = app.get("/admin/files").await;
        is_the_admins(&guest, 302, "a guest");
        assert!(gives_a_session(&guest));
        let after = visits("/admin/login").with_cookies_from(&guest).await.json();
        assert_eq!(after["clearHistory"], json!(true), "{after}");
        let refused = visits("/admin/files").acting_as(&eve).await;
        is_the_admins(&refused, 409, "a visit of somebody who may not enter");
        assert_eq!(refused.headers().get("x-inertia-location").unwrap(), "/admin/files");
        let document = app.get("/admin/files").acting_as(&eve).await;
        is_the_admins(&document, 403, "somebody who may not enter");

        // A page's own answer, and its refusal of a change, in words that the page can show.
        let page = visits("/admin/users").with_cookies_from(&adas).await;
        is_the_admins(&page, 200, "a page");
        assert!(gives_a_session(&page));
        assert_eq!(page.json()["encryptHistory"], json!(true));
        assert_ne!(page.json()["clearHistory"], json!(true));
        let held_up = app
            .request(Method::POST, "/admin/files/held-up")
            .with_cookies_from(&adas)
            .header("x-inertia", "true")
            .header("x-inertia-version", &version)
            .await;
        is_the_admins(&held_up, 409, "a change that wasn't made");
        assert_eq!(held_up.json()["message"], json!("Others were at it."));
        assert!(
            held_up.headers().get("x-inertia").is_none(),
            "the page keeps what it shows"
        );
        assert!(gives_a_session(&held_up));

        Ok(())
    })
    .await
}
