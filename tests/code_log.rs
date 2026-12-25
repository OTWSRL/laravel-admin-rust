//! What the admin writes in its log of the step after the password: what happened, to whom, and
//! never a code.
//!
//! One test, so that nothing else in this binary writes to the log it reads.

mod common;
#[path = "common/step.rs"]
mod step;

use common::*;
use step::*;

#[laravel::test]
async fn the_log_says_what_happened_and_no_code() -> laravel::Result<()> {
    keep_the_log();
    let step = Step::default();
    let app = with_step(&step).create();
    app.scope(async || {
        let ada = account("Ada", true).await?;
        step.clone().asks(&ada);
        let mut browser = Browser::new(&app);
        browser.sign_in(&ada, false).await;
        // The site is told which step it has, and is not told that a password is enough.
        let start = logged("");
        assert!(
            start
                .iter()
                .any(|line| line.contains("goes through this step") && line.contains("test step"))
        );
        assert!(
            !start
                .iter()
                .any(|line| line.contains("with a password and nothing else"))
        );

        browser.type_code("135791").await;
        browser.type_code(RIGHT).await.assert_authenticated_as(&ada);
        let all = logged("").join("\n");
        assert!(all.contains("a wrong code was typed"), "{all}");
        assert!(all.contains("Admin sign-in"), "{all}");
        for secret in ["135791", RIGHT, PASSWORD, ada.email.as_str()] {
            assert!(
                !all.contains(secret) && !start.join("").contains(secret),
                "{secret}: {all}"
            );
        }

        // An account that has had its tries is said once a minute, however many are sent.
        let mut browser = Browser::new(&app);
        browser.sign_in(&ada, false).await;
        for _ in 0..12 {
            browser.type_code("000000").await;
        }
        assert_eq!(logged("too many wrong codes").len(), 1);

        Ok(())
    })
    .await
}
