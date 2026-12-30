//! A form gets a lookup of somebody who may do something, in the place of the name it showed: who is offered, and that a form
//! opened before the change can still be saved.

mod common;

use std::sync::{Arc, Mutex};

use common::*;
use laravel::prelude::Request;
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use otwdesign_admin::capability::ADMINISTRATOR;
use otwdesign_admin::{
    Action, Column, Field, Invalid, ListQuery, Listing, RegistersAdmin, Resource, Values, fingerprint, who_can,
};
use spatie_permission::HasRoles;

const WATER: &str = "water_plants";

/// One plant, whose keeper is a name on its form, and then somebody to be chosen.
#[derive(Clone, Default)]
struct Plants(Arc<Mutex<Plant>>);

#[derive(Default)]
struct Plant {
    name: String,
    keeper: String,
    /// Whether the application was updated: the form has the lookup since.
    chooses: bool,
    /// Whether it says what the lookup stands in the place of.
    says_so: bool,
}

impl Resource for Plants {
    fn slug(&self) -> &str {
        "plants"
    }

    fn label(&self) -> &str {
        "Plants"
    }

    fn capability(&self, _: Action<'_>) -> &str {
        "list_users"
    }

    fn columns(&self) -> Vec<Column> {
        vec![Column::new("name", "Name")]
    }

    fn editable(&self) -> bool {
        true
    }

    async fn fields(&self, _: &Request, _: Option<&str>) -> laravel::Result<Vec<Field>> {
        let plant = self.0.lock().unwrap();
        let keeper = if plant.chooses {
            Field::lookup(
                "keeper_id",
                "Keeper",
                [(plant.keeper.clone(), format!("Person {}", plant.keeper))],
            )
        } else {
            Field::text("keeper", "Keeper").disabled()
        };

        Ok(vec![Field::text("name", "Name"), keeper])
    }

    async fn list(&self, _: &Request, _: &ListQuery) -> laravel::Result<Listing> {
        Ok(Listing::default())
    }

    async fn find(&self, _: &Request, _: &str) -> laravel::Result<Option<Values>> {
        let plant = self.0.lock().unwrap();

        Ok(Some(Values::from([
            ("name".to_owned(), plant.name.clone()),
            ("keeper".to_owned(), format!("Person {}", plant.keeper)),
            ("keeper_id".to_owned(), plant.keeper.clone()),
        ])))
    }

    async fn allows_choice(&self, _: &Request, _: Option<&str>, key: &str, _: &str) -> laravel::Result<bool> {
        Ok(key == "keeper_id")
    }

    fn shown_as(&self, key: &str) -> Option<&str> {
        (key == "keeper_id" && self.0.lock().unwrap().says_so).then_some("keeper")
    }

    async fn update(&self, _: &Request, _: &str, values: &Values) -> laravel::Result<Option<Result<(), Invalid>>> {
        let mut plant = self.0.lock().unwrap();
        plant.name = values["name"].clone();
        // A form that didn't have the box sends nothing for it, and then it is empty.
        if let Some(keeper) = values.get("keeper_id").filter(|keeper| !keeper.is_empty()) {
            plant.keeper = keeper.clone();
        }

        Ok(Some(Ok(())))
    }
}

const FORM: &str = "/admin/plants/1/edit";

async fn seen(app: &Application, session: &TestResponse) -> String {
    inertia(app, session, FORM).await["props"]["seen"]
        .as_str()
        .unwrap()
        .to_owned()
}

async fn save(app: &Application, session: &TestResponse, name: &str, keeper: Option<&str>, seen: &str) {
    let mut sent = vec![("values[name]", name), ("seen", seen)];
    sent.extend(keeper.map(|keeper| ("values[keeper_id]", keeper)));
    app.put(FORM)
        .with_cookies_from(session)
        .form(sent)
        .await
        .assert_redirect();
}

/// The form is open while the application is updated, and in the other order: a copy of the application that is still the old
/// one is sent a form of the new one.
#[laravel::test]
async fn a_form_that_showed_the_field_before_it_is_still_saved() -> laravel::Result<()> {
    let plants = Plants::default();
    plants.0.lock().unwrap().keeper = "3".to_owned();
    let registered = plants.clone();
    let app = bare()
        .with_services(move |app| {
            app.admin().resource(registered.clone());
        })
        .create();
    let becomes = |chooses, says_so| {
        let mut plant = plants.0.lock().unwrap();
        (plant.chooses, plant.says_so) = (chooses, says_so);
    };
    let is = |name: &str, keeper: &str| {
        let plant = plants.0.lock().unwrap();
        assert_eq!((&*plant.name, &*plant.keeper), (name, keeper));
    };
    app.scope(async || {
        account("Ada", true).await?;
        let session = enter(&app, "Ada").await;

        // Without a word of it, the form is one of another record.
        let old = seen(&app, &session).await;
        becomes(true, false);
        save(&app, &session, "Fern", None, &old).await;
        is("", "3");
        // With it, the same form is saved, and so is the new one by the old application.
        becomes(true, true);
        save(&app, &session, "Fern", None, &old).await;
        is("Fern", "3");
        let new = seen(&app, &session).await;
        becomes(false, false);
        save(&app, &session, "Ivy", Some("4"), &new).await;
        is("Ivy", "3");

        // What was chosen is kept, and a form that showed the one before is refused as ever.
        becomes(true, true);
        let new = seen(&app, &session).await;
        save(&app, &session, "Ivy", Some("4"), &new).await;
        is("Ivy", "4");
        save(&app, &session, "Moss", Some("3"), &new).await;
        is("Ivy", "4");
        // The resource's own look inside its change comes to the same.
        let its_own = Values::from([
            ("name".to_owned(), "Ivy".to_owned()),
            ("keeper".to_owned(), "Person 4".to_owned()),
        ]);
        assert_eq!(seen(&app, &session).await, fingerprint(&its_own));

        Ok(())
    })
    .await
}

fn with_plants_to_water() -> Application {
    bare()
        .with_services(|app| {
            app.admin().capability(WATER, "Water the plants");
        })
        .create()
}

#[laravel::test(app = with_plants_to_water)]
async fn those_who_hold_it_are_found(_: Application) -> laravel::Result<()> {
    let names = async |capability: &str| -> laravel::Result<Vec<String>> {
        let who = who_can::<Account>(capability).await?.order_by(Account::name.asc());

        Ok(who.get().await?.into_iter().map(|account| account.name).collect())
    };
    // Nothing is called that before the admin is installed, and nobody holds it.
    assert!(names(WATER).await?.is_empty());
    let ada = account("Ada", true).await?;
    assert_eq!(
        names(WATER).await?,
        ["Ada"],
        "the {ADMINISTRATOR} holds what is installed"
    );

    role_with("gardener", &[WATER, "access_admin"]).await?;
    role_with("guest", &["access_admin"]).await?;
    for (name, role) in [
        ("Bob", "gardener"),
        ("Cy", "guest"),
        ("Dan", "guest"),
        ("Eve", "gardener"),
    ] {
        account_as(name, role).await?;
    }
    named("Dan").await?.give_permission_to(WATER).await?;
    assert_eq!(names(WATER).await?, ["Ada", "Bob", "Dan", "Eve"]);
    // By two ways, once.
    named("Bob").await?.give_permission_to(WATER).await?;
    assert_eq!(names(WATER).await?, ["Ada", "Bob", "Dan", "Eve"]);
    named("Eve").await?.sync_roles(["guest"]).await?;
    assert_eq!(names(WATER).await?, ["Ada", "Bob", "Dan"]);
    // It goes on as a query.
    let (bob, eve) = (named("Bob").await?.id, named("Eve").await?.id);
    let is_one = async |id: i64| {
        who_can::<Account>(WATER)
            .await?
            .filter(Account::id.eq(id))
            .exists()
            .await
    };
    assert!(is_one(ada.id).await? && is_one(bob).await? && !is_one(eve).await?);
    assert_eq!(
        names("delete_users").await?,
        ["Ada"],
        "the {ADMINISTRATOR} holds what is installed"
    );

    Ok(())
}
