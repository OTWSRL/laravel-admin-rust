//! A sign-in the admin looked at and refused leaves a line that names the client and the account.
//! A line that names an account is always written: the tries at one account's password are five
//! a minute from one client, so those lines are bounded by the tries. A line that names nobody,
//! for an address no account has, is bounded for each client: someone who goes on typing
//! addresses can't fill the log, and can't use up the lines that would name an account either.
//!
//! One test, so that nothing else in this binary writes to the log it reads.

mod common;

use std::future::Future;
use std::sync::{Mutex, PoisonError};
use std::task::Poll;

use common::*;
use laravel::auth::events::LoginFailed;
use laravel::db;
use laravel::event::Event;
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;

/// What the application's own listener was told of sign-ins that failed: the address, and
/// whether it was an account's.
static FAILED: Mutex<Vec<(String, bool)>> = Mutex::new(Vec::new());

async fn failed(event: Event<LoginFailed<Account>>) {
    FAILED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push((event.login.clone(), event.user.is_some()));
}

/// The failed sign-ins the application was told of since the last look.
fn told() -> Vec<(String, bool)> {
    std::mem::take(&mut *FAILED.lock().unwrap_or_else(PoisonError::into_inner))
}

/// A host behind a proxy it has named, so that a request can say which client it comes from,
/// with a listener of its own for sign-ins that failed.
fn behind_a_proxy() -> Application {
    bare()
        .with_middleware(|middleware, _| {
            middleware.trust_proxies(["127.0.0.1", "0.0.0.0"]);
        })
        .with_events(|events, _| {
            events.listen(failed);
        })
        .create()
}

/// One sign-in try from the client at `address`.
async fn try_from(app: &Application, address: &str, email: &str, password: &str) -> TestResponse {
    app.post("/admin/login")
        .from("/admin/login")
        .header("x-forwarded-for", address)
        .form([("email", email), ("password", password)])
        .await
}

/// Runs `futures` at the same time, on this task, and hands back what each answered.
async fn together<F: Future>(futures: Vec<F>) -> Vec<F::Output> {
    let mut running: Vec<_> = futures
        .into_iter()
        .map(|future| (Box::pin(future), None::<F::Output>))
        .collect();
    std::future::poll_fn(|context| {
        let mut waiting = false;
        for (future, done) in &mut running {
            if done.is_none() {
                match future.as_mut().poll(context) {
                    Poll::Ready(answer) => *done = Some(answer),
                    Poll::Pending => waiting = true,
                }
            }
        }
        if waiting { Poll::Pending } else { Poll::Ready(()) }
    })
    .await;

    running
        .into_iter()
        .map(|(_, done)| done.expect("every one answered"))
        .collect()
}

/// The lines of the log since the last look, by what they say: a wrong password, the right
/// password of an account that may not enter, and the line that says there were more.
fn lines() -> [Vec<String>; 3] {
    let all = logged("");
    let of = |what: &str| {
        all.iter()
            .filter(|line| line.contains(what))
            .cloned()
            .collect::<Vec<_>>()
    };

    [
        of("message=Admin sign-in refused "),
        of("Admin sign-in refused: the account may not enter the admin"),
        of("more sign-ins were refused from this client than ten at once"),
    ]
}

/// How many of `lines` name the account `id`.
fn naming(lines: &[String], id: i64) -> usize {
    lines
        .iter()
        .filter(|line| line.contains(&format!("user=\"{id}\"")) || line.contains(&format!("user={id} ")))
        .count()
}

#[laravel::test(app = behind_a_proxy)]
async fn a_refused_sign_in_that_names_an_account_is_always_written_and_one_that_names_nobody_ten_times_a_minute(
    app: Application,
) -> laravel::Result<()> {
    keep_the_log();
    let ada = account("Ada", true).await?;
    let eve = account("Eve", true).await?;
    // Sam, Nia and Kim hold no role that enters the admin.
    let sam = account("Sam", false).await?;
    let nia = account("Nia", false).await?;
    let kim = account("Kim", false).await?;
    logged("");
    told();
    let mallory = "203.0.113.50";

    // Twenty-five wrong passwords from one client, each at an address nobody has, so that each
    // is looked at: no count of tries at one account stops them. Ten are written, with the
    // client and `unknown`; then one line says there were more.
    for typed in 0..25 {
        let answer = try_from(&app, mallory, &format!("nobody-{typed}@example.test"), "a guess").await;
        answer.assert_guest();
        let said = answer.session("errors").map(ToString::to_string).unwrap_or_default();
        assert!(
            said.contains("These credentials do not match"),
            "try {typed} was looked at: {said}"
        );
    }
    let [refused, kept_out, more] = lines();
    assert_eq!(refused.len(), 10, "{refused:?}");
    assert!(
        refused
            .iter()
            .all(|line| line.contains(&format!("client=\"{mallory}\"")) && line.contains("user=\"unknown\"")),
        "{refused:?}"
    );
    assert_eq!(more.len(), 1, "one line more, however many more there were: {more:?}");
    assert!(more[0].contains(&format!("client=\"{mallory}\"")), "{}", more[0]);
    assert!(kept_out.is_empty());
    // The application's own listener was told of every one, the ones past the tenth line too.
    let heard = told();
    assert_eq!(heard.len(), 25, "{heard:?}");
    assert!(heard.iter().all(|(_, known)| !known), "{heard:?}");

    // The client has used up its lines for addresses nobody has. A try at an account's password
    // is written all the same, with the account's id: nothing the client sends first keeps the
    // account it then tries out of the log. Seven tries at Ada's password are five looked at,
    // by the count of tries, and five lines: that count is what bounds the lines that name an
    // account.
    for sent in 0..7 {
        let answer = try_from(&app, mallory, &ada.email, "a guess").await;
        answer.assert_guest();
        let said = answer.session("errors").map(ToString::to_string).unwrap_or_default();
        assert_eq!(
            said.contains("Too many login attempts"),
            sent >= 5,
            "try {sent}: {said}"
        );
    }
    let [refused, kept_out, more] = lines();
    assert_eq!(refused.len(), 5, "{refused:?}");
    assert_eq!(naming(&refused, ada.id), 5, "each names the account: {refused:?}");
    assert!(kept_out.is_empty() && more.is_empty(), "{kept_out:?} {more:?}");
    let heard = told();
    assert_eq!(heard, vec![(ada.email.clone(), false); 5], "told of each one looked at");
    // In other capitals than the account is stored in, it is the same account and its line.
    let answer = try_from(&app, mallory, &eve.email.to_uppercase(), "a guess").await;
    answer.assert_guest();
    let [refused, _, more] = lines();
    assert_eq!(
        (naming(&refused, eve.id), refused.len(), more.len()),
        (1, 1, 0),
        "{refused:?}"
    );
    // And an address nobody has, in capitals, is still one of those that name nobody.
    try_from(&app, mallory, "NOBODY-AT-ALL@EXAMPLE.TEST", "a guess")
        .await
        .assert_guest();
    let [refused, _, _] = lines();
    assert!(refused.is_empty(), "{refused:?}");
    told();

    // The right password of an account that may not enter names an account, and is always
    // written: eight at Sam's are five looked at and five lines, five at Nia's five more, and
    // the one at Kim's after them is written too.
    for (account, tries) in [(&sam, 8), (&nia, 5), (&kim, 1)] {
        for _ in 0..tries {
            try_from(&app, mallory, &account.email, PASSWORD).await.assert_guest();
        }
    }
    let [refused, kept_out, more] = lines();
    assert_eq!(
        (
            naming(&kept_out, sam.id),
            naming(&kept_out, nia.id),
            naming(&kept_out, kim.id)
        ),
        (5, 5, 1),
        "{kept_out:?}"
    );
    assert_eq!(kept_out.len(), 11);
    assert!(refused.is_empty() && more.is_empty());
    let heard = told();
    assert_eq!(heard.len(), 11, "{heard:?}");
    assert!(
        heard.iter().all(|(_, known)| *known),
        "the account is handed over: {heard:?}"
    );

    // Another client's refused sign-ins are written: the first one used up its own lines only.
    let bob = "198.51.100.7";
    try_from(&app, bob, "nobody@example.test", "a guess")
        .await
        .assert_guest();
    let [refused, _, more] = lines();
    assert_eq!((refused.len(), more.len()), (1, 0), "{refused:?}");
    assert!(refused[0].contains(&format!("client=\"{bob}\"")), "{}", refused[0]);

    // Sent at once they are bounded as they are one after another: the count of lines is
    // taken before a line is written.
    let carol = "192.0.2.99";
    let emails: Vec<String> = (0..30).map(|typed| format!("nobody-{typed}@example.test")).collect();
    let answers = together(
        emails
            .iter()
            .map(|email| try_from(&app, carol, email, "a guess"))
            .collect(),
    )
    .await;
    assert!(answers.iter().all(|answer| answer.status().as_u16() == 302));
    let [refused, _, more] = lines();
    assert_eq!((refused.len(), more.len()), (10, 1), "{refused:?} {more:?}");

    // On IPv6 a client is its /64: however many of its addresses the tries come from, ten lines
    // in all, each with the address it came from, and then the one that says there were more, of
    // the network. An address the admin doesn't take is written once for the network, and so are
    // tries beyond the five at one account.
    let of_the_network = |last: usize| format!("2001:db8:9:9::{last:x}");
    for last in 1..=12 {
        try_from(
            &app,
            &of_the_network(last),
            &format!("nobody-{last}@example.test"),
            "a guess",
        )
        .await
        .assert_guest();
    }
    let [refused, _, more] = lines();
    assert_eq!((refused.len(), more.len()), (10, 1), "{refused:?} {more:?}");
    for (line, last) in refused.iter().zip(1..) {
        let whose = format!("client=\"{}\"", of_the_network(last));
        assert!(line.contains(&whose), "{whose}: {line}");
    }
    assert!(more[0].contains("client=\"2001:db8:9:9::/64\""), "{}", more[0]);
    for last in 1..=3 {
        try_from(&app, &of_the_network(last), "n\u{f6}body@example.test", "a guess").await;
    }
    let odd = logged("not an address the admin takes");
    assert_eq!(odd.len(), 1, "{odd:?}");
    for last in 1..=8 {
        try_from(&app, &of_the_network(last), &eve.email, "a guess").await;
    }
    let over = logged("too many tries at one account's password from this client");
    assert_eq!(over.len(), 1, "{over:?}");
    assert!(over[0].contains("client=\"2001:db8:9:9::/64\""), "{}", over[0]);

    // The ten are the limiter's: ten at once, and one more every six seconds after that.
    app.travel(7.seconds());
    for typed in 0..3 {
        try_from(&app, carol, &format!("nobody-{typed}@example.test"), "a guess")
            .await
            .assert_guest();
    }
    let [refused, _, _] = lines();
    assert_eq!(refused.len(), 1, "one more after six seconds: {refused:?}");

    // A refusal does the same work whether or not the address is an account's, within the ten
    // lines and beyond them: the same statements, so that how long one takes tells nobody
    // which addresses have accounts.
    let seen = std::sync::Arc::new(Mutex::new(Vec::new()));
    let kept = std::sync::Arc::clone(&seen);
    db::listen(move |query| {
        kept.lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(query.sql.clone())
    });
    let statements = || std::mem::take(&mut *seen.lock().unwrap_or_else(PoisonError::into_inner));
    let dave = "198.51.100.44";
    for beyond in [false, true] {
        if beyond {
            for typed in 0..12 {
                try_from(&app, dave, &format!("nobody-{typed}@example.test"), "a guess").await;
            }
        }
        statements();
        try_from(&app, dave, &eve.email, "a guess").await.assert_guest();
        let for_an_account = statements();
        try_from(&app, dave, "nobody-there@example.test", "a guess")
            .await
            .assert_guest();
        let for_nobody = statements();
        assert!(!for_an_account.is_empty());
        assert_eq!(for_an_account, for_nobody, "beyond the ten lines: {beyond}");
    }
    logged("");
    told();

    // A minute on, the first client's are written again.
    app.travel(61.seconds());
    try_from(&app, mallory, "nobody@example.test", "a guess")
        .await
        .assert_guest();
    let [refused, _, more] = lines();
    assert_eq!((refused.len(), more.len()), (1, 0), "{refused:?} {more:?}");

    // A sign-in that is made writes its own line and asks no count of lines: nothing of the
    // above stands in its way.
    let made = try_from(&app, bob, &ada.email, PASSWORD).await;
    made.assert_authenticated();
    assert_eq!(logged("Admin sign-in").len(), 1);
    assert!(told().iter().all(|(login, _)| *login != ada.email));

    Ok(())
}
