//! The tools for a package's own tests, used as the author of a package uses them: this file has a package of its own, a
//! hall with its rooms, and shares nothing with the other test files.

use std::collections::BTreeMap;
use std::panic::AssertUnwindSafe;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use futures_util::FutureExt as _;
use futures_util::future::join;
use laravel::http::UploadedFile;
use laravel::http::client::Attachment;
use laravel::testing::prelude::*;
use otwdesign_admin::testing::{Browser, PASSWORD, Queries, User, site, user, user_in};
use otwdesign_admin::{
    About, Act, Action, Answer, Asks, Attachment as Photo, Boxes, BulkAction, Button, Card, Column, DashboardBox,
    Extension, Field, Group, Invalid, ListQuery, Listing, Notice, Person, Press, RegistersAdmin, Resource, Row,
    Section, SettingsScreen, Uploads, Values, searched,
};

/// What the package keeps, in memory.
#[derive(Default)]
struct Kept {
    rooms: Vec<Values>,
    plans: Vec<String>,
    settings: Values,
    /// The buttons that were pressed, each with what it brought.
    pressed: Vec<String>,
    /// What stands in the box "Parking" of each room, by the room's id, and how often it was stored.
    parking: BTreeMap<String, Values>,
    times_parking_was_stored: u32,
    /// What stands in the box "Sign at the door" of each room, by the room's id.
    signs: BTreeMap<String, Values>,
    /// The site that the photos are shown from, when it is another one.
    photos_are_at: Option<&'static str>,
    /// The porter who has left. Nobody can choose them any more.
    left: Option<&'static str>,
}

#[derive(Clone, Default)]
struct House(Arc<Mutex<Kept>>);

impl House {
    fn kept(&self) -> MutexGuard<'_, Kept> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn note(&self, pressed: String) {
        self.kept().pressed.push(pressed);
    }
}

/// The rooms: a list with a form, a bulk action and a card. Other packages may have a box on the form.
struct Rooms(House);

impl Resource for Rooms {
    fn slug(&self) -> &str {
        "rooms"
    }

    fn label(&self) -> &str {
        "Rooms"
    }

    fn noun(&self) -> (&str, &str) {
        ("room", "rooms")
    }

    fn capability(&self, action: Action<'_>) -> &str {
        match action {
            Action::List => "see_rooms",
            _ => "keep_rooms",
        }
    }

    fn columns(&self) -> Vec<Column> {
        vec![Column::new("name", "Name"), Column::new("key", "Key")]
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

    fn asks(&self) -> Asks {
        Asks::EachTime
    }

    fn bulk_actions(&self) -> Vec<BulkAction> {
        vec![BulkAction::new("close", "Close")]
    }

    async fn fields(&self, _: &Request, _: Option<&str>) -> laravel::Result<Vec<Field>> {
        Ok(vec![
            Field::text("name", "Name").required(),
            Field::select("floor", "Floor", [("0", "Ground"), ("1", "First")]).initial("1"),
            Field::password("key", "Key"),
        ])
    }

    async fn list(&self, _: &Request, _: &ListQuery) -> laravel::Result<Listing> {
        let rows: Vec<Row> = self
            .0
            .kept()
            .rooms
            .iter()
            .enumerate()
            .map(|(id, room)| {
                Row::new(id + 1)
                    .cell("name", room["name"].clone())
                    .cell("key", if room["key"].is_empty() { "" } else { "Has one" })
            })
            .collect();

        Ok(Listing {
            total: rows.len() as u64,
            rows,
        })
    }

    async fn find(&self, _: &Request, id: &str) -> laravel::Result<Option<Values>> {
        let id: usize = id.parse().unwrap_or_default();
        let mut found = self.0.kept().rooms.get(id.wrapping_sub(1)).cloned();
        if let Some(found) = &mut found {
            found.remove("key");
        }

        Ok(found)
    }

    // Nothing takes back what is kept in memory. So the boxes are stored first here, and one that is refused leaves the room as
    // it was. In a database they come last, inside the transaction.
    async fn create(&self, request: &Request, values: &Values) -> laravel::Result<Result<String, Invalid>> {
        if values["name"] == "The moon" {
            return Ok(Err(Invalid::form("There is no way there.")));
        }
        let next = self.0.kept().rooms.len() + 1;
        Boxes::of(request).save(next).await?;
        let mut kept = self.0.kept();
        kept.rooms.push(values.clone());

        Ok(Ok(kept.rooms.len().to_string()))
    }

    async fn update(
        &self,
        request: &Request,
        id: &str,
        values: &Values,
    ) -> laravel::Result<Option<Result<(), Invalid>>> {
        Boxes::of(request).save(id).await?;
        let id: usize = id.parse()?;
        self.0.kept().rooms[id - 1] = values.clone();

        Ok(Some(Ok(())))
    }

    async fn bulk(&self, _: &Request, _: &str, ids: &[String]) -> laravel::Result<Notice> {
        Ok(Notice::success(format!("Closed: {}.", ids.join(" and "))))
    }

    async fn card(&self, _: &Request, id: Option<&str>) -> laravel::Result<Option<Card>> {
        let cleaned = |floor: &str| Button::new("clean", "Clean").with("floor", floor);

        Ok(id.is_none().then(|| {
            Card::new()
                .text("Who cleans, and when.")
                .row("Ground floor", "Monday", Some(cleaned("0")))
                .row("First floor", "Friday", Some(cleaned("1")))
                .field(Field::text("by", "By").initial("Ada"))
                .field(Field::password("code", "Code"))
                .buttons([Button::new("ring", "Ring").primary()])
        }))
    }

    fn press_asks(&self, action: &str) -> Asks {
        if action == "ring" { Asks::EachTime } else { Asks::Never }
    }

    async fn press(&self, _: &Request, press: &Press) -> laravel::Result<Answer> {
        let (floor, by, code) = (press.value("floor"), press.value("by"), press.value("code"));
        if by == "Nobody" {
            return Ok(Answer::refused(Invalid::field("by", "Somebody has to.")));
        }
        self.0.note(format!("{}: {floor}, {by}, {code}", press.action()));

        Ok(Answer::done("The house is told."))
    }
}

/// The places for cars in front of a room: a box that another package has on the form of the rooms.
struct Parking(House);

impl Extension for Parking {
    fn id(&self) -> &str {
        "parking"
    }

    fn title(&self) -> Option<&str> {
        Some("Parking")
    }

    fn capability(&self) -> Option<&str> {
        Some("let_park")
    }

    async fn fields(&self, _: &Request, _: Option<&str>) -> laravel::Result<Vec<Field>> {
        Ok(vec![
            Field::number("places", "Places").between(0, 50).initial("2"),
            Field::text("note", "Note"),
        ])
    }

    async fn load(&self, id: &str) -> laravel::Result<Values> {
        Ok(self.0.kept().parking.get(id).cloned().unwrap_or_default())
    }

    async fn save(&self, id: &str, values: &Values, _: &Person) -> laravel::Result<Result<(), Invalid>> {
        if values["places"] == "13" {
            return Ok(Err(Invalid::field("places", "Nobody parks there.")));
        }
        if values["note"] == "Closed" {
            return Ok(Err(Invalid::form("The gate is locked.")));
        }
        let mut kept = self.0.kept();
        kept.parking.insert(id.to_owned(), values.clone());
        kept.times_parking_was_stored += 1;

        Ok(Ok(()))
    }
}

/// The sign at the door of a room: a box with some words and a photo.
struct Sign(House);

impl Extension for Sign {
    fn id(&self) -> &str {
        "sign"
    }

    fn title(&self) -> Option<&str> {
        Some("Sign at the door")
    }

    async fn fields(&self, _: &Request, _: Option<&str>) -> laravel::Result<Vec<Field>> {
        Ok(vec![
            Field::text("words", "Words"),
            Field::attachment("photo", "Photo").pictures(),
        ])
    }

    async fn load(&self, id: &str) -> laravel::Result<Values> {
        Ok(self.0.kept().signs.get(id).cloned().unwrap_or_default())
    }

    async fn save(&self, id: &str, values: &Values, _: &Person) -> laravel::Result<Result<(), Invalid>> {
        if values["photo"] == "3" {
            return Ok(Err(Invalid::field("photo", "The hall has no door.")));
        }
        self.0.kept().signs.insert(id.to_owned(), values.clone());

        Ok(Ok(()))
    }
}

/// The library: photos of the house, and one file that isn't a picture.
struct Photos(House);

impl Resource for Photos {
    fn slug(&self) -> &str {
        "photos"
    }

    fn label(&self) -> &str {
        "Photos"
    }

    fn capability(&self, _: Action<'_>) -> &str {
        "see_photos"
    }

    fn columns(&self) -> Vec<Column> {
        vec![Column::new("name", "Name")]
    }

    fn grid(&self) -> bool {
        true
    }

    async fn picture_sources(&self, _: &Request) -> laravel::Result<Vec<String>> {
        Ok(self.0.kept().photos_are_at.map(str::to_owned).into_iter().collect())
    }

    async fn attachment(&self, _: &Request, id: &str) -> laravel::Result<Option<Photo>> {
        Ok(match id {
            "1" => Some(Photo::new("/photos/1", "door.png", "image/png").picture(640, 480)),
            "2" => Some(Photo::new("/photos/2", "rules.pdf", "application/pdf")),
            "3" => Some(Photo::new("/photos/3", "hall.png", "image/png").picture(640, 480)),
            _ => None,
        })
    }

    async fn list(&self, _: &Request, _: &ListQuery) -> laravel::Result<Listing> {
        Ok(Listing::default())
    }
}

/// Plans of the house, which are uploaded.
struct Plans(House);

impl Resource for Plans {
    fn slug(&self) -> &str {
        "plans"
    }

    fn label(&self) -> &str {
        "Plans"
    }

    fn capability(&self, _: Action<'_>) -> &str {
        "keep_rooms"
    }

    fn columns(&self) -> Vec<Column> {
        vec![Column::new("name", "Name")]
    }

    fn uploads(&self) -> Option<Uploads> {
        Some(Uploads::new(1024))
    }

    async fn upload(&self, _: &Request, file: &UploadedFile) -> laravel::Result<Result<Row, Invalid>> {
        let name = file.client_name().to_owned();
        if !name.ends_with(".txt") {
            return Ok(Err(Invalid::form("A plan is a text.")));
        }
        self.0.kept().plans.push(name.clone());

        Ok(Ok(Row::new(1).cell("name", name)))
    }

    async fn list(&self, _: &Request, _: &ListQuery) -> laravel::Result<Listing> {
        Ok(Listing::default())
    }
}

/// The floors, whose form stands beside their list.
struct Floors(House);

impl Resource for Floors {
    fn slug(&self) -> &str {
        "floors"
    }

    fn label(&self) -> &str {
        "Floors"
    }

    fn noun(&self) -> (&str, &str) {
        ("floor", "floors")
    }

    fn capability(&self, _: Action<'_>) -> &str {
        "keep_rooms"
    }

    fn columns(&self) -> Vec<Column> {
        vec![Column::new("name", "Name")]
    }

    fn creatable(&self) -> bool {
        true
    }

    fn adds_beside_list(&self) -> bool {
        true
    }

    async fn fields(&self, _: &Request, _: Option<&str>) -> laravel::Result<Vec<Field>> {
        Ok(vec![
            Field::text("name", "Name").required(),
            Field::text("lift", "Lift").initial("yes"),
        ])
    }

    async fn list(&self, _: &Request, _: &ListQuery) -> laravel::Result<Listing> {
        Ok(Listing::default())
    }

    async fn create(&self, _: &Request, values: &Values) -> laravel::Result<Result<String, Invalid>> {
        self.0.note(format!("{}, {}", values["name"], values["lift"]));

        Ok(Ok("1".to_owned()))
    }
}

/// The settings of the house.
struct Opening(House);

impl SettingsScreen for Opening {
    fn slug(&self) -> &str {
        "house"
    }

    fn label(&self) -> &str {
        "House"
    }

    fn capability(&self) -> &str {
        "keep_rooms"
    }

    async fn groups(&self, _: &Request) -> laravel::Result<Vec<Group>> {
        Ok(vec![
            Group::new("Hours")
                .field(Field::text("opens", "Opens").required().initial("9"))
                .field(Field::text("closes", "Closes").initial("17")),
        ])
    }

    async fn load(&self) -> laravel::Result<Values> {
        Ok(self.0.kept().settings.clone())
    }

    async fn save(&self, values: Values, _: &Person) -> laravel::Result<Result<(), Invalid>> {
        self.0.kept().settings = values;

        Ok(Ok(()))
    }
}

/// The porch: some words, a photo, and the porter, who is searched for.
struct Porch(House);

impl Porch {
    fn porters(&self, searched: Option<String>) -> Vec<(&'static str, &'static str)> {
        let typed = searched.unwrap_or_default().to_lowercase();
        let left = self.0.kept().left;

        [("ann", "Ann"), ("ben", "Ben")]
            .into_iter()
            .filter(|(id, name)| Some(*id) != left && name.to_lowercase().contains(&typed))
            .collect()
    }
}

impl SettingsScreen for Porch {
    fn slug(&self) -> &str {
        "porch"
    }

    fn label(&self) -> &str {
        "Porch"
    }

    fn capability(&self) -> &str {
        "keep_rooms"
    }

    async fn groups(&self, request: &Request) -> laravel::Result<Vec<Group>> {
        Ok(vec![
            Group::new("At the door")
                .field(Field::text("words", "Words"))
                .field(Field::attachment("photo", "Photo").pictures())
                .field(Field::lookup(
                    "porter",
                    "Porter",
                    self.porters(searched(request, "porter")),
                )),
        ])
    }

    async fn allows_choice(&self, _: &Request, _: &str, value: &str) -> laravel::Result<bool> {
        Ok(self.porters(None).iter().any(|(id, _)| *id == value))
    }

    async fn load(&self) -> laravel::Result<Values> {
        Ok(self.0.kept().settings.clone())
    }

    async fn save(&self, values: Values, _: &Person) -> laravel::Result<Result<(), Invalid>> {
        self.0.kept().settings = values;

        Ok(Ok(()))
    }
}

/// A person's key to the house, on their Profile.
struct Key(House);

impl Section for Key {
    fn id(&self) -> &str {
        "key"
    }

    fn title(&self) -> &str {
        "Your key"
    }

    async fn show(&self, about: &About) -> laravel::Result<Option<Card>> {
        let to = format!("{} has a key.", about.person().name());

        Ok(Some(Card::new().text(to).buttons([Button::new("lost", "I lost it")])))
    }

    async fn act(&self, act: &Act) -> laravel::Result<Answer> {
        self.0.note(act.action().to_owned());

        Ok(Answer::show(Card::new().text("A new one comes by post.")))
    }
}

/// Who is in the house, on the Dashboard.
struct Inside(House);

impl DashboardBox for Inside {
    fn id(&self) -> &str {
        "inside"
    }

    fn title(&self) -> &str {
        "In the house"
    }

    fn capability(&self) -> &str {
        "see_rooms"
    }

    async fn show(&self, _: &Request) -> laravel::Result<Option<Card>> {
        Ok(Some(
            Card::new()
                .row("Now", "3", None)
                .buttons([Button::new("empty", "Empty")]),
        ))
    }

    async fn press(&self, _: &Request, press: &Press) -> laravel::Result<Answer> {
        self.0.note(press.action().to_owned());

        Ok(Answer::done("Nobody is in."))
    }
}

/// The site for a test, with the package in it that keeps `house`.
fn with(house: &House) -> laravel::foundation::ApplicationBuilder {
    let house = house.clone();

    let site = site(env!("CARGO_MANIFEST_DIR")).refresh_database();
    site.with_services(move |app| {
        let admin = app.admin();
        admin.capability("see_rooms", "See rooms");
        admin.capability("keep_rooms", "Keep rooms");
        admin.resource(Rooms(house.clone()));
        admin.resource(Plans(house.clone()));
        admin.resource(Floors(house.clone()));
        admin.settings(Opening(house.clone()));
        admin.section(Key(house.clone()));
        admin.dashboard(Inside(house.clone()));
    })
}

fn create() -> Application {
    with(&House::default()).create()
}

/// Cal keeps the rooms.
async fn cal() -> laravel::Result<User> {
    user("Cal", &["access_admin", "see_rooms", "keep_rooms"]).await
}

fn values(of: &[(&str, &str)]) -> Values {
    of.iter()
        .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
        .collect()
}

#[laravel::test(app = create)]
async fn a_person_has_what_the_test_gives_them_and_no_more(app: Application) -> laravel::Result<()> {
    let sees = user("Sue", &["access_admin", "see_rooms"]).await?;
    assert_eq!((sees.name.as_str(), sees.email.as_str()), ("Sue", "sue@example.test"));
    let mut browser = Browser::of(&app, &sees).await;
    assert_eq!(browser.list("rooms").await.total(), 0);
    browser.get("rooms/new").await.assert_forbidden();
    browser.get("users").await.assert_forbidden();

    // An address with a slash in front is one of the site, and one without is inside the admin.
    browser.get("/admin/rooms").await.assert_ok();
    browser.get("/rooms").await.assert_not_found();

    // A role that is there already, such as the admin's own.
    let ada = user_in("Ada", "administrator").await?;
    Browser::of(&app, &ada).await.get("users").await.assert_ok();

    let unknown = user("Eve", &["keep_roms"]).await.err().map(|error| error.to_string());
    assert!(
        unknown.as_deref().unwrap_or_default().contains("keep_roms"),
        "{unknown:?}"
    );

    Ok(())
}

#[laravel::test(app = create)]
async fn nobody_is_signed_in_until_somebody_signs_in(app: Application) -> laravel::Result<()> {
    let cal = cal().await?;
    let mut browser = Browser::new(&app);
    browser.get("rooms").await.assert_redirect_contains("/admin/login");
    let refused = browser.signs_in(&cal.email, "something else").await;
    assert!(!refused.problems().is_empty());
    browser.get("rooms").await.assert_redirect_contains("/admin/login");
    assert!(browser.signs_in(&cal.email, PASSWORD).await.problems().is_empty());
    browser.get("rooms").await.assert_ok();

    Ok(())
}

#[laravel::test(app = create)]
async fn somebody_who_is_not_let_in_ends_the_test(app: Application) -> laravel::Result<()> {
    let mut cal = cal().await?;
    cal.email = "nobody@example.test".to_owned();
    let stopped = AssertUnwindSafe(Browser::of(&app, &cal)).catch_unwind().await;
    let why = stopped.err().and_then(|why| why.downcast::<String>().ok());
    let why = why.expect("the test went on");
    assert!(why.contains("nobody@example.test can't sign in"), "{why}");

    Ok(())
}

#[laravel::test]
async fn a_form_is_saved_as_the_page_saves_it() -> laravel::Result<()> {
    let house = House::default();
    let app = with(&house).create();
    app.scope(async || {
        let cal = cal().await?;
        let mut browser = Browser::of(&app, &cal).await;
        assert_eq!(browser.form("rooms/new").await.value("floor"), "1");

        // The screen asks for the password each time.
        let asked = browser
            .saves("rooms/new", &[("name", "Library"), ("key", "open")])
            .await;
        assert!(asked.asks_password().is_some());
        assert!(house.kept().rooms.is_empty());
        let mut browser = browser.with_password(PASSWORD);

        let refused = browser.saves("rooms/new", &[("name", "")]).await;
        assert_eq!(refused.problem("name"), "Name is required.");
        assert_eq!(
            (refused.problem("floor"), refused.notice()),
            (String::new(), String::new())
        );
        let refused = browser
            .saves("rooms/new", &[("name", "The moon"), ("key", "open")])
            .await;
        assert_eq!(refused.problem(""), "There is no way there.");

        // Every field goes along, and a password with the spaces round it.
        let said = browser
            .saves("rooms/new", &[("name", "Library"), ("key", " open ")])
            .await;
        assert_eq!(said.notice(), "Room added.");
        assert!(said.problems().is_empty() && said.asks_password().is_none());
        assert_eq!(
            house.kept().rooms,
            [values(&[("name", "Library"), ("floor", "1"), ("key", " open ")])]
        );

        let list = browser.list("rooms").await;
        assert_eq!((list.total(), list.ids()), (1, vec!["1".to_owned()]));
        assert_eq!(
            (list.column("name"), list.column("key")),
            (vec!["Library".to_owned()], vec!["Has one".to_owned()])
        );

        let said = browser.saves("rooms/1/edit", &[("floor", "0")]).await;
        assert_eq!(said.notice(), "Room updated.");
        assert_eq!(house.kept().rooms[0]["name"], "Library");
        assert_eq!(house.kept().rooms[0]["floor"], "0");

        assert_eq!(
            browser.bulk("rooms", "close", &[1, 7]).await.notice(),
            "Closed: 1 and 7."
        );

        // The form of a list that adds beside itself.
        assert_eq!(
            browser.saves("floors/new", &[("name", "Attic")]).await.notice(),
            "Floor added."
        );
        assert_eq!(house.kept().pressed, ["Attic, yes"]);

        Ok(())
    })
    .await
}

#[laravel::test]
async fn a_form_that_somebody_else_changed_meanwhile_is_told_apart_from_one_sent_by_hand() -> laravel::Result<()> {
    let house = House::default();
    let app = with(&house).create();
    app.scope(async || {
        let cal = cal().await?;
        let mut browser = Browser::of(&app, &cal).await.with_password(PASSWORD);
        browser
            .saves("rooms/new", &[("name", "Library"), ("key", "open")])
            .await;
        let form = browser.form("rooms/1/edit").await;
        house.kept().rooms[0].insert("name".to_owned(), "Reading room".to_owned());

        let late = browser.sends(&form, &[("floor", "0")]).await;
        assert_eq!(
            late.notice(),
            "Somebody else saved this room after you opened it, so yours isn't saved yet."
        );
        assert!(late.problems().is_empty());
        assert_eq!(house.kept().rooms[0]["name"], "Reading room");

        // Without the mark of what the page showed nobody can tell.
        assert_eq!(
            browser.sends(&form.by_hand(), &[("floor", "0")]).await.notice(),
            "Room updated."
        );
        assert_eq!(house.kept().rooms[0]["name"], "Library");

        // A settings screen has the mark as well.
        let form = browser.form("settings/house").await;
        assert_eq!(
            (form.value("opens"), form.value("closes")),
            ("9".to_owned(), "17".to_owned())
        );
        assert_eq!(
            browser.sends(&form, &[("opens", "")]).await.problem("opens"),
            "Opens is required."
        );
        assert_eq!(
            browser.sends(&form, &[("opens", "8")]).await.notice(),
            "Settings saved."
        );
        assert_eq!(house.kept().settings, values(&[("opens", "8"), ("closes", "17")]));
        assert!(
            browser
                .sends(&form, &[("opens", "7")])
                .await
                .notice()
                .contains("changed")
        );

        Ok(())
    })
    .await
}

/// The site with a second package in it, which has a box on the first one's form.
fn with_parking(house: &House) -> Application {
    let parking = Parking(house.clone());

    with(house)
        .with_services(move |app| {
            app.admin().capability("let_park", "Let people park");
            app.admin().extend("rooms", parking);
        })
        .create()
}

/// Dan keeps the rooms and their parking.
async fn dan() -> laravel::Result<User> {
    user("Dan", &["access_admin", "see_rooms", "keep_rooms", "let_park"]).await
}

#[laravel::test]
async fn a_field_in_a_box_of_another_package_has_one_name_everywhere() -> laravel::Result<()> {
    let house = House::default();
    let app = with_parking(&house);
    app.scope(async || {
        let mut browser = Browser::of(&app, &dan().await?).await.with_password(PASSWORD);
        let parking = || house.kept().parking.get("1").cloned().unwrap_or_default();

        // What the box starts with is stored with a record that is added, also when nobody types into it.
        let new = browser.form("rooms/new").await;
        assert_eq!(new.value("box-parking-places"), "2");
        assert_eq!(new.value("box-parking-note"), "");
        assert_eq!(new.value("box-parking-roof"), "", "there is no such field");
        let added = browser.sends(&new, &[("name", "Library"), ("key", "open")]).await;
        assert_eq!(added.notice(), "Room added.");
        assert_eq!(parking(), values(&[("places", "2"), ("note", "")]));

        // One field of it is changed, and everything else stays as it was.
        let said = browser
            .saves(
                "rooms/1/edit",
                &[("box-parking-places", "4"), ("box-parking-note", "Behind the house")],
            )
            .await;
        assert_eq!(said.notice(), "Room updated.");
        browser.saves("rooms/1/edit", &[("box-parking-places", "5")]).await;
        assert_eq!(parking(), values(&[("places", "5"), ("note", "Behind the house")]));
        assert_eq!(house.kept().rooms[0]["name"], "Library");

        // Only the form is changed: the box holds what it held, and its package has nothing to store.
        let times = house.kept().times_parking_was_stored;
        let said = browser.saves("rooms/1/edit", &[("floor", "0")]).await;
        assert_eq!(said.notice(), "Room updated.");
        assert_eq!(house.kept().rooms[0]["floor"], "0");
        let form = browser.form("rooms/1/edit").await;
        assert_eq!(form.value("box-parking-places"), "5");
        assert_eq!(form.value("box-parking-note"), "Behind the house");
        assert_eq!(house.kept().times_parking_was_stored, times);

        Ok(())
    })
    .await
}

#[laravel::test]
async fn what_is_wrong_in_a_box_stands_at_its_field_and_nothing_is_saved() -> laravel::Result<()> {
    let house = House::default();
    let app = with_parking(&house);
    app.scope(async || {
        let mut browser = Browser::of(&app, &dan().await?).await.with_password(PASSWORD);
        browser
            .saves("rooms/new", &[("name", "Library"), ("key", "open")])
            .await;
        for (field, typed, at, words) in [
            (
                "box-parking-places",
                "1.5",
                "box-parking-places",
                "Enter a whole number for Places, in the digits 0 to 9.",
            ),
            (
                "box-parking-places",
                "51",
                "box-parking-places",
                "Places can't be more than 50.",
            ),
            // These two are the package's own words.
            ("box-parking-places", "13", "box-parking-places", "Nobody parks there."),
            ("box-parking-note", "Closed", "box-parking", "The gate is locked."),
        ] {
            let refused = browser
                .saves("rooms/1/edit", &[("name", "Reading room"), (field, typed)])
                .await;
            assert_eq!(refused.problem(at), words, "{typed}");
            assert_eq!(refused.problems().len(), 1, "{:?}", refused.problems());
            assert_eq!(refused.notice(), "");
        }
        let form = browser.form("rooms/1/edit").await;
        assert_eq!(form.value("name"), "Library");
        assert_eq!(form.value("box-parking-places"), "2");
        assert_eq!(house.kept().times_parking_was_stored, 1);

        Ok(())
    })
    .await
}

#[laravel::test]
async fn a_box_that_changed_meanwhile_is_told_and_one_that_is_not_shown_is_refused() -> laravel::Result<()> {
    let house = House::default();
    let app = with_parking(&house);
    app.scope(async || {
        let mut browser = Browser::of(&app, &dan().await?).await.with_password(PASSWORD);
        browser
            .saves("rooms/new", &[("name", "Library"), ("key", "open")])
            .await;
        let places = || house.kept().parking["1"]["places"].clone();
        let form = browser.form("rooms/1/edit").await;
        // Somebody else saves the box, and the room itself stays as it was.
        house.kept().parking.insert("1".to_owned(), values(&[("places", "9")]));

        let late = browser.sends(&form, &[("box-parking-places", "3")]).await;
        assert_eq!(
            late.notice(),
            "Somebody else saved this room after you opened it, so yours isn't saved yet."
        );
        assert_eq!(places(), "9");
        // As on the page, a box with what it showed is one that nobody typed into.
        let said = browser
            .sends(&form, &[("floor", "0"), ("box-parking-places", "2")])
            .await;
        assert_eq!(said.notice(), "Room updated.");
        assert_eq!(places(), "9");
        // By hand there is no mark of the box either, so nobody can tell.
        let form = browser.form("rooms/1/edit").await;
        house.kept().parking.insert("1".to_owned(), values(&[("places", "8")]));
        let said = browser.sends(&form.by_hand(), &[("box-parking-places", "3")]).await;
        assert_eq!(said.notice(), "Room updated.");
        assert_eq!(places(), "3");

        // Cal keeps the rooms and not their parking. The box isn't on the form, and what is sent for it is refused.
        let mut cals = Browser::of(&app, &cal().await?).await.with_password(PASSWORD);
        assert_eq!(cals.form("rooms/1/edit").await.value("box-parking-places"), "");
        cals.saves("rooms/1/edit", &[("name", "Mine"), ("box-parking-places", "50")])
            .await
            .assert_forbidden();
        assert_eq!(
            (places(), house.kept().rooms[0]["name"].clone()),
            ("3".to_owned(), "Library".to_owned())
        );
        assert_eq!(
            cals.saves("rooms/1/edit", &[("name", "Mine")]).await.notice(),
            "Room updated."
        );
        assert_eq!(places(), "3");

        Ok(())
    })
    .await
}

#[laravel::test]
async fn a_button_brings_what_its_card_holds() -> laravel::Result<()> {
    let house = House::default();
    let app = with(&house).create();
    app.scope(async || {
        let cal = cal().await?;
        let mut browser = Browser::of(&app, &cal).await;
        let card = browser.card("rooms").await;
        assert!(card.text().contains("Who cleans, and when."), "{}", card.text());
        assert_eq!(card.row("First floor").as_deref(), Some("Friday"));
        assert_eq!(card.row("Cellar"), None);
        assert!(card.has("clean", &[]) && !card.has("burn", &[]));
        assert!(card.has("clean", &[("floor", "1")]) && !card.has("clean", &[("floor", "2")]));

        // Two buttons have one action, and what tells them apart is what each brings.
        browser.presses(&card, "clean", &[]).await.assert_ok();
        browser
            .presses(&card, "clean", &[("floor", "1"), ("by", "Bo")])
            .await
            .assert_ok();
        let pressed = std::mem::take(&mut house.kept().pressed);
        assert_eq!(pressed, ["clean: 0, Ada, ", "clean: 1, Bo, "]);
        let refused = browser.presses(&card, "clean", &[("by", "Nobody")]).await;
        assert_eq!(refused.problem("by"), "Somebody has to.");
        assert!(refused.card().is_none());

        // The code is a secret, and the button asks for the person's own password.
        let asked = browser.presses(&card, "ring", &[("code", " 7 ")]).await;
        assert!(asked.asks_password().is_some() && house.kept().pressed.is_empty());
        let mut browser = browser.with_password(PASSWORD);
        let said = browser.presses(&card, "ring", &[("code", " 7 ")]).await;
        assert_eq!(said.notice(), "The house is told.");
        assert!(said.card().is_some_and(|card| card.has("ring", &[])));
        assert_eq!(house.kept().pressed.pop().as_deref(), Some("ring: , Ada,  7 "));

        // Somebody who isn't shown a card asks for its button all the same.
        let bob = user("Bob", &["access_admin"]).await?;
        Browser::of(&app, &bob)
            .await
            .presses(&card, "clean", &[])
            .await
            .assert_forbidden();
        assert!(house.kept().pressed.is_empty());

        Ok(())
    })
    .await
}

#[laravel::test]
async fn a_section_and_a_box_on_the_dashboard_have_cards_too() -> laravel::Result<()> {
    let house = House::default();
    let app = with(&house).create();
    app.scope(async || {
        let cal = cal().await?;
        let mut browser = Browser::of(&app, &cal).await;
        let key = browser.card_of("profile", "key").await;
        assert!(key.text().contains("Cal has a key."));
        let now = browser.presses(&key, "lost", &[]).await.card().expect("a card");
        assert!(now.text().contains("A new one comes by post."));

        let inside = browser.card_of("", "inside").await;
        assert_eq!(inside.row("Now").as_deref(), Some("3"));
        assert_eq!(browser.presses(&inside, "empty", &[]).await.notice(), "Nobody is in.");
        assert_eq!(house.kept().pressed, ["lost", "empty"]);

        Ok(())
    })
    .await
}

#[laravel::test]
async fn a_clone_of_a_browser_is_another_tab_of_it() -> laravel::Result<()> {
    let house = House::default();
    let app = with(&house).create();
    app.scope(async || {
        let cal = cal().await?;
        let mut browser = Browser::of(&app, &cal).await.with_password(PASSWORD);
        let mut tab = browser.clone();
        let (hall, attic) = (
            [("name", "Hall"), ("key", "open")],
            [("name", "Attic"), ("key", "open")],
        );
        let (one, other) = join(browser.saves("rooms/new", &hall), tab.saves("rooms/new", &attic)).await;
        assert_eq!([one.notice(), other.notice()], ["Room added.", "Room added."]);
        assert_eq!(browser.list("rooms").await.total(), 2);
        assert_eq!(tab.list("rooms").await.total(), 2);

        // They are one session: whoever leaves in one tab has left in the other.
        let form = browser.form("rooms/new").await;
        tab.send(app.post("/admin/logout")).await.assert_redirect();
        browser.get("rooms").await.assert_redirect();
        // What they send from there is answered as it is to the admin's own page, which stays as it stands.
        for left in [
            browser.sends(&form, &[("name", "Cellar"), ("key", "open")]).await,
            browser.bulk("rooms", "paint", &["1"]).await,
        ] {
            left.assert_unauthorized();
            assert_eq!(left.json()["nothing_changed"], true, "{}", left.text());
        }
        assert_eq!(house.kept().rooms.len(), 2);

        Ok(())
    })
    .await
}

#[laravel::test]
async fn a_file_is_uploaded_and_statements_are_counted() -> laravel::Result<()> {
    let house = House::default();
    let app = with(&house).create();
    app.scope(async || {
        let cal = cal().await?;
        let mut browser = Browser::of(&app, &cal).await;
        let file = |name: &str| Attachment::from_data("four walls", name);
        let refused = browser.uploads("plans", file("plan.exe")).await;
        assert_eq!(refused.problem(""), "A plan is a text.");
        let taken = browser.uploads("plans", file("plan.txt")).await;
        assert!(taken.problems().is_empty(), "{}", taken.text());
        assert_eq!(house.kept().plans, ["plan.txt"]);

        let queries = Queries::listen();
        assert!(queries.take().is_empty());
        laravel::db::table("users").count().await?;
        let asked = queries.take();
        assert_eq!(asked.len(), 1);
        assert!(asked[0].contains("users"), "{asked:?}");
        assert!(queries.take().is_empty(), "each is told once");

        Ok(())
    })
    .await
}

/// The admin may be served elsewhere, and a test names its screens as ever.
#[laravel::test]
async fn the_admin_may_have_another_address() -> laravel::Result<()> {
    let app = with(&House::default()).with_env("ADMIN_PATH", "backstage").create();
    app.scope(async || {
        let mut browser = Browser::of(&app, &cal().await?).await;
        assert_eq!(browser.list("rooms").await.total(), 0);
        browser.get("/backstage/rooms").await.assert_ok();
        browser.get("/admin/rooms").await.assert_not_found();

        Ok(())
    })
    .await
}

/// The site with a library in it, and two places that take a file of that: a package's box on the form of the rooms, and a
/// settings screen.
fn with_signs(house: &House) -> Application {
    let (photos, sign, porch) = (Photos(house.clone()), Sign(house.clone()), Porch(house.clone()));

    with(house)
        .with_services(move |app| {
            let admin = app.admin();
            admin.capability("see_photos", "See photos");
            admin.resource(photos);
            admin.library("photos");
            admin.extend("rooms", sign);
            admin.settings(porch);
        })
        .create()
}

#[laravel::test]
async fn a_file_in_a_box_goes_by_its_id() -> laravel::Result<()> {
    // Photos that are shown from another site make the admin answer with a whole page in place of a part of one.
    for photos_are_at in [None, Some("https://photos.example.com")] {
        let house = House::default();
        house.kept().photos_are_at = photos_are_at;
        let app = with_signs(&house);
        app.scope(async || {
            let eve = user("Eve", &["access_admin", "see_rooms", "keep_rooms", "see_photos"]).await?;
            let mut browser = Browser::of(&app, &eve).await.with_password(PASSWORD);
            let sign = || house.kept().signs["1"].clone();

            let new = browser.form("rooms/new").await;
            assert_eq!(new.value("box-sign-photo"), "");
            let room = [("name", "Library"), ("key", "open"), ("box-sign-photo", "1")];
            assert_eq!(browser.sends(&new, &room).await.notice(), "Room added.");
            assert_eq!(sign(), values(&[("words", ""), ("photo", "1")]));

            // It stays where it is while something else in the box is changed.
            let said = browser.saves("rooms/1/edit", &[("box-sign-words", "Quiet")]).await;
            assert_eq!(said.notice(), "Room updated.");
            let form = browser.form("rooms/1/edit").await;
            assert_eq!(form.value("box-sign-photo"), "1");
            assert_eq!(form.value("box-sign-words"), "Quiet");

            for (id, words) in [
                ("8", "Choose a picture for Photo from the library."),
                ("2", "Choose a picture for Photo from the library."),
                // The package's own words.
                ("3", "The hall has no door."),
            ] {
                let refused = browser.saves("rooms/1/edit", &[("box-sign-photo", id)]).await;
                assert_eq!(refused.problem("box-sign-photo"), words, "{id}");
                assert_eq!(refused.problems().len(), 1, "{:?}", refused.problems());
            }
            assert_eq!(sign(), values(&[("words", "Quiet"), ("photo", "1")]));

            // Cal keeps the rooms and may not see the photos. The field isn't in the box, and the photo stays in it.
            let mut cals = Browser::of(&app, &cal().await?).await.with_password(PASSWORD);
            let form = cals.form("rooms/1/edit").await;
            assert_eq!(form.value("box-sign-photo"), "");
            assert_eq!(form.value("box-sign-words"), "Quiet");
            let refused = cals.sends(&form, &[("box-sign-photo", "1")]).await;
            assert_eq!(
                refused.problem("box-sign-photo"),
                "Choose a picture for Photo from the library."
            );
            let said = cals.sends(&form, &[("box-sign-words", "Come in")]).await;
            assert_eq!(said.notice(), "Room updated.");
            assert_eq!(sign(), values(&[("words", "Come in"), ("photo", "1")]));

            // Taken out again.
            let said = browser.saves("rooms/1/edit", &[("box-sign-photo", "")]).await;
            assert_eq!(said.notice(), "Room updated.");
            assert_eq!(sign(), values(&[("words", "Come in"), ("photo", "")]));

            Ok::<(), laravel::Error>(())
        })
        .await?;
    }

    Ok(())
}

#[laravel::test]
async fn a_settings_screen_keeps_the_file_and_the_choice_that_nobody_changed() -> laravel::Result<()> {
    for photos_are_at in [None, Some("https://photos.example.com")] {
        let house = House::default();
        house.kept().photos_are_at = photos_are_at;
        let app = with_signs(&house);
        app.scope(async || {
            let eve = user("Eve", &["access_admin", "see_rooms", "keep_rooms", "see_photos"]).await?;
            let mut browser = Browser::of(&app, &eve).await.with_password(PASSWORD);
            let porch = || ["words", "photo", "porter"].map(|key| house.kept().settings[key].clone());

            let all = [("words", "Ring"), ("photo", "1"), ("porter", "ann")];
            assert_eq!(browser.saves("settings/porch", &all).await.notice(), "Settings saved.");
            assert_eq!(porch(), ["Ring", "1", "ann"]);
            let form = browser.form("settings/porch").await;
            assert_eq!(
                (form.value("photo").as_str(), form.value("porter").as_str()),
                ("1", "ann")
            );

            // Who is no porter and what is no photo are refused.
            let wrong = browser
                .saves("settings/porch", &[("photo", "2"), ("porter", "cleo")])
                .await;
            assert_eq!(wrong.problem("photo"), "Choose a picture for Photo from the library.");
            assert_eq!(wrong.problem("porter"), "Choose one of the options for Porter.");

            // Ann has left and Cal doesn't see the photos. He is shown neither, and both stay when he saves.
            house.kept().left = Some("ann");
            let mut cals = Browser::of(&app, &cal().await?).await.with_password(PASSWORD);
            let form = cals.form("settings/porch").await;
            assert_eq!((form.value("photo").as_str(), form.value("porter").as_str()), ("", ""));
            let said = cals.sends(&form, &[("words", "Knock")]).await;
            assert_eq!(said.notice(), "Settings saved.");
            assert_eq!(porch(), ["Knock", "1", "ann"]);

            // Taken off by name.
            let none = [("photo", ""), ("porter", "")];
            assert_eq!(browser.saves("settings/porch", &none).await.notice(), "Settings saved.");
            assert_eq!(porch(), ["Knock", "", ""]);

            Ok::<(), laravel::Error>(())
        })
        .await?;
    }

    Ok(())
}
