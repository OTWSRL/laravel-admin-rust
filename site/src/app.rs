use laravel::foundation::ApplicationBuilder;
use laravel::{Application, model};
use otwdesign_admin::RegistersAdmin;

use crate::admin::Accounts;
use crate::models::Account;
use crate::notes::Notes;

laravel::db::migrations!(fn migrations = "database/migrations");

pub fn configure() -> ApplicationBuilder {
    Application::configure()
        .with_migrations(migrations())
        .with_auth(|auth, _| {
            auth.session::<model::Users<Account>>();
        })
        .with_providers(|providers| {
            providers.add(otwdesign_admin::service_provider::<Account>());
        })
        .with_services(|app| {
            app.admin().capability("list_accounts", "See accounts");
            app.admin().capability("delete_accounts", "Delete accounts");
            app.admin().resource(Accounts).icon("users");
            app.admin().resource(Notes).icon("posts").order(80);
            // This application is a member of the package's workspace, so the lock file is one up.
            app.admin().packages(otwdesign_admin::packages!("../Cargo.lock"));
        })
        .with_routing(|routing, _| {
            routing.web(|route| {
                route.get("/", async || "The site's own home page.");
            });
        })
}
