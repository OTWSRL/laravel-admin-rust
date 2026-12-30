//! A field for a whole number: what a form and a settings screen take for one, what is stored, and what the page is told.
//! The halls keep it in an `integer` column.

mod common;

use std::sync::{Arc, Mutex, PoisonError};

use common::*;
use laravel::db;
use laravel::prelude::Request;
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use otwdesign_admin::{
    Action, Boxes, Column, Extension, Field, Group, Invalid, ListQuery, Listing, Person, RegistersAdmin, Resource,
    SettingsScreen, Values,
};
use serde_json::{Value, json};

struct Halls;

/// The values of a hall as its row holds them.
fn kept(values: &Values) -> laravel::Result<(String, Option<i32>)> {
    let room = match values["room"].as_str() {
        "" => None,
        // Judged by the admin, it is a number that the column holds.
        room => Some(room.parse()?),
    };

    Ok((values["name"].clone(), room))
}

impl Resource for Halls {
    fn slug(&self) -> &str {
        "halls"
    }

    fn label(&self) -> &str {
        "Halls"
    }

    fn noun(&self) -> (&str, &str) {
        ("hall", "halls")
    }

    fn capability(&self, _: Action<'_>) -> &str {
        "rent_halls"
    }

    fn columns(&self) -> Vec<Column> {
        vec![Column::new("name", "Name")]
    }

    fn creatable(&self) -> bool {
        true
    }

    fn editable(&self) -> bool {
        true
    }

    fn extendable(&self) -> bool {
        true
    }

    async fn list(&self, _: &Request, _: &ListQuery) -> laravel::Result<Listing> {
        Ok(Listing::default())
    }

    async fn fields(&self, _: &Request, _: Option<&str>) -> laravel::Result<Vec<Field>> {
        Ok(vec![
            Field::text("name", "Name").required(),
            Field::number("room", "How many may come"),
        ])
    }

    async fn find(&self, _: &Request, id: &str) -> laravel::Result<Option<Values>> {
        let id = id.parse::<i64>()?;
        let hall = || db::table("halls").filter(db::col("id").eq(id));
        let Some(name) = hall().value::<String>("name").await? else {
            return Ok(None);
        };
        let room: Option<i64> = hall().value::<Option<i64>>("room").await?.flatten();

        Ok(Some(Values::from([
            ("name".to_owned(), name),
            ("room".to_owned(), room.map(|room| room.to_string()).unwrap_or_default()),
        ])))
    }

    async fn create(&self, request: &Request, values: &Values) -> laravel::Result<Result<String, Invalid>> {
        let (name, room) = kept(values)?;
        let id = db::table("halls")
            .insert_get_id(db::values! { name: name, room: room }, "id")
            .await?;
        Boxes::of(request).save(id).await?;

        Ok(Ok(id.to_string()))
    }

    async fn update(
        &self,
        request: &Request,
        id: &str,
        values: &Values,
    ) -> laravel::Result<Option<Result<(), Invalid>>> {
        let (name, room) = kept(values)?;
        db::table("halls")
            .filter(db::col("id").eq(id.parse::<i64>()?))
            .update(db::values! { name: name, room: room })
            .await?;
        Boxes::of(request).save(id).await?;

        Ok(Some(Ok(())))
    }
}

/// A box of one number that another package has on the form of a hall, kept in memory.
#[derive(Clone, Default)]
struct Parking(Arc<Mutex<Values>>);

impl Extension for Parking {
    fn id(&self) -> &str {
        "parking"
    }

    fn title(&self) -> Option<&str> {
        Some("Parking")
    }

    async fn fields(&self, _: &Request, _: Option<&str>) -> laravel::Result<Vec<Field>> {
        Ok(vec![Field::number("cars", "Places for cars").between(-5, 50)])
    }

    async fn load(&self, _: &str) -> laravel::Result<Values> {
        Ok(self.0.lock().unwrap_or_else(PoisonError::into_inner).clone())
    }

    async fn save(&self, _: &str, values: &Values, _: &Person) -> laravel::Result<Result<(), Invalid>> {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = values.clone();

        Ok(Ok(()))
    }
}

/// A settings screen of one number, kept in memory.
#[derive(Clone, Default)]
struct Opening(Arc<Mutex<Values>>);

impl SettingsScreen for Opening {
    fn slug(&self) -> &str {
        "opening"
    }

    fn label(&self) -> &str {
        "Opening"
    }

    fn capability(&self) -> &str {
        "rent_halls"
    }

    async fn groups(&self, _: &Request) -> laravel::Result<Vec<Group>> {
        let days = Field::number("days", "How many days").between(1, 365).required();

        Ok(vec![Group::new("Before").field(days.initial("3"))])
    }

    async fn load(&self) -> laravel::Result<Values> {
        Ok(self.0.lock().unwrap_or_else(PoisonError::into_inner).clone())
    }

    async fn save(&self, values: Values, _: &Person) -> laravel::Result<Result<(), Invalid>> {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = values;

        Ok(Ok(()))
    }
}

fn site() -> Application {
    with_opening(Opening::default())
}

fn with_opening(opening: Opening) -> Application {
    bare()
        .with_services(move |app| {
            app.admin().capability("rent_halls", "Rent out halls");
            app.admin().resource(Halls);
            app.admin().settings(opening.clone());
        })
        .create()
}

/// Somebody who may rent out halls and nothing else, signed in.
async fn renter(app: &Application) -> laravel::Result<TestResponse> {
    role_with("renter", &["access_admin", "rent_halls"]).await?;
    account_as("Ren", "renter").await?;

    Ok(enter(app, "Ren").await)
}

/// What the page says is wrong after a save, by field, or null.
async fn wrong(app: &Application, session: &TestResponse, path: &str) -> Value {
    inertia(app, session, path).await["props"]["errors"].clone()
}

async fn rooms() -> laravel::Result<Vec<Option<i64>>> {
    db::table("halls").order_by("id").pluck("room").await
}

#[laravel::test(app = site)]
async fn a_form_stores_a_number_as_it_was_judged_and_says_beside_the_field_what_is_wrong(
    app: Application,
) -> laravel::Result<()> {
    let session = renter(&app).await?;
    let add = async |room: &str| {
        app.post("/admin/halls")
            .with_cookies_from(&session)
            .header("referer", "http://localhost/admin/halls/new")
            .form([("values[name]", "The barn"), ("values[room]", room)])
            .await
    };

    // The ends of what the field takes are what the column holds, on every database.
    for (typed, stored) in [
        ("2147483647", Some(2_147_483_647)),
        ("0", Some(0)),
        (" 040 ", Some(40)),
        ("", None),
    ] {
        add(typed).await.assert_redirect();
        assert_eq!(rooms().await?.last(), Some(&stored), "{typed:?}");
    }
    let count = rooms().await?.len();
    for (typed, said) in [
        (
            "1,000",
            "Enter a whole number for How many may come, in the digits 0 to 9.",
        ),
        ("-1", "How many may come can't be less than 0."),
        ("2147483648", "How many may come can't be more than 2147483647."),
    ] {
        add(typed).await.assert_redirect();
        assert_eq!(
            wrong(&app, &session, "/admin/halls/new").await,
            json!({ "room": said }),
            "{typed:?}"
        );
        assert_eq!(rooms().await?.len(), count, "{typed:?} was stored");
    }

    Ok(())
}

#[laravel::test(app = site)]
async fn a_number_the_row_holds_already_is_kept_and_another_is_judged(app: Application) -> laravel::Result<()> {
    let session = renter(&app).await?;
    let id = db::table("halls")
        .insert_get_id(db::values! { name: "The cellar", room: -7 }, "id")
        .await?;
    let form = format!("/admin/halls/{id}/edit");
    let save = async |name: &str, room: &str| -> laravel::Result<Value> {
        let shown = inertia(&app, &session, &form).await;
        let seen = shown["props"]["seen"].as_str().unwrap_or_default().to_owned();
        let sent = [("seen", seen.as_str()), ("values[name]", name), ("values[room]", room)];
        app.put(&form)
            .with_cookies_from(&session)
            .header("referer", format!("http://localhost{form}"))
            .form(sent)
            .await
            .assert_redirect_to(&form);

        Ok(wrong(&app, &session, &form).await)
    };

    // The name is what was changed.
    assert_eq!(save("The vault", "-7").await?, json!({}));
    assert_eq!(rooms().await?, [Some(-7)]);
    assert_eq!(
        save("The vault", "-6").await?,
        json!({ "room": "How many may come can't be less than 0." })
    );
    assert_eq!(rooms().await?, [Some(-7)]);
    assert_eq!(save("The vault", "").await?, json!({}));
    assert_eq!(rooms().await?, [None]);

    Ok(())
}

#[laravel::test(app = site)]
async fn the_page_is_told_the_range_and_a_script_hears_what_is_wrong(app: Application) -> laravel::Result<()> {
    let session = renter(&app).await?;
    let props = inertia(&app, &session, "/admin/halls/new").await["props"].clone();
    assert_eq!(props["fields"][1]["type"], "number");
    assert_eq!(
        props["fields"][1]["options"],
        json!({ "smallest": 0, "largest": 2_147_483_647 })
    );
    assert_eq!(props["values"]["room"], "");

    let add = async |values: Value| {
        app.post("/admin/halls")
            .with_cookies_from(&session)
            .header("accept", "application/json")
            .json(json!({ "values": values }))
            .await
    };
    let refused = add(json!({ "name": "The loft", "room": "1e3" })).await;
    refused.assert_status(422);
    assert_eq!(
        refused.json()["errors"],
        json!({ "room": ["Enter a whole number for How many may come, in the digits 0 to 9."] })
    );
    add(json!({ "name": "The loft", "room": "12" }))
        .await
        .assert_status(201);
    // A form sends texts, and so does a script: a number of JSON's own is no form.
    let unread = add(json!({ "name": "The loft", "room": 12 })).await;
    unread.assert_status(422);
    assert_eq!(
        unread.json()["errors"]["_form"][0],
        "That form can't be read. Reload the page and try again."
    );
    assert_eq!(rooms().await?, [Some(12)]);

    Ok(())
}

#[laravel::test]
async fn a_settings_screen_holds_a_number_to_its_range() -> laravel::Result<()> {
    let opening = Opening::default();
    let app = with_opening(opening.clone());
    app.scope(async || {
        let session = renter(&app).await?;
        let screen = "/admin/settings/opening";
        let save = async |days: &str| {
            let shown = inertia(&app, &session, screen).await["props"]["options"].clone();
            assert_eq!(shown["groups"][0]["fields"][0]["field"]["type"], "number");
            let seen = shown["seen"]
                .as_str()
                .expect("the screen says what it holds")
                .to_owned();
            let answer = app
                .put(screen)
                .with_cookies_from(&session)
                .form([("seen", seen.as_str()), ("values[days]", days)])
                .await;

            answer.session("errors").map(ToString::to_string).unwrap_or_default()
        };

        let said = save("366").await;
        assert!(said.contains("How many days can't be more than 365."), "{said:?}");
        assert!(opening.0.lock().unwrap().is_empty(), "it was stored");
        assert_eq!(save("030").await, "");
        assert_eq!(opening.0.lock().unwrap()["days"], "30");

        Ok(())
    })
    .await
}

#[laravel::test]
async fn a_box_on_another_packages_form_holds_a_number_to_its_range() -> laravel::Result<()> {
    let parking = Parking::default();
    let added = parking.clone();
    let app = bare()
        .with_services(move |app| {
            app.admin().capability("rent_halls", "Rent out halls");
            app.admin().resource(Halls);
            app.admin().extend("halls", added.clone());
        })
        .create();
    app.scope(async || {
        let session = renter(&app).await?;
        let add = async |cars: &str| {
            let typed = json!({ "cars": cars }).to_string();
            app.post("/admin/halls")
                .with_cookies_from(&session)
                .header("accept", "application/json")
                .form([("values[name]", "The shed"), ("values[box-parking]", typed.as_str())])
                .await
        };

        for (typed, said) in [
            ("1.5", "Enter a whole number for Places for cars, in the digits 0 to 9."),
            ("-6", "Places for cars can't be less than -5."),
        ] {
            let refused = add(typed).await;
            refused.assert_status(422);
            assert!(refused.text().contains(said), "{}", refused.text());
            assert!(rooms().await?.is_empty(), "the hall was stored");
        }
        add("-04").await.assert_status(201);
        assert_eq!(parking.0.lock().unwrap()["cars"], "-4");

        Ok(())
    })
    .await
}
