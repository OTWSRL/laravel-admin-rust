use laravel::config::mail::MailerConfig;
use laravel::foundation::ApplicationBuilder;
use laravel::http::middleware::LimitBody;
use laravel::{Application, model};
use otwdesign_admin::{RegistersAdmin, SiteAddress};

use crate::admin::Accounts;
use crate::bookmarks::{self, Bookmarks};
use crate::cupboard::{self, Cupboard};
use crate::files::{self, Covers, Files, Scans};
use crate::floor_plan;
use crate::genres::Genres;
use crate::keys::Keys;
use crate::letterhead::{self, Letterhead};
use crate::models::Account;
use crate::notes::Notes;
use crate::outbox::{self, Outbox};
use crate::phone::{self, Phone};
use crate::printing::{self, Drawer, Jobs, Printed, Printers};
use crate::receipts::Receipts;
use crate::reminders::{self, Reminders};
use crate::sharing::Sharing;
use crate::shelves::{Moving, Shelves};
use crate::signatures::Signatures;
use crate::signs::{self, Signs};
use crate::sources::{Reminder, Sources};
use crate::tasks::Tasks;
use crate::watchword::Watchword;
use crate::weather::Weather;

laravel::db::migrations!(fn migrations = "database/migrations");

pub fn configure() -> ApplicationBuilder {
    Application::configure()
        .with_migrations(migrations())
        .with_config(|config, _| {
            config.mail.add_mailer("drawer", MailerConfig::custom("drawer"));
            config
                .mail
                .add_mailer(outbox::MAILER, MailerConfig::custom(outbox::MAILER));
        })
        .with_auth(|auth, _| {
            auth.session::<model::Users<Account>>();
        })
        .with_providers(|providers| {
            // Long texts are saved in the admin: what the limit below takes from everyone is given
            // back to its forms, which take a long body only from someone signed in.
            providers.add(otwdesign_admin::service_provider::<Account>().middleware(LimitBody::megabytes(2)));
        })
        .with_middleware(|middleware, _| {
            // The framework reads a plain form for the method it names before it has chosen a
            // route, up to its limit on a body: the most anyone may send, then.
            middleware.prepend(LimitBody::bytes(64 * 1024));
        })
        .with_services(|app| {
            app.admin().capability("list_accounts", "See accounts");
            app.admin().capability("delete_accounts", "Delete accounts");
            app.admin().resource(Accounts).icon("users");
            app.admin().resource(Notes).icon("posts").order(80);
            // A library of files kept in memory, which the editor of a note chooses from.
            app.admin().resource(Files).icon("media").order(81);
            app.admin().library("files");
            // Records that each hold a file and a picture of the library, chosen in attachment
            // fields. An editor makes them, and may not see the library.
            app.admin()
                .capability("make_covers", "Make covers")
                .roles([otwdesign_admin::capability::EDITOR]);
            app.admin().resource(Covers).icon("media").order(81);
            // A box for larger files, which keeps nothing: for the tests of uploads without a place.
            // Its two screens stand under it in the menu.
            app.admin().resource(Scans).icon("media").order(82);
            app.admin()
                .menu("All Scans", "scans")
                .under("scans")
                .capability("list_accounts");
            app.admin().menu("Add Scan", "scans/new").under("scans");
            // And a page of the application's own that takes a file, made as the README says.
            app.admin().routes(|route| {
                otwdesign_admin::takes_files(
                    route.post("/scans/import", files::import),
                    4,
                    otwdesign_admin::capability::ACCESS_ADMIN,
                );
            });
            app.admin().resource(Tasks).icon("posts").order(83);
            app.admin().resource(Bookmarks).icon("book").order(84);
            app.admin().resource(Shelves).icon("archive").order(85);
            app.admin().page(Moving).under("shelves");
            // What the bookmarks' box of genres is made of, and adds to.
            app.admin().resource(Genres).icon("category").order(86);
            // Records with a history, whose form is kept while somebody types, and a page on the site.
            let address = SiteAddress::new(SIGNS).expect("an address of the site");
            app.admin().resource(Signs { address }).icon("megaphone").order(86);
            // A box and a column of one package on the screens of two others.
            app.admin()
                .extend("signs", Keys("signs"))
                .extend("shelves", Keys("shelves"));
            // Boxes that hold a file of the library: any file, on the same two, and a picture at the side of a bookmark.
            app.admin()
                .extend("signs", Receipts("signs"))
                .extend("shelves", Receipts("shelves"))
                .extend("bookmarks", Sharing);
            // And two boxes on the form of a note, which is laid out as a post's is.
            app.admin().extend("notes", Sources).extend("notes", Reminder);
            // The names the bookmarks' box of tags suggests.
            app.admin().routes(|route| {
                route.get("/bookmarks/names", bookmarks::names);
            });
            // What packages may add beside screens of their own: a step after the password, sections
            // on Profile and Edit User, and a settings screen.
            if !std::env::var("SITE_WATCHWORD").is_ok_and(|switch| switch == "off") {
                app.admin().sign_in_step(Watchword).section(Watchword);
            }
            app.admin().section(Signatures);
            app.admin().capability(reminders::MANAGE, "Change when notes remind");
            app.admin().settings(Reminders).under("notes");
            // Two more that have nothing to do with each other: one with files of the library and a colour, and one with a
            // choice that is searched for. An editor has both, and is shown less on each. Neither belongs to an item of
            // anybody's, so they stand under the admin's own.
            app.admin()
                .capability(letterhead::MANAGE, "Change the letterhead")
                .roles([otwdesign_admin::capability::EDITOR]);
            app.admin().settings(Letterhead).under("appearance");
            app.admin()
                .capability(phone::MANAGE, "Change who answers the phone")
                .roles([otwdesign_admin::capability::EDITOR]);
            app.admin().settings(Phone).under("settings");
            // Two pages of a package's own in the admin's frame: one that a card draws, and one with a view, a
            // stylesheet and a script of its own.
            app.admin()
                .capability(cupboard::SEE, "Take from the cupboard")
                .roles([otwdesign_admin::capability::EDITOR]);
            app.admin().capability(cupboard::FILL, "Fill the cupboard");
            app.admin().page(Cupboard).icon("products").order(88);
            app.admin().capability(floor_plan::SEE, "See and change who sits where");
            app.admin()
                .menu("Floor plan", "floor-plan")
                .icon("groups")
                .order(89)
                .capability(floor_plan::SEE);
            app.admin().routes(floor_plan::routes);
            app.views()
                .namespace(floor_plan::NAME, laravel::embed!("resources/floor/views"));
            app.routing()
                .assets(floor_plan::NAME, laravel::embed!("resources/floor/files"));
            // What a resource may have beside its list and its form, and a mailer that says of itself
            // whether what it is given reaches people.
            app.admin().capability(printing::MANAGE, "Set up printers");
            app.admin().capability(printing::READ, "See what was printed");
            app.admin().resource(Printers).icon("admin-generic").order(87);
            app.admin().resource(Jobs).under("printers");
            app.admin().belongings(Jobs);
            // Boxes on the Dashboard: one of a package that has screens too, and one that has nothing else.
            app.admin().dashboard(Printed).dashboard(Weather);
            app.admin().mail_driver("drawer", Drawer);
            app.mail().extend("drawer", async |_, _| Ok(Drawer));
            app.admin().mail_driver(outbox::MAILER, Outbox);
            app.mail().extend(outbox::MAILER, async |_, _| Ok(Outbox));
            // This application is a member of the package's workspace, so the lock file is one up.
            app.admin().packages(otwdesign_admin::packages!("../Cargo.lock"));
        })
        .with_routing(|routing, _| {
            routing.web(|route| {
                route.get("/", async || "The site's own home page.");
                route.get("/signs/{*path}", signs::show).middleware(signs::Plain);
                route.get("/kept/{index}", files::kept);
                // The same files under a folder the library names nowhere: see `files::address_of`.
                route.get("/stray/{index}", files::kept);
            });
            // The site's own logo, which the browser tests give the admin as its logo and icon. It has no session: a browser
            // may fetch it beside the next page, and of two requests in one session the later one says what is kept.
            routing.routes(|route| {
                route.get("/brand/logo.svg", async || {
                    laravel::http::Response::new(LOGO).with_header("content-type", "image/svg+xml")
                });
            });
        })
}

/// Where a door sign is seen: under the room its own one is in.
const SIGNS: &str = "/signs/{path}";

/// A logo of the example site's own: a green square.
const LOGO: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="120" height="60" viewBox="0 0 120 60"><rect width="120" height="60" fill="#0a7d5c"/></svg>"##;
