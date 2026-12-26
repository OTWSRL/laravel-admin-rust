//! A refused sign-in's line is written when the count that bounds such lines can't be kept: the
//! cache store took the count of tries at the password and then errs for the count of lines.
//! The line is what matters there, so a count that can't be kept never costs one.
//!
//! One test, so that nothing else in this binary writes to the log it reads.

mod common;
#[path = "common/fussy.rs"]
mod fussy_store;

use common::*;
use fussy_store::store_that_refuses;
use laravel::testing::prelude::*;

/// The client every sign-in of this test comes from.
const CLIENT: &str = "203.0.113.90";

/// Where the framework's limiter keeps the count named `name`: under the first half of the
/// name's SHA-256, in small hexadecimal digits.
fn kept_under(name: &str) -> String {
    use std::fmt::Write;

    let digest = <sha2::Sha256 as sha2::Digest>::digest(name.as_bytes());
    let mut written = String::new();
    for byte in &digest[..16] {
        // Writing into a `String` can't fail.
        let _ = write!(written, "{byte:02x}");
    }

    written
}

/// Every key is taken but the count of the client's refused sign-ins, which decides whether a line that
/// names nobody is still written.
fn counts_the_lines(_: &str, key: &str) -> bool {
    key.contains(&kept_under(&format!("admin-login-refused:{CLIENT}:said")))
}

/// A host behind a proxy it has named, whose cache store is the fussy one.
fn fussy() -> Application {
    store_that_refuses(bare(), counts_the_lines)
        .with_middleware(|middleware, _| {
            middleware.trust_proxies(["127.0.0.1", "0.0.0.0"]);
        })
        .create()
}

#[laravel::test(app = fussy)]
async fn a_refused_sign_in_is_written_when_the_count_of_its_lines_cannot_be_kept(
    app: Application,
) -> laravel::Result<()> {
    keep_the_log();
    let ada = account("Ada", true).await?;
    app.get("/admin/login").await.assert_ok();
    logged("");

    // Twelve wrong passwords from one client at addresses nobody has, and one at an account's:
    // each is looked at, and each leaves its line, since nothing could count the client's lines.
    for typed in 0..12 {
        app.post("/admin/login")
            .from("/admin/login")
            .header("x-forwarded-for", CLIENT)
            .form([
                ("email", format!("nobody-{typed}@example.test").as_str()),
                ("password", "a guess"),
            ])
            .await
            .assert_guest();
    }
    app.post("/admin/login")
        .from("/admin/login")
        .header("x-forwarded-for", CLIENT)
        .form([("email", ada.email.as_str()), ("password", "a guess")])
        .await
        .assert_guest();
    let refused = logged("message=Admin sign-in refused ");
    assert_eq!(refused.len(), 13, "{refused:?}");
    assert_eq!(
        refused.iter().filter(|line| line.contains("user=\"unknown\"")).count(),
        12,
        "{refused:?}"
    );

    Ok(())
}
