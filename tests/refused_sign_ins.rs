//! A sign-in the admin looked at and refused leaves a line that names the client and the account,
//! bounded for each client: someone who goes on typing addresses can't fill the log.
//!
//! One test, so that nothing else in this binary writes to the log it reads.

mod common;

use std::future::Future;
use std::task::Poll;

use common::*;
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;

/// A host behind a proxy it has named, so that a request can say which client it comes from.
fn behind_a_proxy() -> Application {
    bare()
        .with_middleware(|middleware, _| {
            middleware.trust_proxies(["127.0.0.1", "0.0.0.0"]);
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
/// password of an account that may not enter, and the two lines that say there were more.
fn lines() -> [Vec<String>; 4] {
    let all = logged("");
    let of = |what: &str| {
        all.iter()
            .filter(|line| line.contains(what))
            .cloned()
            .collect::<Vec<_>>()
    };
    let refused: Vec<String> = all
        .iter()
        .filter(|line| line.contains("message=Admin sign-in refused "))
        .cloned()
        .collect();

    [
        refused,
        of("Admin sign-in refused: the account may not enter the admin"),
        of("more sign-ins from this client were refused than are written down this minute"),
        of("more sign-ins to accounts that may not enter the admin"),
    ]
}

#[laravel::test(app = behind_a_proxy)]
async fn a_client_fills_ten_lines_a_minute_with_refused_sign_ins_and_no_more(app: Application) -> laravel::Result<()> {
    keep_the_log();
    let ada = account("Ada", true).await?;
    // Sam and Nia hold no role that enters the admin.
    let sam = account("Sam", false).await?;
    let nia = account("Nia", false).await?;
    logged("");
    let mallory = "203.0.113.50";

    // Twenty-five wrong passwords from one client, each at another address, so that each is
    // looked at: no count of tries at one account stops them. Ten are written, with the
    // client and the account's id or `unknown`; then one line says there were more.
    for typed in 0..25 {
        let email = if typed == 3 {
            ada.email.clone()
        } else {
            format!("nobody-{typed}@example.test")
        };
        let answer = try_from(&app, mallory, &email, "a guess").await;
        answer.assert_guest();
        let said = answer.session("errors").map(ToString::to_string).unwrap_or_default();
        assert!(
            said.contains("These credentials do not match"),
            "try {typed} was looked at: {said}"
        );
    }
    let [refused, kept_out, more, more_kept_out] = lines();
    assert_eq!(refused.len(), 10, "{refused:?}");
    assert!(
        refused
            .iter()
            .all(|line| line.contains(&format!("client=\"{mallory}\""))),
        "{refused:?}"
    );
    assert_eq!(
        refused.iter().filter(|line| line.contains("user=\"unknown\"")).count(),
        9,
        "{refused:?}"
    );
    assert!(refused[3].contains(&format!("user=\"{}\"", ada.id)), "{}", refused[3]);
    assert_eq!(more.len(), 1, "one line more, however many more there were: {more:?}");
    assert!(more[0].contains(&format!("client=\"{mallory}\"")), "{}", more[0]);
    assert!(kept_out.is_empty() && more_kept_out.is_empty());

    // Nothing but lines is lost: the tries at one account are still counted, and the sixth at
    // Ada's password from this client is not looked at.
    for _ in 0..4 {
        try_from(&app, mallory, &ada.email, "a guess").await.assert_guest();
    }
    let sixth = try_from(&app, mallory, &ada.email, PASSWORD).await;
    sixth.assert_guest();
    let said = sixth.session("errors").map(ToString::to_string).unwrap_or_default();
    assert!(said.contains("Too many login attempts"), "{said}");
    logged("");

    // The right password of an account that may not enter is another matter than a wrong one,
    // and has lines of its own: the wrong passwords above have used up none of them.
    try_from(&app, mallory, &sam.email, PASSWORD).await.assert_guest();
    let [refused, kept_out, more, more_kept_out] = lines();
    assert_eq!(kept_out.len(), 1, "{kept_out:?}");
    assert!(kept_out[0].contains(&format!("user={} ", sam.id)), "{}", kept_out[0]);
    assert!(refused.is_empty() && more.is_empty() && more_kept_out.is_empty());

    // Another client's refused sign-ins are written: the first one used up its own lines only.
    let bob = "198.51.100.7";
    try_from(&app, bob, "nobody@example.test", "a guess")
        .await
        .assert_guest();
    try_from(&app, bob, &nia.email, PASSWORD).await.assert_guest();
    let [refused, kept_out, more, more_kept_out] = lines();
    assert_eq!((refused.len(), kept_out.len()), (1, 1), "{refused:?} {kept_out:?}");
    assert!(refused[0].contains(&format!("client=\"{bob}\"")), "{}", refused[0]);
    assert!(more.is_empty() && more_kept_out.is_empty());

    // The lines of the second kind are bounded in the same way: fifteen right passwords of
    // accounts that may not enter, five at each of three, are ten lines and one that says more.
    let kim = account("Kim", false).await?;
    for (email, tries) in [(&sam.email, 4), (&nia.email, 5), (&kim.email, 5)] {
        for _ in 0..tries {
            try_from(&app, mallory, email, PASSWORD).await.assert_guest();
        }
    }
    let [refused, kept_out, more, more_kept_out] = lines();
    assert_eq!(kept_out.len(), 9, "one of the ten was written above: {kept_out:?}");
    assert_eq!(more_kept_out.len(), 1, "{more_kept_out:?}");
    assert!(
        more_kept_out[0].contains(&format!("client=\"{mallory}\"")),
        "{}",
        more_kept_out[0]
    );
    assert!(refused.is_empty() && more.is_empty());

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
    let [refused, _, more, _] = lines();
    assert_eq!((refused.len(), more.len()), (10, 1), "{refused:?} {more:?}");

    // A minute on, the first client's are written again.
    app.travel(61.seconds());
    try_from(&app, mallory, "nobody@example.test", "a guess")
        .await
        .assert_guest();
    let [refused, _, more, _] = lines();
    assert_eq!((refused.len(), more.len()), (1, 0), "{refused:?} {more:?}");

    // A sign-in that is made writes its own line and asks no count of lines: nothing of the
    // above stands in its way.
    let made = try_from(&app, bob, &ada.email, PASSWORD).await;
    made.assert_authenticated();
    assert_eq!(logged("Admin sign-in").len(), 1);

    Ok(())
}
