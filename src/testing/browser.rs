//! A browser for tests, and what it is answered.

use std::collections::BTreeMap;
use std::ops::Deref;
use std::sync::Arc;

use laravel::Application;
use laravel::http::client::Attachment;
use laravel::testing::{MakesHttpRequests as _, TestRequest, TestResponse};
use serde_json::{Value, json};

use super::PASSWORD;
use crate::config::AdminConfig;
use crate::dashboard;
use crate::extension::BOX;
use crate::http::NOTICE;
use crate::resource::{FORM, STALE, Values};
use crate::user::AdminUser;

/// The key of what a form says about the person's own password.
const OWN_PASSWORD: &str = "_password";

/// One person's browser: it keeps the cookies it is sent, and saves forms and presses buttons as the admin's pages do.
///
/// A path is one inside the admin, such as `site-notices/new`, wherever a site has put its admin. With a slash in front it is
/// an address of the site itself, such as `/news`.
///
/// Nothing is checked before it is sent. A field that the form doesn't have goes along, and a button that the card doesn't
/// show is pressed: that is how a test asks what is done with a request that somebody made by hand.
///
/// A clone of it is another tab, in which the same person is signed in: for two requests at the same moment.
#[derive(Clone)]
pub struct Browser<'a> {
    app: &'a Application,
    answers: Vec<Arc<TestResponse>>,
    password: Option<String>,
}

impl<'a> Browser<'a> {
    /// A browser in which nobody has signed in.
    #[must_use]
    pub const fn new(app: &'a Application) -> Self {
        Self {
            app,
            answers: Vec::new(),
            password: None,
        }
    }

    /// A browser in which `user` has signed in, with [`PASSWORD`]. Where the site has a second step after the password, that
    /// comes next, and it is the test's to take.
    ///
    /// # Panics
    ///
    /// When the sign-in page refuses them.
    pub async fn of<U: AdminUser>(app: &'a Application, user: &U) -> Self {
        let mut browser = Self::new(app);
        let email = user.admin_email();
        let said = browser.signs_in(&email, PASSWORD).await;
        assert!(
            said.status().is_redirection() && said.problems().is_empty(),
            "{email} can't sign in: {} {:?}",
            said.status(),
            said.problems()
        );

        browser
    }

    /// Sends the sign-in page with `email` and `password`.
    pub async fn signs_in(&mut self, email: &str, password: &str) -> Reply {
        let request = self.app.post(self.address("login"));

        self.sends_from_a_page(request.form([("email", email), ("password", password)]))
            .await
    }

    /// From here on `password` goes along where the admin asks for the person's own: with a form, a bulk action and a button.
    #[must_use]
    pub fn with_password(mut self, password: impl Into<String>) -> Self {
        self.password = Some(password.into());
        self
    }

    /// Sends `request` with this browser's cookies, for anything that has no function here. The framework makes requests:
    /// `app.post("/news/7/like")`.
    pub async fn send(&mut self, mut request: TestRequest) -> Reply {
        for answer in &self.answers {
            request = request.with_cookies_from(answer);
        }
        let answer = Arc::new(request.await);
        self.answers.push(Arc::clone(&answer));

        Reply { answer, buttons: None }
    }

    /// The same for what one of the site's own pages sends: a browser says so with it.
    async fn sends_from_a_page(&mut self, request: TestRequest) -> Reply {
        self.send(request.header("sec-fetch-site", "same-origin")).await
    }

    /// Opens the address `path`, as somebody who types it does.
    pub async fn get(&mut self, path: &str) -> Reply {
        let request = self.app.get(self.address(path));

        self.send(request).await
    }

    /// What the admin's screen at `path` is made of, as its script is sent it: `["props"]` is the part to look at.
    ///
    /// This is for what has no word here. The admin draws its own screens from it, and a new version may have it in another
    /// shape.
    ///
    /// # Panics
    ///
    /// When the answer isn't a screen, such as one for somebody who may not see it.
    pub async fn page(&mut self, path: &str) -> Value {
        self.visit(path).await.screen()
    }

    /// Asks for a screen as the admin's script does. One that shows pictures of another site is answered with nothing but
    /// its own address, and the script opens that as a new page: a browser takes the sites it may load pictures from with a
    /// whole page only.
    async fn visit(&mut self, path: &str) -> Reply {
        let address = self.address(path);
        let request = self.by_the_script(self.app.get(&address)).await;
        let reply = self.send(request).await;
        if reply.header("x-inertia-location") == Some(&address) {
            return self.get(&address).await;
        }

        reply
    }

    /// `request` as the admin's script sends it. It names itself: a page stays as it stands only where the script that is
    /// served now runs in it.
    async fn by_the_script(&self, request: TestRequest) -> TestRequest {
        let version = self.app.scope(async || crate::http::version()).await;

        request.header("x-inertia", "true").header("x-inertia-version", version)
    }

    /// The list at `path`, such as `site-notices`, or `site-notices?view=waiting` for one of its views.
    ///
    /// # Panics
    ///
    /// When there is no list for this person.
    pub async fn list(&mut self, path: &str) -> OpenList {
        let props = self.page(path).await["props"].take();
        assert!(props["rows"].is_array(), "there is no list at {path}");

        OpenList(props)
    }

    /// The form at `path` as it is now: a new record's, such as `site-notices/new`, one of a record that is there, such as
    /// `site-notices/7/edit`, or a settings screen, such as `settings/house`.
    ///
    /// A field goes by its key. **One in a box that a package adds to another's form** ([`Extension`](crate::Extension)) goes
    /// by `box-`, the extension's id, a hyphen and its key: `box-warranty-until` is the field `until` in the box of `warranty`.
    /// It is the same name in [`value`](OpenForm::value), among the changes of a save, and in [`problem`](Reply::problem),
    /// where `box-warranty` is what is wrong with the whole box. The rest of the box goes along as it was, and a box in which
    /// nothing is changed is sent as one that nobody typed into.
    ///
    /// A field that takes a file of the library ([`Field::attachment`](crate::Field::attachment)) holds the file's id.
    ///
    /// On a settings screen such a field, and one that is searched ([`Field::lookup`](crate::Field::lookup)), is empty when it
    /// holds what this person isn't shown. Neither is sent unless the changes of the save name it, and what it holds stays.
    ///
    /// # Panics
    ///
    /// When there is no form for this person.
    pub async fn form(&mut self, path: &str) -> OpenForm {
        let mut reply = self.visit(path).await;
        let list = path.strip_suffix("/new");
        // The form of some lists stands beside them.
        if let (Some(list), true) = (list, reply.status().is_redirection()) {
            reply = self.visit(list).await;
        }
        let mut props = reply.screen()["props"].take();
        let mut drawn = ["adding", "options"]
            .into_iter()
            .find(|part| props[part]["values"].is_object())
            .map_or(props.clone(), |part| props[part].take());
        let Value::Object(values) = drawn["values"].take() else {
            panic!("there is no form at {path}");
        };
        let mut secrets = Vec::new();
        find_secrets(&drawn, &mut secrets);
        let boxes = parts_of(&drawn["fields"])
            .filter(|part| part["type"] == "box")
            .map(|drawn| (text(&drawn["key"]), texts(&drawn["first"])))
            .collect();
        let sent_once_changed = parts_of(&drawn["groups"])
            .flat_map(|group| parts_of(&group["fields"]))
            .map(|shown| &shown["field"])
            .filter(|field| field["type"] == "lookup" || field["type"] == "attachment")
            .map(|field| text(&field["key"]))
            .collect();

        OpenForm {
            address: self.address(list.unwrap_or(path)),
            is_new: list.is_some(),
            seen: drawn["seen"].as_str().map(str::to_owned),
            values: texts(&Value::Object(values)),
            boxes,
            secrets,
            sent_once_changed,
        }
    }

    /// Opens the form at `path`, changes the fields that `changes` names, and saves it. See [`form`](Self::form).
    ///
    /// # Panics
    ///
    /// When there is no form for this person. For a save without the form, open it in the browser of somebody who has it, and
    /// send it from this one with [`sends`](Self::sends).
    pub async fn saves(&mut self, path: &str, changes: &[(&str, &str)]) -> Reply {
        let form = self.form(path).await;

        self.sends(&form, changes).await
    }

    /// Saves `form` with `changes` in it: for a test in which something happens between the form being opened and being
    /// saved.
    pub async fn sends(&mut self, form: &OpenForm, changes: &[(&str, &str)]) -> Reply {
        let mut values = form.values.clone();
        values.retain(|key, _| !form.sent_once_changed.contains(key));
        let mut boxes: BTreeMap<&str, Values> = BTreeMap::new();
        for (key, value) in changes {
            if let Some((of, field)) = form.in_a_box(key) {
                boxes
                    .entry(of)
                    .or_insert_with(|| form.boxes.get(of).cloned().unwrap_or_default())
                    .insert(field.to_owned(), (*value).to_owned());
                continue;
            }
            let value = if form.secrets.iter().any(|secret| secret == key) {
                as_typed(value)
            } else {
                (*value).to_owned()
            };
            values.insert((*key).to_owned(), value);
        }
        for (of, typed) in boxes {
            // The page sends all of a box as one value, and none for a box that holds what it held.
            let is_as_it_was = form.boxes.get(of) == Some(&typed);
            let sent = if is_as_it_was {
                String::new()
            } else {
                json!(typed).to_string()
            };
            values.insert(of.to_owned(), sent);
        }
        let mut body = json!({ "values": values });
        if let Some(seen) = &form.seen {
            body["seen"] = json!(seen);
        }
        let request = if form.is_new {
            self.app.post(&form.address)
        } else {
            self.app.put(&form.address)
        };

        self.sends_a_form(request, body).await
    }

    /// Runs the bulk action `action` of the list at `list` on the rows `ids`.
    pub async fn bulk(&mut self, list: &str, action: &str, ids: &[impl ToString]) -> Reply {
        let ids: Vec<String> = ids.iter().map(ToString::to_string).collect();
        let request = self.app.post(format!("{}/bulk", self.address(list)));

        self.sends_a_form(request, json!({ "action": action, "ids": ids }))
            .await
    }

    async fn sends_a_form(&mut self, request: TestRequest, mut body: Value) -> Reply {
        if let Some(password) = &self.password {
            body["password"] = json!(as_typed(password));
        }
        let request = request.json(body).header("accept", "text/html, application/xhtml+xml");
        let request = self.by_the_script(request).await;

        self.sends_from_a_page(request).await
    }

    /// Uploads `file` to the list at `list`.
    pub async fn uploads(&mut self, list: &str, file: Attachment) -> Reply {
        let request = self
            .app
            .post(format!("{}/upload", self.address(list)))
            .header("accept", "application/json")
            .attach("file", file);

        self.sends_from_a_page(request).await
    }

    /// The card on the screen at `path`: under a list, such as `site-notices`, under a record's form, such as
    /// `site-notices/7/edit`, or the card that is the whole screen, such as `site-notices/7/card` of a record without a form.
    ///
    /// # Panics
    ///
    /// When there is none for this person.
    pub async fn card(&mut self, path: &str) -> OpenCard {
        self.card_of(path, "card").await
    }

    /// The card of the section `id` on the screen at `path`, which is `profile` or `users/7/edit`, or of the box `id` on the
    /// Dashboard, whose path is an empty text.
    ///
    /// # Panics
    ///
    /// When there is none for this person.
    pub async fn card_of(&mut self, path: &str, id: &str) -> OpenCard {
        let found = if path.is_empty() {
            self.box_of(id).await
        } else {
            let props = self.page(path).await["props"].take();
            ["card", "options", "sections"].iter().find_map(|part| {
                let shown = &props[*part];
                let section = shown["sections"].as_array()?.iter().find(|one| one["id"] == id)?;
                let buttons = match shown["to"].as_str() {
                    Some(to) => Buttons::At(to.to_owned()),
                    None => Buttons::Under(format!("{}/{id}", shown["at"].as_str()?)),
                };

                Some((buttons, section["card"].clone()))
            })
        };
        let Some((buttons, shown)) = found.filter(|(_, card)| card.is_object()) else {
            panic!("there is no card `{id}` at `{path}` for this person");
        };

        OpenCard { buttons, shown }
    }

    /// The boxes on the Dashboard are asked for once it is open, and come a line each.
    async fn box_of(&mut self, id: &str) -> Option<(Buttons, Value)> {
        let boxes = self.get(dashboard::AT).await;
        boxes.assert_ok();
        let buttons = Buttons::At(self.address(&format!("{}/{id}", dashboard::AT)));

        boxes
            .text()
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .find(|one| one["id"] == id)
            .map(|mut one| (buttons, one["card"].take()))
    }

    /// Presses the button `action` of `card`, with `typed` in its fields. What its other fields hold goes along, and what the
    /// button brings by itself. Where several buttons have one action, it is the one that brings what `typed` says.
    pub async fn presses(&mut self, card: &OpenCard, action: &str, typed: &[(&str, &str)]) -> Reply {
        let [values, secrets] = card.sent(action, typed);
        let mut body = json!({ "values": values, "secrets": secrets });
        let address = match &card.buttons {
            Buttons::At(address) => {
                body["action"] = json!(action);
                address.clone()
            }
            Buttons::Under(address) => format!("{address}/{action}"),
        };
        if let Some(password) = &self.password {
            body["password"] = json!(as_typed(password));
        }
        let request = self.app.post(address).header("accept", "application/json");
        let mut reply = self.sends_from_a_page(request.json(body)).await;
        reply.buttons = Some(card.buttons.clone());

        reply
    }

    fn address(&self, path: &str) -> String {
        if path.starts_with('/') {
            return path.to_owned();
        }
        let (path, query) = path
            .split_once('?')
            .map_or((path, String::new()), |(path, query)| (path, format!("?{query}")));

        format!("{}{query}", self.app.config().section::<AdminConfig>().url(path))
    }
}

/// A password goes to the admin as a JSON string, quotes included: the framework takes the spaces off both ends of any other
/// text it reads.
fn as_typed(password: &str) -> String {
    if password.is_empty() {
        String::new()
    } else {
        json!(password).to_string()
    }
}

/// The keys of the password fields of a form, wherever in it they are.
fn find_secrets(drawn: &Value, found: &mut Vec<String>) {
    match drawn {
        Value::Object(parts) => {
            if parts.get("type").is_some_and(|kind| kind == "password") {
                found.extend(parts.get("key").map(text));
            }
            parts.values().for_each(|part| find_secrets(part, found));
        }
        Value::Array(parts) => parts.iter().for_each(|part| find_secrets(part, found)),
        _ => {}
    }
}

/// The parts of a list, or none of anything else.
fn parts_of(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}

/// A text as it is, and anything else as nothing.
fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_owned()
}

/// What an object holds, each part as a text.
fn texts(of: &Value) -> Values {
    of.as_object()
        .into_iter()
        .flatten()
        .map(|(key, value)| (key.clone(), text(value)))
        .collect()
}

/// Where the buttons of a card are asked for.
#[derive(Debug, Clone)]
enum Buttons {
    /// At one address, which is told which of them it was.
    At(String),
    /// Each at one of its own under this.
    Under(String),
}

/// A form as somebody opened it: see [`Browser::form`].
#[derive(Debug, Clone)]
pub struct OpenForm {
    address: String,
    is_new: bool,
    seen: Option<String>,
    values: Values,
    /// What stands in each box that a package adds, by the key of the box.
    boxes: BTreeMap<String, Values>,
    secrets: Vec<String>,
    /// The fields of a settings screen that its page sends only once somebody has changed them.
    sent_once_changed: Vec<String>,
}

impl OpenForm {
    /// What the field `key` holds, which may be one in a package's box: see [`Browser::form`]. Empty when the form has no such
    /// field.
    #[must_use]
    pub fn value(&self, key: &str) -> String {
        let held = match self.in_a_box(key) {
            Some((of, field)) => self.boxes.get(of).and_then(|held| held.get(field)),
            None => self.values.get(key),
        };

        held.cloned().unwrap_or_default()
    }

    /// The key of the box that the field `key` stands in, and what it is called there. An extension's id has no hyphen, so
    /// the first one behind it ends it. `None` for a field of the form itself.
    fn in_a_box<'a>(&self, key: &'a str) -> Option<(&'a str, &'a str)> {
        if self.values.contains_key(key) {
            return None;
        }
        let ends = BOX.len() + key.strip_prefix(BOX)?.find('-')?;

        Some((&key[..ends], &key[ends + 1..]))
    }

    /// This form as a program would send it, without the mark of what the screen showed, neither of the record nor of the
    /// boxes. The admin and the packages can't tell then whether something has changed since, so whatever else they check has
    /// to hold by itself.
    #[must_use]
    pub fn by_hand(mut self) -> Self {
        self.seen = None;
        self
    }
}

/// A list as somebody opened it: see [`Browser::list`].
#[derive(Debug, Clone)]
pub struct OpenList(Value);

impl OpenList {
    /// What stands in the column `key`, from the first row down.
    ///
    /// # Panics
    ///
    /// When the list has no such column.
    #[must_use]
    pub fn column(&self, key: &str) -> Vec<String> {
        assert!(
            parts_of(&self.0["resource"]["columns"]).any(|column| column["key"] == key),
            "the list has no column `{key}`"
        );

        self.rows().map(|row| text(&row["cells"][key])).collect()
    }

    /// The ids of the rows, from the first one down.
    #[must_use]
    pub fn ids(&self) -> Vec<String> {
        self.rows().map(|row| text(&row["id"])).collect()
    }

    /// How many records there are, on every page of the list together.
    #[must_use]
    pub fn total(&self) -> u64 {
        self.0["shown"]["total"].as_u64().unwrap_or_default()
    }

    fn rows(&self) -> impl Iterator<Item = &Value> {
        parts_of(&self.0["rows"])
    }
}

/// A card as somebody sees it: see [`Browser::card`].
#[derive(Debug, Clone)]
pub struct OpenCard {
    buttons: Buttons,
    shown: Value,
}

impl OpenCard {
    /// Everything that can be read on it, a line for each part of it. A row is its label, a colon and its text.
    #[must_use]
    pub fn text(&self) -> String {
        let mut lines = Vec::new();
        for part in self.parts() {
            let said = |key: &str| text(&part[key]);
            match part["part"].as_str().unwrap_or_default() {
                "row" | "lines" => lines.push(format!("{}: {}", said("label"), said("text"))),
                "item" => lines.push(format!("{}: {}", said("label"), text(&part["item"]["label"]))),
                "items" => lines.extend(parts_of(&part["items"]).map(|item| text(&item["label"]))),
                "codes" => lines.extend(parts_of(&part["codes"]).map(text)),
                "notice" => lines.push(text(&part["notice"]["message"])),
                "text" | "heading" => lines.push(said("text")),
                _ => {}
            }
        }

        lines.join("\n")
    }

    /// The text beside `label`, on the first row that has it.
    #[must_use]
    pub fn row(&self, label: &str) -> Option<String> {
        self.parts()
            .filter(|part| part["label"] == label)
            .find_map(|part| part["text"].as_str().or_else(|| part["item"]["label"].as_str()))
            .map(str::to_owned)
    }

    /// Whether it has a button `action` that brings `values` by itself. With no values it is any button of that name.
    #[must_use]
    pub fn has(&self, action: &str, values: &[(&str, &str)]) -> bool {
        self.brought_by(action)
            .any(|brings| values.iter().all(|(key, value)| brings[*key] == *value))
    }

    /// The card as the admin's script is sent it, for what has no word here. See [`Browser::page`].
    #[must_use]
    pub const fn json(&self) -> &Value {
        &self.shown
    }

    fn parts(&self) -> impl Iterator<Item = &Value> {
        parts_of(&self.shown["parts"])
    }

    /// What each button `action` brings by itself.
    fn brought_by(&self, action: &str) -> impl Iterator<Item = &Value> {
        self.parts()
            .flat_map(|part| parts_of(&part["buttons"]).chain(std::iter::once(&part["button"])))
            .filter(move |button| button["action"] == action)
            .map(|button| &button["with"])
    }

    /// What is sent for the button `action` with `typed` in the fields: the plain values, and the secrets.
    fn sent(&self, action: &str, typed: &[(&str, &str)]) -> [BTreeMap<String, String>; 2] {
        let (mut values, mut secrets) = (BTreeMap::new(), BTreeMap::new());
        let mut are_secret = Vec::new();
        for part in self.parts() {
            match part["part"].as_str() {
                Some("field") if part["field"]["type"] == "password" => are_secret.push(text(&part["field"]["key"])),
                Some("field") => drop(values.insert(text(&part["field"]["key"]), text(&part["value"]))),
                Some("code") => drop(values.insert(text(&part["key"]), String::new())),
                _ => {}
            }
        }
        let agrees = |brings: &&Value| {
            typed
                .iter()
                .all(|(key, value)| brings[*key].is_null() || brings[*key] == *value)
        };
        if let Some(brings) = self.brought_by(action).find(agrees).and_then(Value::as_object) {
            values.extend(brings.iter().map(|(key, value)| (key.clone(), text(value))));
        }
        for (key, value) in typed {
            if are_secret.iter().any(|secret| secret == key) {
                secrets.insert((*key).to_owned(), as_typed(value));
            } else {
                values.insert((*key).to_owned(), (*value).to_owned());
            }
        }

        [values, secrets]
    }
}

/// What a request was answered. The framework's own words for it work as well, such as
/// [`assert_forbidden`](TestResponse::assert_forbidden).
#[derive(Clone)]
pub struct Reply {
    answer: Arc<TestResponse>,
    /// Where the buttons of the card are, for the answer to one of them.
    buttons: Option<Buttons>,
}

impl Deref for Reply {
    type Target = TestResponse;

    fn deref(&self) -> &TestResponse {
        &self.answer
    }
}

impl Reply {
    /// The line that stands over the screen afterwards, such as "Site notice added.", or over the card whose button it was.
    /// Empty when there is none. It is also where a save is told that somebody else changed the record meanwhile.
    #[must_use]
    pub fn notice(&self) -> String {
        match self.answered()["notice"]["message"].as_str() {
            Some(over_the_card) => over_the_card.to_owned(),
            None => self
                .session(NOTICE)
                .map(|notice| text(&notice["message"]))
                .unwrap_or_default(),
        }
    }

    /// Everything that was wrong with what was sent, by the key of its field. What is wrong with all of it, which stands over
    /// the form ([`Invalid::form`](crate::Invalid::form)), has an empty key.
    #[must_use]
    pub fn problems(&self) -> BTreeMap<String, String> {
        let mut problems = self.errors();
        problems.remove(OWN_PASSWORD);
        problems.remove(STALE);
        if let Some(said) = problems.remove(FORM) {
            problems.insert(String::new(), said);
        }

        problems
    }

    /// What was wrong with the field `key`, in the words beside it. Empty when nothing was. For one in a package's box see
    /// [`Browser::form`].
    #[must_use]
    pub fn problem(&self, key: &str) -> String {
        self.problems().remove(key).unwrap_or_default()
    }

    /// The words over the box for the person's own password, when the admin asked for it and did nothing else.
    #[must_use]
    pub fn asks_password(&self) -> Option<String> {
        self.answered()["password"]
            .as_str()
            .map(str::to_owned)
            .or_else(|| self.errors().remove(OWN_PASSWORD))
    }

    /// The card as it is after one of its buttons was pressed. `None` when it stays as it was, or the page is left.
    #[must_use]
    pub fn card(&self) -> Option<OpenCard> {
        let buttons = self.buttons.clone()?;
        let shown = self.answered()["card"].take();

        shown.is_object().then_some(OpenCard { buttons, shown })
    }

    /// The screen that was asked for, whether it came as a whole page or as what a page is drawn from.
    fn screen(&self) -> Value {
        self.assert_ok();

        json!(self.assert_inertia().page())
    }

    /// What was wrong, from the session of a form, or from the answer to a button or an upload.
    fn errors(&self) -> BTreeMap<String, String> {
        let answered = self.answered();
        let mut errors = BTreeMap::new();
        for said in [self.session("errors.default"), Some(&answered["errors"])] {
            for (key, said) in said.and_then(Value::as_object).into_iter().flatten() {
                // The framework's own rules give a field a list of them, and a page shows the first.
                errors.insert(key.clone(), text(said.get(0).unwrap_or(said)));
            }
        }
        if let Some(of_an_upload) = answered["error"].as_str() {
            errors.insert(FORM.to_owned(), of_an_upload.to_owned());
        }

        errors
    }

    /// The answer to a button or an upload. A page has nothing of it.
    fn answered(&self) -> Value {
        serde_json::from_slice(self.bytes()).unwrap_or_default()
    }
}
