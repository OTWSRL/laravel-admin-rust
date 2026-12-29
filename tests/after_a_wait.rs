//! A change waits for its sender's account, or for the row it is about, and whoever holds that takes something from the
//! sender meanwhile. Every screen of the admin's and every way a package can ask goes by what is so after the wait.
//!
//! It takes a database server: SQLite has one writer, and nothing waits for a row there.

mod common;
#[path = "common/post.rs"]
mod post;
#[path = "common/step.rs"]
mod step;

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use common::*;
use laravel::auth::{Authenticatable, RememberToken};
use laravel::config::database::ConnectionConfig;
use laravel::db::{self, col, values};
use laravel::foundation::ApplicationBuilder;
use laravel::hash::PasswordHash;
use laravel::model::{Users, create, model, update};
use laravel::prelude::{Params, Request};
use laravel::testing::prelude::*;
use laravel::testing::{TestRequest, TestResponse};
use laravel::time::ToSpan;
use otwdesign_admin::capability::{
    ACCESS_ADMIN, ADMINISTRATOR, CREATE_USERS, DELETE_USERS, EDIT_USERS, LIST_USERS, MANAGE_ROLES,
};
use otwdesign_admin::{
    About, Access, Act, AdminUser, Answer, Asks, Card, Field, Group, Held, Invalid, NewUser, Person, RegistersAdmin,
    Section, SettingsScreen, UserChanges, Values,
};
use post::Post;
use serde_json::json;
use spatie_permission::{HasRoles, PermissionConfig, PermissionRegistrar};
use step::{Browser, CODE, RIGHT, Step, marked};
use tokio::sync::oneshot::{Sender, channel};
use tokio::task::JoinHandle;

// ── What goes meanwhile, and where it is asked ──────────────────────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Meanwhile {
    Nothing,
    /// A way to prove oneself is set up, which the step's query finds.
    AWay,
    /// One that the step knows of by itself, with no query to find it by.
    AWayTheStepKnows,
    TheRole,
    /// The right to enter the admin, taken from the role.
    ToEnter,
    /// The right this one change asks for, taken from the role: the admin is theirs to enter still.
    TheRight,
    TheSession,
    ThePassword,
    TheAccount,
    /// Whom the admin edits is found by a column of theirs, by another table, or by what the application knows itself.
    OutByAColumn,
    OutByAnotherTable,
    OutByItself,
    /// Whoever has their account writes the one that the change is about too, as a package's change may that holds its
    /// sender's.
    TheOtherIsWritten,
    /// What the code of their session was right for is over: the step's query finds that, or the step knows it by itself.
    AnotherMark,
    AnotherMarkTheStepKnows,
}

const EACH: [Meanwhile; 13] = [
    Meanwhile::Nothing,
    Meanwhile::AWay,
    Meanwhile::AWayTheStepKnows,
    Meanwhile::TheRole,
    Meanwhile::ToEnter,
    Meanwhile::TheRight,
    Meanwhile::TheSession,
    Meanwhile::ThePassword,
    Meanwhile::TheAccount,
    Meanwhile::OutByAColumn,
    Meanwhile::OutByAnotherTable,
    Meanwhile::OutByItself,
    Meanwhile::TheOtherIsWritten,
];

/// For a session in which a code was typed: the step's question is another one, and goes along with all the others.
const EACH_BY_A_CODE: [Meanwhile; 6] = [
    Meanwhile::Nothing,
    Meanwhile::AnotherMark,
    Meanwhile::AnotherMarkTheStepKnows,
    Meanwhile::TheRole,
    Meanwhile::ToEnter,
    Meanwhile::TheSession,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Door {
    /// `made_held_within`.
    Held,
    /// `now`, once the change holds the row it is about.
    BehindARow,
    Manage,
    OwnCard,
    TheirCard,
    Profile,
    AddARole,
    EditARole,
    DeleteARole,
    AddAUser,
    EditAUser,
    DeleteAUser,
    SendALink,
    Settings,
    ManagersSettings,
}

const OF_PACKAGES: &[Door] = &[
    Door::Held,
    Door::BehindARow,
    Door::Manage,
    Door::OwnCard,
    Door::TheirCard,
    Door::Settings,
];
const OF_THE_ADMIN: &[Door] = &[
    Door::Profile,
    Door::AddARole,
    Door::EditARole,
    Door::DeleteARole,
    Door::AddAUser,
    Door::EditAUser,
    Door::DeleteAUser,
    Door::SendALink,
    Door::ManagersSettings,
];

/// What comes of the change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Comes {
    Made,
    /// The same, and what came meanwhile waited until that was kept.
    MadeFirst,
    Refused,
    /// The code is asked for first.
    Asked,
    /// Profile says in words that it changes nothing of somebody whom the admin doesn't edit, or who is gone.
    Told,
    /// Whom it is about isn't there: a `404`, or that nobody was deleted.
    NotThere,
}

/// The one row that something else has while the change is made. Never two: a change that waits for the first of two is not
/// seen to wait for the second.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Has {
    /// The account of whoever makes the change.
    TheSenders,
    /// That of whom the change is about.
    Theirs,
    /// The same, and what comes meanwhile comes to them.
    TheirsAndTheyGo,
}

impl Meanwhile {
    /// Whether it changes the row of the account.
    const fn is_on_their_row(self) -> bool {
        matches!(self, Self::ThePassword | Self::TheAccount | Self::OutByAColumn)
    }
}

impl Door {
    /// The rows it waits for.
    fn waits_for(self) -> &'static [Has] {
        match self {
            Self::BehindARow => &[Has::Theirs],
            _ if self.holds_two() => &[Has::TheSenders, Has::Theirs, Has::TheirsAndTheyGo],
            _ => &[Has::TheSenders],
        }
    }

    /// Whether something may come `meanwhile`, while something else `has` that row.
    fn may_come(self, has: Has, meanwhile: Meanwhile) -> bool {
        match meanwhile {
            Meanwhile::TheRight if has != Has::TheirsAndTheyGo => self.asks().is_some(),
            Meanwhile::TheAccount | Meanwhile::OutByAColumn | Meanwhile::OutByAnotherTable | Meanwhile::OutByItself => {
                true
            }
            Meanwhile::TheOtherIsWritten => self.holds_two() && has == Has::TheSenders,
            _ => has != Has::TheirsAndTheyGo,
        }
    }

    /// Whether it holds the sender's account, and then that of whom it is about.
    const fn holds_two(self) -> bool {
        matches!(self, Self::TheirCard | Self::EditAUser | Self::DeleteAUser)
    }

    /// The right it asks for besides the one to enter the admin. What is one's own takes no other.
    fn asks(self) -> Option<&'static str> {
        match self {
            Self::OwnCard | Self::Profile => None,
            Self::Held | Self::BehindARow | Self::Settings | Self::ManagersSettings => Some(LIST_USERS),
            Self::Manage | Self::TheirCard | Self::EditAUser | Self::SendALink => Some(EDIT_USERS),
            Self::AddARole | Self::EditARole | Self::DeleteARole => Some(MANAGE_ROLES),
            Self::AddAUser => Some(CREATE_USERS),
            Self::DeleteAUser => Some(DELETE_USERS),
        }
    }

    /// What it comes to on a site whose admin `edits_everybody`, or only some.
    fn comes(self, has: Has, meanwhile: Meanwhile, edits_everybody: bool) -> Comes {
        match meanwhile {
            Meanwhile::TheAccount if has == Has::TheirsAndTheyGo => Comes::NotThere,
            _ if has == Has::TheirsAndTheyGo && edits_everybody => Comes::Made,
            _ if has == Has::TheirsAndTheyGo => Comes::NotThere,
            Meanwhile::Nothing | Meanwhile::TheOtherIsWritten => Comes::Made,
            // The sender's own row is the change's while it waits for the other.
            _ if meanwhile.is_on_their_row() && has == Has::Theirs && self.holds_two() => Comes::MadeFirst,
            Meanwhile::AWay
            | Meanwhile::AWayTheStepKnows
            | Meanwhile::AnotherMark
            | Meanwhile::AnotherMarkTheStepKnows => Comes::Asked,
            Meanwhile::OutByAColumn | Meanwhile::OutByAnotherTable | Meanwhile::OutByItself => match self {
                _ if edits_everybody => Comes::Made,
                // What is their own they may change all the same.
                Self::OwnCard | Self::Settings => Comes::Made,
                Self::Profile => Comes::Told,
                _ => Comes::Refused,
            },
            Meanwhile::TheAccount if self == Self::Profile => Comes::Told,
            _ => Comes::Refused,
        }
    }
}

// ── The site ────────────────────────────────────────────────────────────────────────────────

/// Whom an application that keeps such a list to itself leaves out of the users of its admin, by its name: the sites of
/// tests that run beside each other give their accounts the same ids.
static LEFT_OUT: Mutex<BTreeSet<(String, i64)>> = Mutex::new(BTreeSet::new());

fn leaves_out(id: i64) {
    LEFT_OUT
        .lock()
        .unwrap()
        .insert((laravel::config().app.name.clone(), id));
}

fn whom_it_leaves_out() -> Vec<i64> {
    let (all, here) = (LEFT_OUT.lock().unwrap(), &laravel::config().app.name);

    all.iter().filter(|(site, _)| site == here).map(|(_, id)| *id).collect()
}

/// A user of an application that finds those of its admin by another table, `left_out`, and by what it knows itself.
#[model(table = "accounts")]
#[derive(Authenticatable)]
struct Teammate {
    id: i64,
    name: String,
    email: String,
    #[serde(skip)]
    password: PasswordHash,
    #[serde(skip)]
    remember_token: Option<RememberToken>,
    staff: bool,
}

impl AdminUser for Teammate {
    fn admin_name(&self) -> String {
        self.name.clone()
    }

    fn admin_email(&self) -> String {
        self.email.clone()
    }

    async fn admin_create(new: NewUser) -> laravel::Result<Self> {
        create!(Teammate {
            name: new.name,
            email: new.email,
            password: new.password,
            staff: false,
        })
        .await
    }

    async fn admin_update(mut self, changes: UserChanges) -> laravel::Result<()> {
        update!(self {
            name: changes.name,
            email: changes.email
        })
        .await
    }

    async fn admin_delete(self) -> laravel::Result<()> {
        self.delete().await
    }

    fn admin_users() -> db::Builder<Self> {
        let known = whom_it_leaves_out();
        let out = db::table("left_out").select(["user_id"]);

        Self::query().filter(Self::staff.eq(true) & !Self::id.is_in(out) & !Self::id.is_in(known))
    }
}

/// How often something was changed by a package's card or a settings screen.
#[derive(Clone, Default)]
struct Changed(Arc<Mutex<usize>>);

impl Changed {
    fn once_more(&self) {
        *self.0.lock().unwrap() += 1;
    }

    fn so_far(&self) -> usize {
        *self.0.lock().unwrap()
    }
}

struct OwnWay;

impl Section for OwnWay {
    fn id(&self) -> &str {
        "own_way"
    }

    fn title(&self) -> &str {
        "Own way"
    }

    async fn show(&self, _: &About) -> laravel::Result<Option<Card>> {
        Ok(Some(Card::new()))
    }

    fn asks(&self, _: &str) -> Asks {
        Asks::Never
    }

    async fn act(&self, act: &Act) -> laravel::Result<Answer> {
        let person = act.about().person().id().to_owned();
        act.change(async move { db::table("cards").insert(values! { person: person }).await.map(drop) })
            .await?;

        Ok(Answer::done("Done."))
    }
}

struct Names {
    changed: Changed,
    of_managers: bool,
}

impl SettingsScreen for Names {
    fn slug(&self) -> &str {
        if self.of_managers { "managers-names" } else { "names" }
    }

    fn label(&self) -> &str {
        "Names"
    }

    fn capability(&self) -> &str {
        LIST_USERS
    }

    fn managers_only(&self) -> bool {
        self.of_managers
    }

    fn asks(&self) -> Asks {
        Asks::Never
    }

    async fn groups(&self, _: &Request) -> laravel::Result<Vec<Group>> {
        Ok(vec![Group::new("Names").field(Field::text("name", "Name"))])
    }

    async fn load(&self) -> laravel::Result<Values> {
        Ok(Values::new())
    }

    async fn save(&self, _: Values, _: &Person) -> laravel::Result<Result<(), Invalid>> {
        self.changed.once_more();

        Ok(Ok(()))
    }
}

/// A package renames somebody, and asks as the README says.
async fn renames<U: AdminUser>(
    Params((how, id)): Params<(String, i64)>,
    request: Request,
) -> laravel::Result<&'static str> {
    let Some(access) = Access::of(&request) else {
        laravel::abort!(403)
    };
    let row = db::table("accounts").filter(col("id").eq(id));
    let rename = row.clone();
    let rename = async move { rename.update(values! { name: "Renamed" }).await.map(drop) };
    match how.as_str() {
        "held" => access
            .made_held_within::<U, _>(8, async |_, now| {
                if !now.can(LIST_USERS).await? {
                    laravel::abort!(403);
                }

                rename.await
            })
            .await?
            .said(|(), _| ())?,
        "behind-a-row" => access
            .made_within(8, async |_| {
                row.lock_for_update().value::<i64>("id").await?;
                if !access.now::<U>().await?.can(LIST_USERS).await? {
                    laravel::abort!(403);
                }

                rename.await
            })
            .await?
            .said(|(), _| ())?,
        _ => access.manage("edit_users", "a name", rename).await?,
    }

    Ok("Renamed.")
}

struct Site {
    app: laravel::Application,
    step: Step,
    post: Post,
    changed: Changed,
    edits_everybody: bool,
}

/// A site on a server, with a database of its own called `name`.
async fn site<U: AdminUser>(app: ApplicationBuilder, name: &str, edits_everybody: bool) -> laravel::Result<Site> {
    on_a_database_of_its_own(name).await?;
    let (step, post, changed) = (Step::default(), Post::default(), Changed::default());
    let (asked, made) = (step.clone(), changed.clone());
    let app = app
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        // In a test's own surroundings the admin leaves a transaction as it is, since that is the test's.
        .with_env("APP_ENV", "staging")
        .with_env("APP_NAME", name)
        .with_env("DB_CONNECTION", database().0)
        .with_env("DATABASE_URL", on_the_server(name))
        .with_env("DB_MAX_CONNECTIONS", "5")
        .with_env("SESSION_DRIVER", "database")
        .with_migrations(migrations())
        .with_providers(|providers| {
            providers.add(otwdesign_admin::service_provider::<U>());
        })
        .with_services(move |app| {
            app.admin().sign_in_step(asked.clone());
            app.admin().section(OwnWay);
            for of_managers in [false, true] {
                app.admin().settings(Names {
                    changed: made.clone(),
                    of_managers,
                });
            }
            app.admin().routes(|route| {
                route.post("/renames/{how}/{id}", renames::<U>);
            });
        });
    let app = post::with_post(app, &post).create();
    app.scope(async || {
        app.command("migrate --force").await.assert_exit_code(0);
        for table in [
            "left_out (user_id bigint not null primary key)",
            "cards (person varchar(20) not null)",
        ] {
            let made = db::AssertSqlSafe(format!("create table {table}"));
            db::default_connection()?.query(made).statement().await?;
        }

        Ok::<_, laravel::Error>(())
    })
    .await?;
    step.state().in_a_table = true;

    Ok(Site {
        app,
        step,
        post,
        changed,
        edits_everybody,
    })
}

// ── Each door, with each thing gone meanwhile ───────────────────────────────────────────────

/// Holds one row in a transaction, does there what comes `meanwhile` to `id`, by whom `door` is used, and lets go after a
/// while. It says when it has the row.
async fn takes(
    step: Step,
    row: db::Builder,
    (id, other): (i64, i64),
    (door, meanwhile): (Door, Meanwhile),
    has_it: Sender<()>,
) {
    let made = db::transaction(async |_| {
        assert!(row.lock_for_update().value::<i64>("id").await?.is_some());
        comes_to(id, door, meanwhile).await?;
        let _ = has_it.send(());
        laravel::task::sleep(400.milliseconds()).await;
        // Nothing tells the database of these, so they have to come while the change waits already.
        match meanwhile {
            Meanwhile::AWayTheStepKnows => drop(step.state().asked.insert(id.to_string())),
            Meanwhile::AnotherMarkTheStepKnows => drop(step.state().marked_by_itself.insert(id.to_string())),
            Meanwhile::OutByItself => leaves_out(id),
            // While the change waits: each of the two has a row that the other needs, where it takes them the other way round.
            Meanwhile::TheOtherIsWritten => {
                let theirs = db::table("accounts").filter(col("id").eq(other));
                theirs.update(values! { staff: true }).await?;
            }
            _ => {}
        }

        Ok::<_, laravel::Error>(())
    });
    made.await.expect("what came meanwhile was kept");
}

/// What comes `meanwhile` to `id`, as far as a database knows of it.
async fn comes_to(id: i64, door: Door, meanwhile: Meanwhile) -> laravel::Result<()> {
    let own = db::table("accounts").filter(col("id").eq(id));
    match meanwhile {
        Meanwhile::AWay => drop(account(&format!("Way of {id}"), false).await?),
        Meanwhile::AnotherMark => drop(marked(id, "second").await?),
        Meanwhile::TheRole => {
            let theirs = db::table("model_has_roles").filter(col("model_id").eq(id));
            assert!(theirs.delete().await? > 0);
        }
        Meanwhile::ToEnter | Meanwhile::TheRight => {
            let right = goes_from_the_role(door, meanwhile).expect("a right");
            let of_the = |table: &str, name: &str| db::table(table).filter(col("name").eq(name)).select(["id"]);
            let hers = db::table("role_has_permissions")
                .filter(col("role_id").is_in(of_the("roles", CHIEF)))
                .filter(col("permission_id").is_in(of_the("permissions", right)));
            assert_eq!(hers.delete().await?, 1);
        }
        Meanwhile::TheSession => {
            let theirs = db::table("sessions").filter(col("user_id").eq(id));
            assert!(theirs.delete().await? > 0);
        }
        Meanwhile::ThePassword => drop(own.update(values! { password: "of-somebody-else" }).await?),
        Meanwhile::TheAccount => drop(own.delete().await?),
        Meanwhile::OutByAColumn => drop(own.update(values! { staff: false }).await?),
        Meanwhile::OutByAnotherTable => {
            db::table("left_out").insert(values! { user_id: id }).await?;
        }
        Meanwhile::Nothing
        | Meanwhile::AWayTheStepKnows
        | Meanwhile::AnotherMarkTheStepKnows
        | Meanwhile::OutByItself
        | Meanwhile::TheOtherIsWritten => {}
    }

    Ok(())
}

/// Waits until the change holds the account `id`, however long the application takes to get there.
async fn is_had(id: i64) {
    let row = db::table("accounts")
        .filter(col("id").eq(id))
        .lock_for_update()
        .no_wait();
    let since = Instant::now();
    while db::transaction(async |_| row.clone().value::<i64>("id").await)
        .await
        .is_ok()
    {
        assert!(since.elapsed().as_secs() < 10, "the change never held the account");
        laravel::task::sleep(5.milliseconds()).await;
    }
}

/// The same of the sender's own account, in a transaction of its own while the change waits for the row of `other`. It says
/// whether the change was kept already when this had the row and wasn't kept itself: somebody else was asked, who sees what
/// is kept and nothing more.
async fn comes_to_the_senders((id, other): (i64, i64), door: Door, meanwhile: Meanwhile) -> bool {
    if door.holds_two() {
        is_had(id).await;
    } else {
        laravel::task::sleep(150.milliseconds()).await;
    }
    let came = db::transaction(async |_| {
        comes_to(id, door, meanwhile).await?;

        let (says, said) = channel();
        laravel::task::background(async move {
            let _ = says.send(door.is_kept(id, other).await);

            Ok(())
        })?;

        said.await.expect("it is asked")
    });

    came.await.expect("it is kept")
}

/// The right that is taken from the role meanwhile, if one is.
fn goes_from_the_role(door: Door, meanwhile: Meanwhile) -> Option<&'static str> {
    match meanwhile {
        Meanwhile::ToEnter => Some(ACCESS_ADMIN),
        Meanwhile::TheRight => door.asks(),
        _ => None,
    }
}

impl Door {
    async fn request(self, app: &laravel::Application, hers: &mut Browser<'_>, cy: &Account) -> TestRequest {
        let form = json!({ "values": { "name": "Renamed", "email": cy.email, "role": HELPER } });
        let users = |action: &str| json!({ "action": action, "ids": [cy.id.to_string()] });
        let role = if matches!(self, Self::EditARole | Self::DeleteARole) {
            let role = format!("role-{}", cy.id);
            role_with(&role, &[ACCESS_ADMIN]).await.expect("a role");
            let role = db::table("roles").filter(col("name").eq(role)).value::<i64>("id").await;

            role.expect("it is read").expect("it is there").to_string()
        } else {
            String::new()
        };

        match self {
            Self::Held => app.post(format!("/admin/renames/held/{}", cy.id)),
            Self::BehindARow => app.post(format!("/admin/renames/behind-a-row/{}", cy.id)),
            Self::Manage => app.post(format!("/admin/renames/manage/{}", cy.id)),
            Self::OwnCard => app.post("/admin/profile/sections/own_way/remove").json(json!({})),
            Self::TheirCard => app
                .post(format!("/admin/users/{}/sections/own_way/remove", cy.id))
                .json(json!({})),
            Self::Profile => app
                .put("/admin/profile")
                .json(json!({ "values": { "name": "Renamed" } })),
            Self::AddARole => app
                .post("/admin/roles")
                .json(json!({ "values": { "name": format!("role-{}", cy.id), "can_access_admin": "1" } })),
            Self::EditARole => app
                .put(format!("/admin/roles/{role}/edit"))
                .json(json!({ "values": { "name": format!("renamed-{}", cy.id), "can_access_admin": "1" } })),
            Self::DeleteARole => app
                .post("/admin/roles/bulk")
                .json(json!({ "action": "delete", "ids": [role] })),
            Self::AddAUser => app.post("/admin/users").json(json!({
                "values": { "name": "Dee", "email": format!("of-{}@example.test", cy.id), "role": HELPER, "password": json!(PASSWORD).to_string() }
            })),
            Self::EditAUser => app.put(format!("/admin/users/{}/edit", cy.id)).json(form),
            Self::DeleteAUser => app.post("/admin/users/bulk").json(users("delete")),
            Self::SendALink => app.post("/admin/users/bulk").json(users("send_reset")),
            Self::Settings | Self::ManagersSettings => {
                let of = if self == Self::Settings {
                    "names"
                } else {
                    "managers-names"
                };
                let path = format!("/admin/settings/{of}");
                let seen = hers.page(&path).await["props"]["options"]["seen"].clone();

                app.put(&path).json(json!({ "values": { "name": "Cy" }, "seen": seen }))
            }
        }
    }

    /// Whether what one of the doors that hold two changes is in the database.
    async fn is_kept(self, id: i64, other: i64) -> laravel::Result<bool> {
        let card = async |id: i64| {
            let theirs = db::table("cards").filter(col("person").eq(id.to_string()));

            theirs.exists().await
        };

        match self {
            Self::OwnCard => card(id).await,
            Self::TheirCard => card(other).await,
            Self::DeleteAUser => Ok(Account::find(other).await?.is_none()),
            _ => Ok(Account::find(other).await?.is_some_and(|there| there.name == "Renamed")),
        }
    }

    /// Whether the change was made.
    async fn is_made(self, site: &Site, (ada, cy): (&Account, &Account), before: usize) -> laravel::Result<bool> {
        let is_there = async |table: &'static str, by: &'static str, name: String| {
            db::table(table).filter(col(by).eq(name)).exists().await
        };

        Ok(match self {
            Self::Held
            | Self::BehindARow
            | Self::Manage
            | Self::OwnCard
            | Self::TheirCard
            | Self::EditAUser
            | Self::DeleteAUser => self.is_kept(ada.id, cy.id).await?,
            Self::Profile => Account::find(ada.id)
                .await?
                .is_some_and(|there| there.name == "Renamed"),
            Self::Settings | Self::ManagersSettings => site.changed.so_far() > before,
            Self::AddARole => is_there("roles", "name", format!("role-{}", cy.id)).await?,
            Self::EditARole => is_there("roles", "name", format!("renamed-{}", cy.id)).await?,
            Self::DeleteARole => !is_there("roles", "name", format!("role-{}", cy.id)).await?,
            Self::AddAUser => is_there("accounts", "email", format!("of-{}@example.test", cy.id)).await?,
            Self::SendALink => {
                laravel::task::sleep(250.milliseconds()).await;

                site.post.taken().iter().any(|letter| letter.to == cy.email)
            }
        })
    }
}

/// The role of whoever a change is about: they may sign in to the admin.
const HELPER: &str = "helper";

/// That of whoever makes it. It holds what the Administrator role holds, so it manages, and one right may go from it alone:
/// whoever holds what is left of the Administrator role manages still.
const CHIEF: &str = "chief";

/// Somebody whom each kind of site has among the users of its admin.
async fn with_a_role<U: AdminUser + HasRoles>(name: &str, role: &str) -> laravel::Result<Account> {
    let somebody = account(name, false).await?;
    let row = db::table("accounts").filter(col("id").eq(somebody.id));
    row.clone().update(values! { staff: true }).await?;
    // Spatie keeps whose role it is by the model's name.
    row.first::<U>().await?.expect("it is there").assign_role(role).await?;

    Ok(somebody)
}

/// Goes through each of `doors` with each thing that may go while it waits.
async fn each_goes_by_what_is_so_then<U: AdminUser + HasRoles>(site: Site, doors: &[Door]) -> laravel::Result<()> {
    let app = &site.app;
    app.scope(async || {
        role_with(HELPER, &[ACCESS_ADMIN]).await?;
        let all = held_by_role(ADMINISTRATOR).await?;
        role_with(CHIEF, &all.iter().map(String::as_str).collect::<Vec<_>>()).await?;
        let mut wrong = Vec::new();
        let each = doors.iter().flat_map(|door| door.waits_for().iter().map(|has| (*door, *has)));
        let each = each.flat_map(|(door, has)| {
            let by_a_code = EACH_BY_A_CODE.map(|meanwhile| (door, has, meanwhile, true));

            EACH.map(|meanwhile| (door, has, meanwhile, false))
                .into_iter()
                .chain(by_a_code)
        });
        let each = each.filter(|(door, has, meanwhile, _)| door.may_come(*has, *meanwhile));
        for (n, (door, has, meanwhile, by_a_code)) in each.enumerate() {
            // A change holds the accounts by their ids, the lowest first. So whoever it is about is the older one where the
            // sender's own is to change while the change waits for the other.
            let (adas, cys) = (format!("Ada-{n}"), format!("Cy-{n}"));
            let ada = if has == Has::Theirs || meanwhile == Meanwhile::TheOtherIsWritten {
                None
            } else {
                Some(with_a_role::<U>(&adas, CHIEF).await?)
            };
            let cy = with_a_role::<U>(&cys, HELPER).await?;
            let ada = match ada {
                Some(ada) => ada,
                None => with_a_role::<U>(&adas, CHIEF).await?,
            };
            let mut hers = Browser::new(app);
            site.step.state().marks = by_a_code;
            if by_a_code {
                marked(ada.id, "first").await?;
                site.step.clone().asks(&ada);
                hers.sign_in(&ada, false).await.assert_redirect_to(CODE);
                hers.type_code(RIGHT).await;
            } else {
                hers.sign_in(&ada, false).await;
            }
            hers.last().assert_redirect_to("/admin");
            let request = door
                .request(app, &mut hers, &cy)
                .await
                .header("accept", "application/json");
            site.step.state().knows_by_itself = meanwhile == Meanwhile::AWayTheStepKnows;
            let before = site.changed.so_far();
            site.post.taken();

            let comes = door.comes(has, meanwhile, site.edits_everybody);
            let account = |id: i64| db::table("accounts").filter(col("id").eq(id));
            let (row, whose) = match has {
                Has::TheSenders => (account(ada.id), ada.id),
                Has::Theirs => (account(cy.id), ada.id),
                Has::TheirsAndTheyGo => (account(cy.id), cy.id),
            };
            // What changes the sender's own row can't be done where another is held: whoever holds two is waited for twice.
            let beside = meanwhile.is_on_their_row() && has == Has::Theirs;
            let (has_it, had) = channel();
            let held = if beside { Meanwhile::Nothing } else { meanwhile };
            let holder = laravel::task::spawn(takes(site.step.clone(), row, (whose, cy.id), (door, held), has_it));
            had.await.expect("the row is held");
            let comes_beside = beside.then(|| laravel::task::spawn(comes_to_the_senders((whose, cy.id), door, meanwhile)));
            let began = Instant::now();
            let answer = hers.send(request).await;
            let (waited, status) = (began.elapsed(), answer.status().as_u16());
            let said = (
                answer.text(),
                answer.header("location").map(str::to_owned),
                ["errors", "admin.notice"].map(|key| answer.session(key).map(ToString::to_string)),
            );
            holder.await.expect("it ran to its end");
            let was_first = match comes_beside {
                Some(came) => came.await.expect("it ran to its end"),
                None => false,
            };

            // An account that something else deleted is gone, and not by this change.
            let went = (has, meanwhile) == (Has::TheirsAndTheyGo, Meanwhile::TheAccount);
            let is_made = !went && door.is_made(&site, (&ada, &cy), before).await?;
            let is_so = match comes {
                Comes::Made => is_made && status < 400,
                Comes::MadeFirst => is_made && status < 400 && was_first,
                Comes::Refused => !is_made && status == 403,
                Comes::Asked => !is_made && status == 401,
                Comes::Told => !is_made && status < 400,
                Comes::NotThere if door == Door::DeleteAUser => {
                    !is_made && format!("{said:?}").contains("No users were deleted")
                }
                Comes::NotThere => !is_made && status == 404,
            };
            if !is_so || waited.as_millis() < 200 {
                wrong.push(format!(
                    "{door:?}, {has:?}, {meanwhile:?}, by a code: {by_a_code}: made {is_made} (first: {was_first}), {status}, after {waited:?}, and not {comes:?}: {said:?}"
                ));
            }
            if let Some(right) = goes_from_the_role(door, meanwhile) {
                let registrar = laravel::resolve::<PermissionRegistrar>().await?;
                let role = registrar.find_role(CHIEF, "web", None).await?;
                registrar.role(&role).await?.give_permission_to(right).await?;
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?}");

        Ok(())
    })
    .await
}

/// Two tests for one kind of site: what a package calls, and the admin's own screens.
macro_rules! each_door_of {
    ($kind:ident, $user:ty, $edits_everybody:literal, $builder:expr) => {
        mod $kind {
            use super::*;

            async fn with(doors: &[Door], name: &str) -> laravel::Result<()> {
                if !on_a_server() {
                    return Ok(());
                }
                let app = $builder.with_auth(|auth, _| {
                    auth.session::<Users<$user>>();
                });
                let site = site::<$user>(app, name, $edits_everybody).await?;

                each_goes_by_what_is_so_then::<$user>(site, doors).await
            }

            #[laravel::test]
            async fn a_package_s_change_goes_by_what_is_so_after_its_wait() -> laravel::Result<()> {
                with(OF_PACKAGES, concat!("admin_waits_p_", stringify!($kind))).await
            }

            #[laravel::test]
            async fn a_change_of_the_admin_s_goes_by_what_is_so_after_its_wait() -> laravel::Result<()> {
                with(OF_THE_ADMIN, concat!("admin_waits_a_", stringify!($kind))).await
            }
        }
    };
}

each_door_of!(plain, Account, true, Application::configure());

each_door_of!(found_by_another_table, Teammate, false, Application::configure());

each_door_of!(where_spatie_reads_wildcards, Teammate, false, {
    Application::configure().with_config(|config, _| {
        config.section_mut::<PermissionConfig>().enable_wildcard_permission = true;
    })
});

each_door_of!(where_the_site_has_a_say_in_each_right, Teammate, false, {
    Application::configure().with_services(|app| {
        app.singleton(|app| async move {
            let config = app.config().section::<PermissionConfig>().clone();

            Ok(PermissionRegistrar::new(config)?.before(|_| async move { Ok(None) }))
        });
    })
});

/// Every transaction of the site's begins at `level`, on whichever server.
fn at_the_level(level: &'static str) -> ApplicationBuilder {
    Application::configure().with_config(move |config, _| {
        let set = if database().0 == "postgres" {
            "characteristics as transaction"
        } else {
            "transaction"
        };
        let name = config.database.default.clone();
        let own = config
            .database
            .connections
            .remove(&name)
            .expect("the site's connection");
        let words = db::AssertSqlSafe(format!("set session {set} isolation level {level}"));
        config.database.connections.insert(name, own.initialize(words));
    })
}

each_door_of!(at_read_committed, Teammate, false, at_the_level("read committed"));
each_door_of!(at_repeatable_read, Teammate, false, at_the_level("repeatable read"));
each_door_of!(at_serializable, Teammate, false, at_the_level("serializable"));

// ── What refers to them is added without a pause ────────────────────────────────────────────

/// What a site adds for people as they use it, such as an order or a visit, beside whatever the admin does: a transaction of
/// 0.2 seconds is begun for each of them every 25 milliseconds, so eight are open at any moment, and one has begun before
/// another ends. PostgreSQL has each of them keep the row of its person, and lets the next one pass whoever waits to have it.
struct Visits(JoinHandle<()>);

/// How the site keeps them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kept {
    /// By a foreign key: the database looks whether the person is there.
    Referring,
    /// Without one, so the package asks whether the person stays there until the row is kept.
    Asking,
}

impl Kept {
    async fn adds(self, person: Person) -> laravel::Result<()> {
        let id = person.id().parse::<i64>()?;

        db::transaction(async |_| {
            let table = match self {
                Self::Referring => "visits",
                Self::Asking if person.stays_there().await? => "notes",
                Self::Asking => return Ok(()),
            };
            db::table(table).insert(values! { account_id: id }).await?;
            laravel::task::sleep(200.milliseconds()).await;

            Ok(())
        })
        .await
    }
}

impl Visits {
    async fn of(people: [i64; 2], kept: Kept) -> laravel::Result<Self> {
        let mut persons = Vec::new();
        for id in people {
            persons.push(Person::of(&Account::find_or_fail(id).await?).await?);
        }
        let begins = laravel::task::spawn(async move {
            loop {
                for person in persons.clone() {
                    laravel::task::background(db::using_connection("visitors", async move {
                        match kept.adds(person).await {
                            // Somebody else has the account, or waits for it. A package comes back after a moment.
                            Err(error) if error.is::<Held>() => Ok(()),
                            added => added,
                        }
                    }))
                    .expect("it is begun");
                }
                laravel::task::sleep(25.milliseconds()).await;
            }
        });
        laravel::task::sleep(300.milliseconds()).await;

        Ok(Self(begins))
    }

    /// Once the last of them is through.
    async fn end(self) {
        self.0.abort();
        laravel::task::sleep(400.milliseconds()).await;
    }
}

/// Whether the server lets another row that refers to somebody pass a change that waits to have them. The other two have
/// each wait its turn.
fn lets_them_pass() -> bool {
    database().0 == "postgres"
}

/// A change that is held up by what is only added for somebody has five seconds. One that isn't is through long before.
const LONG_BEFORE: u128 = 2_500;

/// A site whose visits refer to its accounts, with the two roles.
async fn with_visits(name: &'static str) -> laravel::Result<Site> {
    let app = Application::configure()
        .with_auth(|auth, _| {
            auth.session::<Users<Account>>();
        })
        .with_config(move |config, _| {
            let mut visitors = ConnectionConfig::new(on_the_server(name));
            visitors.max_connections = 40;
            config.database.connections.insert("visitors".into(), visitors);
        });
    let site = site::<Account>(app, name, true).await?;
    site.app
        .scope(async || {
            db::default_connection()?
                .schema()
                .create("visits", |table| {
                    table.foreign_id("account_id").constrained().cascade_on_delete();
                })
                .await?;
            db::default_connection()?
                .schema()
                .create("notes", |table| {
                    table.big_integer("account_id");
                })
                .await?;
            role_with(HELPER, &[ACCESS_ADMIN]).await?;
            let all = held_by_role(ADMINISTRATOR).await?;

            role_with(CHIEF, &all.iter().map(String::as_str).collect::<Vec<_>>()).await
        })
        .await?;

    Ok(site)
}

/// Sends `request` while visits of `people` are added. It says how it was answered and after how many milliseconds.
async fn beside_visits(
    hers: &mut Browser<'_>,
    request: TestRequest,
    people: [i64; 2],
    kept: Kept,
) -> laravel::Result<(TestResponse, u128)> {
    let visits = Visits::of(people, kept).await?;
    let began = Instant::now();
    let answer = hers.cookies(request).await;
    let took = began.elapsed().as_millis();
    visits.end().await;

    Ok((answer, took))
}

#[laravel::test]
async fn what_is_added_for_somebody_holds_up_no_change_but_a_deletion_and_a_new_address() -> laravel::Result<()> {
    each_door_beside(Kept::Referring, "admin_waits_visits").await
}

/// A package that keeps its rows without a foreign key and asks whether the person stays there is in nobody's way either.
#[laravel::test]
async fn who_asks_whether_somebody_stays_there_holds_up_no_more_than_that() -> laravel::Result<()> {
    each_door_beside(Kept::Asking, "admin_waits_notes").await
}

async fn each_door_beside(kept: Kept, name: &'static str) -> laravel::Result<()> {
    if !on_a_server() {
        return Ok(());
    }
    let site = with_visits(name).await?;
    let app = &site.app;
    app.scope(async || {
        let mut wrong = Vec::new();
        // The package behind `BehindARow` asks for the row itself, and for all of it.
        let doors = OF_PACKAGES.iter().chain(OF_THE_ADMIN);
        for (n, door) in doors.filter(|door| **door != Door::BehindARow).enumerate() {
            let ada = with_a_role::<Account>(&format!("Ada-{n}"), CHIEF).await?;
            let cy = with_a_role::<Account>(&format!("Cy-{n}"), HELPER).await?;
            let mut hers = Browser::new(app);
            hers.sign_in(&ada, false).await.assert_redirect_to("/admin");
            let request = door.request(app, &mut hers, &cy).await;
            let before = site.changed.so_far();
            let (answer, took) = beside_visits(&mut hers, request, [ada.id, cy.id], kept).await?;
            let status = answer.status().as_u16();
            let is_made = door.is_made(&site, (&ada, &cy), before).await?;
            let waits = *door == Door::DeleteAUser && lets_them_pass();
            let is_so = if waits {
                let said = answer
                    .session("admin.notice")
                    .map(ToString::to_string)
                    .unwrap_or_default();

                !is_made && said.contains("No users were deleted. Something else is using their account or yours.")
            } else {
                is_made && took < LONG_BEFORE
            };
            if !is_so || status >= 400 {
                wrong.push(format!("{door:?}: made {is_made}, {status}, after {took} ms"));
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?}");

        Ok(())
    })
    .await
}

/// A session of theirs that adds such rows on purpose keeps them from being deleted. What the page says to do then is done
/// beside those rows, and ends that session.
#[laravel::test]
async fn whoever_can_t_be_deleted_beside_new_rows_is_signed_out_as_the_page_says() -> laravel::Result<()> {
    if !on_a_server() {
        return Ok(());
    }
    let site = with_visits("admin_waits_words").await?;
    let app = &site.app;
    app.scope(async || {
        let ada = with_a_role::<Account>("Ada", CHIEF).await?;
        let cy = with_a_role::<Account>("Cy", HELPER).await?;
        let (mut hers, mut theirs) = (Browser::new(app), Browser::new(app));
        hers.sign_in(&ada, false).await.assert_redirect_to("/admin");
        theirs.sign_in(&cy, true).await.assert_redirect_to("/admin");
        let of = [cy.id, cy.id];
        let edits = async |hers: &mut Browser<'_>, values: serde_json::Value| {
            hers.page(&format!("/admin/users/{}/edit", cy.id)).await;
            let sends = app.put(format!("/admin/users/{}/edit", cy.id)).json(json!({ "values": values }));

            beside_visits(hers, sends, of, Kept::Referring).await
        };
        let now = async || Account::find_or_fail(cy.id).await;

        let moves = json!({ "name": "Cyril", "email": "new@example.test", "role": HELPER });
        let (answer, _) = edits(&mut hers, moves).await?;
        if lets_them_pass() {
            let said = step::said(&answer);
            assert!(said.contains("Nothing was changed. Something else is using their account or yours"), "{said}");
            assert_eq!((now().await?.name, now().await?.email), (cy.name.clone(), cy.email.clone()));
            let rest = json!({ "name": "Cyril", "email": cy.email, "role": HELPER });
            let (answer, took) = edits(&mut hers, rest).await?;
            assert!(took < LONG_BEFORE, "{took} ms");
            answer.assert_redirect();
        } else {
            assert_eq!(now().await?.email, "new@example.test");
        }
        assert_eq!(now().await?.name, "Cyril");

        theirs.get("/admin").await.assert_ok();
        let email = now().await?.email;
        let ends = json!({
            "name": "Cyril", "email": email, "role": "_none", "password": json!("a password of the manager's").to_string()
        });
        let (answer, took) = edits(&mut hers, ends).await?;
        assert!(took < LONG_BEFORE, "{took} ms");
        assert_eq!(step::said(&answer), "");
        theirs.get("/admin").await.assert_redirect_to("/admin/login");

        // With nobody left who adds them, the rows end.
        let deletes = app
            .post("/admin/users/bulk")
            .json(json!({ "action": "delete", "ids": [cy.id.to_string()] }));
        hers.send(deletes).await.assert_redirect();
        assert!(Account::find(cy.id).await?.is_none());

        Ok(())
    })
    .await
}

/// A new password by their own hand, on Profile and by a link that was mailed to them.
#[laravel::test]
async fn a_new_password_is_set_while_rows_are_added_for_them() -> laravel::Result<()> {
    if !on_a_server() {
        return Ok(());
    }
    let site = with_visits("admin_waits_theirs").await?;
    let app = &site.app;
    app.scope(async || {
        let cy = with_a_role::<Account>("Cy", HELPER).await?;
        let (mut here, mut there) = (Browser::new(app), Browser::new(app));
        for browser in [&mut here, &mut there] {
            browser.sign_in(&cy, true).await.assert_redirect_to("/admin");
        }
        let values = json!({
            "name": "Cy", "email": cy.email,
            "current_password": json!(PASSWORD).to_string(), "password": json!("a password of their own").to_string()
        });
        let sends = app.put("/admin/profile").json(json!({ "values": values }));
        let (answer, took) = beside_visits(&mut here, sends, [cy.id, cy.id], Kept::Referring).await?;
        assert!(took < LONG_BEFORE, "{took} ms");
        assert_eq!(step::said(&answer), "");
        there.get("/admin").await.assert_redirect_to("/admin/login");

        let link = post::link_for(app, &site.post, &cy.email).await;
        let visits = Visits::of([cy.id, cy.id], Kept::Referring).await?;
        let began = Instant::now();
        let answer = post::set(app, &link.secret(), "a password by the link").await;
        let took = began.elapsed().as_millis();
        visits.end().await;
        assert!(took < LONG_BEFORE, "{took} ms");
        answer.assert_ok();
        let entered = app
            .post("/admin/login")
            .form([("email", cy.email.as_str()), ("password", "a password by the link")]);
        entered.await.assert_redirect_to("/admin");

        Ok(())
    })
    .await
}
