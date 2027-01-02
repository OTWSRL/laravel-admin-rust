//! A field for a colour: what a form, a settings screen and a box take for one, what each hands on, and what the page is told.
//! Everything is kept in memory: a colour is a text of seven plain characters to any column.

mod common;

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use common::*;
use laravel::prelude::Request;
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use otwdesign_admin::{
    Action, Boxes, Column, Extension, Field, Group, Invalid, ListQuery, Listing, Person, RegistersAdmin, Resource,
    SettingsScreen, Values, When,
};
use serde_json::{Value, json};

/// What one of them keeps.
#[derive(Clone, Default)]
struct Kept(Arc<Mutex<Values>>);

impl Kept {
    fn values(&self) -> MutexGuard<'_, Values> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn put(&self, key: &str, value: &str) {
        self.values().insert(key.to_owned(), value.to_owned());
    }

    fn get(&self, key: &str) -> Option<String> {
        self.values().get(key).cloned()
    }
}

/// Boats, of which there is one: its name and the colour of its hull.
struct Boats(Kept);

impl Resource for Boats {
    fn slug(&self) -> &str {
        "boats"
    }

    fn label(&self) -> &str {
        "Boats"
    }

    fn noun(&self) -> (&str, &str) {
        ("boat", "boats")
    }

    fn capability(&self, _: Action<'_>) -> &str {
        "run_the_harbour"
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

    /// The form that adds one stands beside the list.
    fn adds_beside_list(&self) -> bool {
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
            Field::text("name", "Name"),
            Field::color("hull", "Hull").initial("#2271b1"),
        ])
    }

    async fn find(&self, _: &Request, id: &str) -> laravel::Result<Option<Values>> {
        Ok((id == "1").then(|| self.0.values().clone()))
    }

    async fn create(&self, request: &Request, values: &Values) -> laravel::Result<Result<String, Invalid>> {
        *self.0.values() = values.clone();
        Boxes::of(request).save("1").await?;

        Ok(Ok("1".to_owned()))
    }

    async fn update(
        &self,
        request: &Request,
        id: &str,
        values: &Values,
    ) -> laravel::Result<Option<Result<(), Invalid>>> {
        *self.0.values() = values.clone();
        Boxes::of(request).save(id).await?;

        Ok(Some(Ok(())))
    }
}

/// The colours the harbour is painted in.
struct Paint(Kept);

impl SettingsScreen for Paint {
    fn slug(&self) -> &str {
        "paint"
    }

    fn label(&self) -> &str {
        "Paint"
    }

    fn capability(&self) -> &str {
        "run_the_harbour"
    }

    async fn groups(&self, _: &Request) -> laravel::Result<Vec<Group>> {
        Ok(vec![
            Group::new("The wall")
                .field(Field::color("wall", "Wall").required())
                .field(Field::checkbox("has_rail", "There is a rail"))
                .field_when(Field::color("rail", "Rail").required(), When::is("has_rail", "1"))
                .field(Field::color("gate", "Gate").disabled()),
        ])
    }

    async fn load(&self) -> laravel::Result<Values> {
        Ok(self.0.values().clone())
    }

    async fn save(&self, values: Values, _: &Person) -> laravel::Result<Result<(), Invalid>> {
        *self.0.values() = values;

        Ok(Ok(()))
    }
}

/// The flag of a boat, which another package has on its form.
struct Flag(Kept);

impl Extension for Flag {
    fn id(&self) -> &str {
        "flag"
    }

    fn title(&self) -> Option<&str> {
        Some("Flag")
    }

    async fn fields(&self, _: &Request, _: Option<&str>) -> laravel::Result<Vec<Field>> {
        Ok(vec![Field::color("ground", "Ground")])
    }

    async fn load(&self, _: &str) -> laravel::Result<Values> {
        Ok(self.0.values().clone())
    }

    async fn save(&self, _: &str, values: &Values, _: &Person) -> laravel::Result<Result<(), Invalid>> {
        *self.0.values() = values.clone();

        Ok(Ok(()))
    }
}

/// What the boats, the paint and the flag keep.
#[derive(Clone, Default)]
struct Harbour {
    boat: Kept,
    paint: Kept,
    flag: Kept,
}

impl Harbour {
    fn site(&self) -> Application {
        let kept = self.clone();

        bare()
            .with_services(move |app| {
                let admin = app.admin();
                admin.capability("run_the_harbour", "Run the harbour");
                admin.resource(Boats(kept.boat.clone()));
                admin.extend("boats", Flag(kept.flag.clone()));
                admin.settings(Paint(kept.paint.clone()));
            })
            .create()
    }
}

/// Somebody who may run the harbour and nothing else, signed in.
async fn master(app: &Application) -> laravel::Result<TestResponse> {
    role_with("master", &["access_admin", "run_the_harbour"]).await?;
    account_as("Mia", "master").await?;

    Ok(enter(app, "Mia").await)
}

/// What somebody might type for a colour, a browser or a style sheet might know, and that isn't `#` and six digits.
const NONE: [&str; 20] = [
    "red",
    "#fff",
    "#1d4ed8ff",
    "1d4ed8",
    "#1d4ed",
    "#1d4ed8f",
    "#12345g",
    "##12345",
    "#1 4ed8",
    "# 1d4ed8",
    "#+1d4ed",
    "rgb(29, 78, 216)",
    "var(--accent)",
    "#1d4ed8;}body{display:none",
    "#1d4ed8/**/",
    "#1d4ed8\n#000000",
    "#１２３４５６",
    "＃1d4ed8",
    "#1d4éd8",
    "\\231d4ed8",
];

/// What is typed, and the one way it is handed on.
const SOME: [(&str, &str); 5] = [
    ("#1d4ed8", "#1d4ed8"),
    ("#1D4ED8", "#1d4ed8"),
    (" #1d4Ed8 ", "#1d4ed8"),
    ("#000000", "#000000"),
    ("#FFFFFF", "#ffffff"),
];

fn said(label: &str) -> String {
    format!("Enter a color for {label}, such as #2271b1.")
}

#[laravel::test]
async fn a_form_takes_a_number_sign_and_six_digits_in_one_spelling_and_nothing_else() -> laravel::Result<()> {
    let harbour = Harbour::default();
    let app = harbour.site();
    app.scope(async || {
        let session = master(&app).await?;
        let add = async |hull: &str| {
            app.post("/admin/boats")
                .with_cookies_from(&session)
                .header("accept", "application/json")
                .json(json!({ "values": { "name": "Nell", "hull": hull } }))
                .await
        };

        for typed in NONE {
            let refused = add(typed).await;
            refused.assert_status(422);
            assert_eq!(refused.json()["errors"], json!({ "hull": [said("Hull")] }), "{typed:?}");
            assert_eq!(harbour.boat.get("hull"), None, "{typed:?} was handed on");
        }
        for (typed, one) in SOME {
            add(typed).await.assert_status(201);
            assert_eq!(harbour.boat.get("hull").as_deref(), Some(one), "{typed:?}");
        }
        // It doesn't have to have one.
        add("").await.assert_status(201);
        assert_eq!(harbour.boat.get("hull").as_deref(), Some(""));

        // The form beside the list is told what it is and what it starts with.
        let beside = inertia(&app, &session, "/admin/boats").await["props"]["adding"].clone();
        assert_eq!(beside["fields"][1]["type"], "color");
        assert_eq!(beside["fields"][1].get("options"), None);
        assert_eq!(beside["values"]["hull"], "#2271b1");

        Ok(())
    })
    .await
}

/// On an edit form most values that nobody changed are taken as they are, whatever they are. A colour goes into a style sheet,
/// so what is handed on is one, or nothing is.
#[laravel::test]
async fn what_was_stored_before_is_held_to_the_same() -> laravel::Result<()> {
    let harbour = Harbour::default();
    let app = harbour.site();
    app.scope(async || {
        let session = master(&app).await?;
        let form = "/admin/boats/1/edit";
        let save = async |hull: &str| {
            let shown = inertia(&app, &session, form).await["props"].clone();
            assert_eq!(shown["values"]["hull"].as_str(), harbour.boat.get("hull").as_deref());
            app.put(form)
                .with_cookies_from(&session)
                .header("referer", format!("http://localhost{form}"))
                .form([
                    ("seen", shown["seen"].as_str().unwrap_or_default()),
                    ("values[name]", "Nell"),
                    ("values[hull]", hull),
                ])
                .await
                .assert_redirect_to(form);

            inertia(&app, &session, form).await["props"]["errors"].clone()
        };

        harbour.boat.put("hull", "red;}");
        assert_eq!(save("red;}").await, json!({ "hull": said("Hull") }));
        assert_eq!(harbour.boat.get("name"), None, "it was saved");
        assert_eq!(save("#AABBCC").await, json!({}));
        assert_eq!(harbour.boat.get("hull").as_deref(), Some("#aabbcc"));
        // In the spelling something else stored it in it is still one.
        harbour.boat.put("hull", "#AABBCC");
        assert_eq!(save("#AABBCC").await, json!({}));
        assert_eq!(harbour.boat.get("hull").as_deref(), Some("#aabbcc"));
        assert_eq!(save("").await, json!({}));
        assert_eq!(harbour.boat.get("hull").as_deref(), Some(""));

        Ok(())
    })
    .await
}

#[laravel::test]
async fn a_settings_screen_hands_on_a_colour_or_says_at_the_field_what_is_wrong() -> laravel::Result<()> {
    let harbour = Harbour::default();
    let app = harbour.site();
    app.scope(async || {
        let session = master(&app).await?;
        let screen = "/admin/settings/paint";
        let save = async |values: Value| {
            let shown = inertia(&app, &session, screen).await["props"]["options"].clone();
            assert_eq!(shown["groups"][0]["fields"][0]["field"]["type"], "color");
            let answer = app
                .put(screen)
                .with_cookies_from(&session)
                .header("referer", format!("http://localhost{screen}"))
                .json(json!({ "seen": shown["seen"], "values": values }))
                .await;

            inertia(&app, &answer, screen).await["props"]["errors"].clone()
        };

        for typed in NONE {
            let wrong = save(json!({ "wall": typed })).await;
            assert_eq!(wrong, json!({ "wall": said("Wall") }), "{typed:?}");
        }
        assert_eq!(
            save(json!({ "wall": "" })).await,
            json!({ "wall": "Wall is required." })
        );
        assert!(harbour.paint.values().is_empty(), "it was stored");
        // One that doesn't show is not judged, and a disabled one isn't read.
        let typed = json!({ "wall": "#1D4ED8", "rail": "red", "gate": "#111111" });
        assert_eq!(save(typed).await, json!({}));
        assert_eq!(harbour.paint.get("wall").as_deref(), Some("#1d4ed8"));
        assert_eq!(harbour.paint.get("rail").as_deref(), Some(""));
        assert_eq!(harbour.paint.get("gate").as_deref(), Some(""));
        // What is there is held to it too, when the screen is saved.
        harbour.paint.put("wall", "red");
        assert_eq!(save(json!({ "wall": "red" })).await, json!({ "wall": said("Wall") }));
        let typed = json!({ "wall": "#1d4ed8", "has_rail": "1", "rail": "red" });
        assert_eq!(save(typed).await, json!({ "rail": said("Rail") }));

        Ok(())
    })
    .await
}

#[laravel::test]
async fn a_box_on_another_packages_form_hands_on_a_colour() -> laravel::Result<()> {
    let harbour = Harbour::default();
    let app = harbour.site();
    app.scope(async || {
        let session = master(&app).await?;
        let add = async |ground: &str| {
            let typed = json!({ "ground": ground }).to_string();
            app.post("/admin/boats")
                .with_cookies_from(&session)
                .header("accept", "application/json")
                .form([("values[name]", "Nell"), ("values[box-flag]", typed.as_str())])
                .await
        };

        for typed in NONE {
            let refused = add(typed).await;
            refused.assert_status(422);
            assert!(
                refused.text().contains(&said("Ground")),
                "{typed:?}: {}",
                refused.text()
            );
            assert_eq!(harbour.flag.get("ground"), None, "{typed:?} was handed on");
        }
        for (typed, one) in SOME {
            add(typed).await.assert_status(201);
            assert_eq!(harbour.flag.get("ground").as_deref(), Some(one), "{typed:?}");
        }

        Ok(())
    })
    .await
}
