//! What the log holds of a lost password, and what neither it nor the database does. One test, since
//! the log is the process's.

mod common;
#[path = "common/post.rs"]
mod post;

use common::*;
use laravel::time::ToSpan;
use post::*;

const ANOTHER: &str = "a password nobody may read";

#[laravel::test]
async fn the_log_names_whom_and_holds_no_secret() -> laravel::Result<()> {
    keep_the_log();
    let post = Post::default();
    let app = with_post(bare(), &post).with_env("QUEUE_CONNECTION", "sync").create();
    app.scope(async || {
        let ada = account("Ada", true).await?;
        account("Nora", false).await?;

        // The mail service refuses it, in words that quote the mail.
        post.state().mood = Mood::Fails;
        logged("");
        ask(&app, "ada@example.test").await;
        post.none().await;
        let lines = logged("it may have gone all the same");
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0].contains(&format!("user={}", ada.id)), "{}", lines[0]);
        // The address and the link's secret are taken out of what the service said.
        assert!(
            lines[0].contains("refused: …") && lines[0].contains("new-password#…"),
            "{}",
            lines[0]
        );
        assert!(!lines[0].contains("ada@"), "{}", lines[0]);
        post.state().mood = Mood::Well;
        app.travel(1.minutes());

        // It can't be told whether mail reaches people: that is an error, and the mail goes.
        post.state().reaches = Reaches::CantTell;
        logged("");
        let secret = link_for(&app, &post, "ada@example.test").await.secret();
        assert!(!warned("the mail service's own store is gone").is_empty());
        post.state().reaches = Reaches::People;

        // Asked for by a stranger, for somebody who can't sign in: a line for whoever looks into it.
        ask(&app, "nora@example.test").await;
        ask(&app, "nora@example.test").await;
        post.none().await;
        assert_eq!(logged("the account can't sign in").len(), 1);

        looked_at(&app, &secret).await;
        set(&app, &secret, "short").await;
        logged("");
        set(&app, &secret, ANOTHER).await.assert_ok();
        post.letter().await;
        let all = logged("");
        let set = all
            .iter()
            .filter(|line| line.contains("a user set a new password by a link"));
        assert_eq!(
            set.filter(|line| line.contains(&format!("{}", ada.id))).count(),
            1,
            "{all:#?}"
        );
        for line in &all {
            assert!(
                !line.contains(ANOTHER) && !line.contains(&secret[secret.len() - 64..]),
                "{line}"
            );
        }

        Ok(())
    })
    .await
}
