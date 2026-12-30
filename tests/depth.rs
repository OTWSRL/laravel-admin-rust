//! How much of a thread's stack the admin takes for itself. A thread that serves has two megabytes for everything a request
//! does, and one that runs out of them ends the whole program and not the request alone. In front of a handler stand the
//! admin's layers and the framework's, each of which takes its part of that in a program that is built without optimisation,
//! as whoever writes a package builds it. So the admin's are few, and here what it does runs on a thread with less than half of
//! the two megabytes: the rest is a package's.

mod common;

use common::*;
use laravel::model;
use laravel::prelude::*;
use laravel::testing::MakesHttpRequests;
use serde_json::json;
use tokio::runtime;

/// Enough for the change below, and too little for it with a layer for each thing that the admin asks.
const STACK: usize = 896 * 1024;

fn create() -> Application {
    base()
        .with_auth(|auth, _| {
            auth.session::<model::Users<Account>>();
        })
        .with_providers(|providers| {
            providers.add(otwdesign_admin::service_provider::<Account>());
        })
        .create()
}

/// Each request is a task of its own, as at a server: on the thread's stack is that request and nothing of this test.
#[test]
fn a_page_and_a_change_leave_most_of_a_threads_stack_to_a_package() -> laravel::Result<()> {
    let threads = runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .thread_stack_size(STACK)
        .enable_all()
        .build()?;
    threads.block_on(async {
        let app = create();
        app.scope(async || {
            let ada = account("Ada", true).await?;
            let page = app.get("/admin/users").acting_as(&ada);
            laravel::task::spawn(async move { page.await.assert_ok().status() }).await?;

            let form = json!({ "values": { "name": "helpers", "can_access_admin": "1" } });
            let change = app
                .post("/admin/roles")
                .acting_as(&ada)
                .with_session(typed_by(&ada))
                .json(form);
            laravel::task::spawn(async move { change.await.assert_created().status() }).await?;
            assert_eq!(held_by_role("helpers").await?, ["access_admin"]);

            Ok(())
        })
        .await
    })
}
