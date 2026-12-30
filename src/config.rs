//! The admin's settings.

use laravel::config::{Env, Section};
use laravel::time::tz::TimeZone;

/// The admin's settings, which an application overrides with environment variables or with
/// `config.section_mut::<AdminConfig>()` in `with_config`.
#[derive(Debug, Clone, Section)]
pub struct AdminConfig {
    /// The path the admin lives under, without slashes around it.
    #[env("ADMIN_PATH", default = "admin")]
    pub path: String,
    /// The name shown in the admin. Left unset, it is the name of the brand the crate ships
    /// with, as are the four settings below: the admin's provider fills each one a site leaves
    /// alone, so once the application has started the name is never empty.
    #[env("ADMIN_NAME", default = "")]
    pub name: String,
    /// A picture the application serves, such as `/images/logo.svg`, shown on the sign-in page
    /// in place of the name.
    #[env("ADMIN_LOGO")]
    pub logo: Option<String>,
    /// The browser tab's icon: a picture the application serves, such as `/images/icon.png`.
    #[env("ADMIN_ICON")]
    pub icon: Option<String>,
    /// The colour of buttons, links and the current menu item, as `#rrggbb`.
    #[env("ADMIN_COLOR")]
    pub color: Option<String>,
    /// The line at the foot of every screen, in place of the admin's own.
    #[env("ADMIN_FOOTER")]
    pub footer: Option<String>,
    /// The application's own sign-in page, such as `/login`. When it is set the admin has no
    /// sign-in page of its own: a guest is sent to this one, and whatever it asks for, a second
    /// factor included, is asked of everyone who enters the admin.
    #[env("ADMIN_LOGIN")]
    pub login: Option<String>,
    /// Lets the admin run on cookie sessions. A cookie session lives in the browser alone, so
    /// signing out can't end a copy of it, and a copy carries what is left of the password
    /// confirmation too. The admin answers nothing on them unless this is set.
    #[env("ADMIN_COOKIE_SESSIONS", default = false)]
    pub cookie_sessions: bool,
    /// Whether the Users and Roles screens, and any screen that asks for it, take changes only
    /// from someone who typed their password in the last fifteen minutes. Switch it off only
    /// where users sign in without a password, and ask for whatever they sign in with instead,
    /// in the middleware given to the admin.
    #[env("ADMIN_CONFIRM_PASSWORD", default = true)]
    pub confirm_password: bool,
    /// Whether whoever holds the `unfiltered_html` capability saves the HTML they write as
    /// they wrote it, scripts and styles included, as in WordPress. Switched off, everyone's
    /// formatted text is filtered when it is saved, as WordPress's `DISALLOW_UNFILTERED_HTML`
    /// does. What is already stored stays as it is.
    #[env("ADMIN_UNFILTERED_HTML", default = true)]
    pub unfiltered_html: bool,
    /// How many uploads may be on their way at once in one copy of the application, for
    /// everyone together: a whole number from 1 up, written in digits. Each upload on its way
    /// can hold the largest file its resource takes in the copy's temporary folder. One person
    /// has two of these places at most, whatever this says.
    #[env("ADMIN_UPLOADS_AT_ONCE", default = "4")]
    pub uploads_at_once: String,
    /// Where someone goes who lost their password, one of three:
    ///
    /// - left unset, the admin's own pages, which mail them a link to set a new one, wherever
    ///   the admin has a sign-in page of its own. `true` has them beside the application's
    ///   sign-in page ([`login`](Self::login)) as well, which then links to
    ///   `{admin}/login/lost-password` itself;
    /// - `false`, nowhere: the sign-in page has no link, no page of the admin's sends or takes
    ///   one, and no manager can have one sent;
    /// - a path on this site such as `/forgot-password`, or an address that starts with
    ///   `https://`: the application's own page. The sign-in page links to it, and the admin
    ///   has none.
    #[env("ADMIN_LOST_PASSWORD")]
    pub lost_password: Option<String>,
    /// Networks that are the site's own though their addresses are in public space, with commas between them:
    /// `203.0.113.0/24, 2001:db8:1::/48`. No address that somebody typed is asked where its name leads there: see
    /// [`outside`](crate::outside).
    #[env("ADMIN_NETWORKS_INSIDE", default = "")]
    pub networks_inside: String,
    /// The time zone the site's people live by, by its name in the time zone database, such as
    /// `Europe/Rome`: the admin shows times in it, and so do the packages that ask for
    /// [`time_zone`](crate::time_zone). A name that is none stops the application at its start.
    #[env("ADMIN_TIMEZONE", default = "UTC")]
    pub timezone: String,
}

/// The site's time zone, which `ADMIN_TIMEZONE` names: UTC unless it does.
///
/// A package that shows a moment, or takes one from somebody, does it in this zone, so that every screen of a site goes by
/// one clock:
///
/// ```no_run
/// # fn at(moment: laravel::time::Timestamp) -> String {
/// let there = moment.to_zoned_datetime(otwdesign_admin::time_zone());
/// there.strftime("%Y/%m/%d at %-I:%M %P").to_string()
/// # }
/// ```
///
/// For a field that somebody types a date and a time into, see [`Field::in_zone`](crate::Field::in_zone).
#[must_use]
pub fn time_zone() -> TimeZone {
    // The provider refused a name that is none when the application started.
    laravel::config()
        .section::<AdminConfig>()
        .zone()
        .unwrap_or(TimeZone::UTC)
}

/// What the admin does for someone who lost their password: [`AdminConfig::lost_password`], read.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum LostPassword {
    /// Nothing, and no route of the admin's answers.
    Off,
    /// It mails them a link, and has the page behind it.
    Own,
    /// It leads to this page of the application's.
    Page(String),
}

/// First segments the framework serves itself, as its 0.7 does: packages' files under `vendor`,
/// the admin's own among them; its workflows, its page reload and its Inertia tools under the
/// three that begin with `_`; the address browsers ask for a private channel; and the public
/// disk's files under `storage`, where the framework puts them unless told otherwise. An admin
/// under one of them would be hidden behind it, or hide it.
pub(crate) const RESERVED: [&str; 6] = ["vendor", "_workflow", "_laravel", "_inertia", "broadcasting", "storage"];

fn plain(part: &str) -> bool {
    !part.is_empty() && part.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// The longest a picture's path or the footer's line may be.
const LONGEST: usize = 200;

/// Whether this is the path of a file on this site: a slash, then segments of letters, digits,
/// `-`, `_` and `.`, none of them made of dots alone. An address with a host, a scheme, a query
/// or anything to decode is not one.
fn file_here(path: &str) -> bool {
    path.len() <= LONGEST
        && path.strip_prefix('/').is_some_and(|rest| {
            rest.split('/').all(|part| {
                part.chars().any(|c| c != '.')
                    && part
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
            })
        })
}

/// Whether `page` is one the sign-in page can lead to: a plain path on this site that isn't the
/// admin's own, which would lead a guest round in a circle, or the address of a page that is
/// served over HTTPS. It is held to what is read the same way by everyone who reads it: no name
/// or password in it, nothing after a `#`, no character that a browser takes out or reads as
/// another.
fn page_elsewhere(page: &str, root: &str) -> bool {
    if page.len() > LONGEST {
        return false;
    }
    if let Some(path) = page.strip_prefix('/') {
        return path.split('/').all(plain)
            && page
                .strip_prefix(root)
                .is_none_or(|rest| !rest.is_empty() && !rest.starts_with('/'));
    }
    let written = |c: char| c.is_ascii_alphanumeric() || "-._~:/?&=%+,".contains(c);

    page.strip_prefix("https://")
        .is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_alphanumeric()))
        && page.chars().all(written)
        && url::Url::parse(page).is_ok_and(|address| address.has_host())
}

/// The admin's switches: the variable, its default, and the side it is read as when the
/// variable is set to nothing, which is the side that asks more of people.
const SWITCHES: [(&str, bool, bool); 3] = [
    ("ADMIN_COOKIE_SESSIONS", false, false),
    ("ADMIN_CONFIRM_PASSWORD", true, true),
    ("ADMIN_UNFILTERED_HTML", true, false),
];

/// The variable that says where a lost password is dealt with. It takes an address as well as
/// `true` and `false`, and set to nothing it is `false`.
const LOST_PASSWORD: &str = "ADMIN_LOST_PASSWORD";

/// The switches that were read as their closed side for want of a value, by their variables:
/// what the admin's provider keeps from the moment the settings are read until the application
/// starts and can say so.
#[derive(Debug, Clone, Default)]
pub(crate) struct SetToNothing {
    variables: Vec<&'static str>,
    /// Whether the framework said which variables are set. When it didn't, the ones here may
    /// not have been set at all.
    told: bool,
}

/// Whether the environment the framework read names `variable`, whatever it is set to.
///
/// The framework says which names it holds in one way only, its debug text, which lists the
/// names and never a value. [`says_names`] checks that it still does.
fn names(env: &Env, variable: &str) -> bool {
    format!("{env:?}").contains(&format!("{variable:?}"))
}

/// Whether the framework's environment still lists the names it holds: asked with a name made
/// here, set and not set.
fn says_names() -> bool {
    const MADE_UP: &str = "ADMIN_SWITCH_PROBE";

    names(&Env::from_iter([(MADE_UP, "")]), MADE_UP) && !names(&Env::default(), MADE_UP)
}

impl AdminConfig {
    /// The zone that [`timezone`](Self::timezone) names, when it names one.
    pub(crate) fn zone(&self) -> Option<TimeZone> {
        TimeZone::get(&self.timezone).ok()
    }

    /// Reads again the switches the environment sets to nothing, and returns which they were.
    ///
    /// The framework takes a variable set to an empty value, or to a word it reads as none
    /// (`null` is one), for a variable that isn't set, and gives the setting its default. For a
    /// switch whose default is the open side that is the wrong way round: whoever writes
    /// `ADMIN_UNFILTERED_HTML=` or `=null` means to close it, and other tools read those as no.
    /// So a switch that is named and has no value is read as its closed side.
    ///
    /// Which values are none is the framework's to say and is asked of it, not listed here.
    pub(crate) fn close_what_is_set_to_nothing(&mut self, env: &Env) -> SetToNothing {
        self.close_without_a_value(env, says_names())
    }

    /// `told` is whether the framework says which variables are set. Should it stop, a switch
    /// without a value can't be told from one that isn't set, and each is read as its closed
    /// side: `true` and `false`, written out, go on meaning what they say.
    fn close_without_a_value(&mut self, env: &Env, told: bool) -> SetToNothing {
        let mut variables = Vec::new();
        for (variable, default, closed) in SWITCHES {
            if env.get::<bool>(variable).is_some() || (told && !names(env, variable)) {
                continue;
            }
            *self.switch(variable) = closed;
            // Not told which are set, only a switch this changed is worth a line at every start.
            if told || default != closed {
                variables.push(variable);
            }
        }
        if env.get::<String>(LOST_PASSWORD).is_none() && (!told || names(env, LOST_PASSWORD)) {
            self.lost_password = Some(false.to_string());
            variables.push(LOST_PASSWORD);
        }

        SetToNothing { variables, told }
    }

    fn switch(&mut self, variable: &str) -> &mut bool {
        match variable {
            "ADMIN_COOKIE_SESSIONS" => &mut self.cookie_sessions,
            "ADMIN_CONFIRM_PASSWORD" => &mut self.confirm_password,
            _ => &mut self.unfiltered_html,
        }
    }

    /// What the start says of each switch in `nothing` that is still on its closed side: one
    /// the application then set in its own code is the application's word, and isn't spoken of.
    pub(crate) fn said_of(&self, nothing: &SetToNothing) -> Vec<String> {
        let mut settings = self.clone();

        nothing
            .variables
            .iter()
            .filter_map(|variable| {
                let (closed, stands) = if *variable == LOST_PASSWORD {
                    (false, settings.lost_password() == LostPassword::Off)
                } else {
                    let closed = SWITCHES.iter().find(|(name, ..)| name == variable)?.2;
                    (closed, *settings.switch(variable) == closed)
                };
                stands.then(|| {
                    if nothing.told {
                        format!(
                            "{variable} is set to nothing, which is read as `{closed}`. Write `true` or `false`, or \
                             take the line out to have the default."
                        )
                    } else {
                        format!(
                            "{variable} has no value, and this version of the framework doesn't say whether it is \
                             set to nothing or not set at all, so it is read as `{closed}`. Write `true` or `false`."
                        )
                    }
                })
            })
            .collect()
    }
}

impl AdminConfig {
    /// Whether the path is made of plain segments: letters, digits, `-` and `_`, with single
    /// slashes between them.
    #[must_use]
    pub fn has_plain_path(&self) -> bool {
        self.path.split('/').all(plain)
            && !RESERVED
                .iter()
                .any(|reserved| self.path.split('/').next() == Some(reserved))
    }

    /// Whether the application's own sign-in page, when one is named, is a plain path on this
    /// site such as `/login` or `/account/sign-in`.
    #[must_use]
    pub fn has_plain_login(&self) -> bool {
        self.login
            .as_deref()
            .is_none_or(|login| login.strip_prefix('/').is_some_and(|rest| rest.split('/').all(plain)))
    }

    /// Whether the logo and the icon, when they are named, are files on this site.
    #[must_use]
    pub fn has_pictures_here(&self) -> bool {
        [&self.logo, &self.icon]
            .into_iter()
            .all(|picture| picture.as_deref().is_none_or(file_here))
    }

    /// Whether the colour, when one is named, is `#` and six hexadecimal digits. It is written
    /// into the page's style, which takes nothing else.
    #[must_use]
    pub fn has_plain_color(&self) -> bool {
        self.color.as_deref().is_none_or(|color| {
            color
                .strip_prefix('#')
                .is_some_and(|digits| digits.len() == 6 && digits.chars().all(|c| c.is_ascii_hexdigit()))
        })
    }

    /// Whether the footer's line, when one is given, is a line: no longer than a line is, and
    /// with nothing in it but what is printed.
    #[must_use]
    pub fn has_plain_footer(&self) -> bool {
        self.footer
            .as_deref()
            .is_none_or(|footer| footer.chars().count() <= LONGEST && !footer.chars().any(char::is_control))
    }

    /// How many uploads may be on their way at once in one copy, when the setting says so in
    /// digits and the number is 1 or more. Anything else is no number of places: no sign, no
    /// space, no fraction, nothing a parser might read more kindly than a person would.
    #[must_use]
    pub fn uploads_at_once(&self) -> Option<usize> {
        let digits = !self.uploads_at_once.is_empty() && self.uploads_at_once.bytes().all(|byte| byte.is_ascii_digit());

        self.uploads_at_once
            .parse::<u32>()
            .ok()
            .filter(|places| digits && *places >= 1)
            .and_then(|places| usize::try_from(places).ok())
    }

    /// Whether the application's own sign-in page, when one is named, is outside the admin. A
    /// page inside it would need a signed-in user, and a guest sent there would be sent on to it
    /// again without end.
    #[must_use]
    pub fn has_login_outside(&self) -> bool {
        let root = self.root();

        self.login.as_deref().is_none_or(|login| {
            login
                .strip_prefix(&root)
                .is_none_or(|rest| !rest.is_empty() && !rest.starts_with('/'))
        })
    }

    /// What becomes of someone who lost their password. A setting that is none of the three
    /// ([`has_plain_lost_password`](Self::has_plain_lost_password)) is read as nothing at all:
    /// the application doesn't start with one.
    #[must_use]
    pub fn lost_password(&self) -> LostPassword {
        match self.lost_password.as_deref() {
            None if self.login.is_none() => LostPassword::Own,
            Some("true") => LostPassword::Own,
            Some(page) if page_elsewhere(page, &self.root()) => LostPassword::Page(page.to_owned()),
            _ => LostPassword::Off,
        }
    }

    /// Whether [`lost_password`](Self::lost_password), when it is set, is `true`, `false`, a
    /// plain path on this site outside the admin, or a plain `https://` address.
    #[must_use]
    pub fn has_plain_lost_password(&self) -> bool {
        self.lost_password
            .as_deref()
            .is_none_or(|said| matches!(said, "true" | "false") || page_elsewhere(said, &self.root()))
    }

    /// Where a guest signs in: the application's own page when one is named, or the admin's.
    #[must_use]
    pub fn sign_in(&self) -> String {
        self.login.clone().unwrap_or_else(|| self.url("login"))
    }

    /// The admin's root, such as `/admin`.
    #[must_use]
    pub fn root(&self) -> String {
        format!("/{}", self.path)
    }

    /// A path inside the admin, such as `/admin/users` for `users`. For a link in a mail, which has to name the site as
    /// well, hand it to [`mail::whole_address`](crate::mail::whole_address).
    #[must_use]
    pub fn url(&self, path: &str) -> String {
        let path = path.trim_matches('/');
        if path.is_empty() {
            self.root()
        } else {
            format!("{}/{path}", self.root())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(path: &str, login: Option<&str>) -> AdminConfig {
        AdminConfig {
            path: path.to_owned(),
            name: "Test".to_owned(),
            logo: None,
            icon: None,
            color: None,
            footer: None,
            login: login.map(str::to_owned),
            cookie_sessions: false,
            confirm_password: true,
            unfiltered_html: true,
            uploads_at_once: "4".to_owned(),
            lost_password: None,
            networks_inside: String::new(),
            timezone: "UTC".to_owned(),
        }
    }

    #[test]
    fn a_lost_password_is_the_admins_own_the_applications_or_nobodys() {
        let read = |said: Option<&str>, login: Option<&str>| {
            let mut named = settings("admin", login);
            named.lost_password = said.map(str::to_owned);
            (named.has_plain_lost_password(), named.lost_password())
        };

        // Beside a sign-in page of the application's own, the admin's pages are there when asked for.
        assert_eq!(read(None, None), (true, LostPassword::Own));
        assert_eq!(read(None, Some("/login")), (true, LostPassword::Off));
        for login in [None, Some("/login")] {
            assert_eq!(read(Some("true"), login), (true, LostPassword::Own));
            assert_eq!(read(Some("false"), login), (true, LostPassword::Off));
            for page in [
                "/forgot-password",
                "/account/password/new",
                "/administrator/lost",
                "https://id.example.com/lost?app=site&x=1",
                "https://example.com",
            ] {
                assert_eq!(
                    read(Some(page), login),
                    (true, LostPassword::Page(page.to_owned())),
                    "{page}"
                );
            }
            for refused in [
                "",
                "yes",
                "TRUE",
                "forgot-password",
                "/",
                "//evil.example/x",
                "/a//b",
                "/a/../b",
                "/lost?x=1",
                "/admin",
                "/admin/login/lost-password",
                "http://example.com/lost",
                "https://",
                "https:///lost",
                "https://user@example.com/",
                "https://example.com/#x",
                "https://example.com/a b",
                "https://example.com/\\x",
                "https://example.com/\"onclick=x",
                "javascript:alert(1)",
                "data:text/html,x",
            ] {
                assert_eq!(read(Some(refused), login), (false, LostPassword::Off), "{refused:?}");
            }
        }
        let long = format!("/{}", "a".repeat(200));
        assert_eq!(read(Some(&long), None), (false, LostPassword::Off));
    }

    #[test]
    fn a_lost_password_set_to_nothing_is_nobodys_and_the_start_says_so() {
        for (env, off) in [
            (vec![], false),
            (vec![("ADMIN_LOST_PASSWORD", "")], true),
            (vec![("ADMIN_LOST_PASSWORD", "null")], true),
            (vec![("ADMIN_LOST_PASSWORD", "true")], false),
        ] {
            let mut named = settings("admin", None);
            let nothing = named.close_what_is_set_to_nothing(&Env::from_iter(env.clone()));
            assert_eq!(named.lost_password() == LostPassword::Off, off, "{env:?}");
            let said = named.said_of(&nothing);
            assert_eq!(said.len(), usize::from(off), "{said:?}");
            assert!(said.iter().all(|line| line.contains("ADMIN_LOST_PASSWORD")), "{said:?}");
            // The application's own code comes after, and stands.
            named.lost_password = Some("/forgot-password".to_owned());
            assert!(named.said_of(&nothing).is_empty());
        }
    }

    #[test]
    fn the_places_for_uploads_are_a_whole_number_from_one_up_in_digits() {
        let places = |said: &str| {
            let mut named = settings("admin", None);
            named.uploads_at_once = said.to_owned();
            named.uploads_at_once()
        };

        for (said, expected) in [
            ("1", 1),
            ("4", 4),
            ("250", 250),
            ("007", 7),
            ("4294967295", 4_294_967_295),
        ] {
            assert_eq!(places(said), Some(expected), "{said}");
        }
        for other in [
            "",
            "0",
            "00",
            "-1",
            "+4",
            " 4",
            "4 ",
            "4.0",
            "4,000",
            "1e2",
            "0x4",
            "four",
            "true",
            "null",
            "４",
            "4294967296",
            "99999999999999999999",
        ] {
            assert_eq!(places(other), None, "{other:?}");
        }
    }

    #[test]
    fn the_framework_says_which_variables_are_set() {
        // What `close_what_is_set_to_nothing` rests on, held against the framework the crate is
        // built with: a variable is named whatever its value, and no other variable is taken for it.
        assert!(says_names());
        for value in ["", "null", "true", "anything"] {
            assert!(names(
                &Env::from_iter([("ADMIN_UNFILTERED_HTML", value)]),
                "ADMIN_UNFILTERED_HTML"
            ));
        }
        for other in [
            "ADMIN_UNFILTERED_HTML_TOO",
            "XADMIN_UNFILTERED_HTML",
            "admin_unfiltered_html",
        ] {
            assert!(
                !names(&Env::from_iter([(other, "")]), "ADMIN_UNFILTERED_HTML"),
                "{other}"
            );
        }
    }

    #[test]
    fn a_switch_without_a_value_is_closed_when_the_framework_no_longer_says_which_are_set() {
        // Nothing is set: not told, that can't be told from set to nothing.
        let mut named = settings("admin", None);
        let nothing = named.close_without_a_value(&Env::default(), false);
        assert!(!named.unfiltered_html && named.confirm_password && !named.cookie_sessions);
        assert_eq!(named.lost_password(), LostPassword::Off);
        // Only what this changed is spoken of.
        let said = named.said_of(&nothing);
        assert_eq!(said.len(), 2, "{said:?}");
        assert!(
            said[0].contains("ADMIN_UNFILTERED_HTML") && said[0].contains("`false`"),
            "{}",
            said[0]
        );
        // Written out, each switch still means what it says.
        let mut named = settings("admin", None);
        let written = Env::from_iter([
            ("ADMIN_UNFILTERED_HTML", "true"),
            ("ADMIN_CONFIRM_PASSWORD", "false"),
            ("ADMIN_COOKIE_SESSIONS", "true"),
            ("ADMIN_LOST_PASSWORD", "true"),
        ]);
        named.lost_password = Some("true".to_owned());
        named.unfiltered_html = true;
        named.confirm_password = false;
        named.cookie_sessions = true;
        let nothing = named.close_without_a_value(&written, false);
        assert!(named.unfiltered_html && !named.confirm_password && named.cookie_sessions);
        assert!(named.said_of(&nothing).is_empty());
        // Told, a switch that isn't set keeps its default and one set to nothing is closed.
        let mut named = settings("admin", None);
        assert!(
            named
                .said_of(&named.clone().close_without_a_value(&Env::default(), true))
                .is_empty()
        );
        let nothing = named.close_without_a_value(&Env::from_iter([("ADMIN_UNFILTERED_HTML", "null")]), true);
        assert!(!named.unfiltered_html);
        assert_eq!(named.said_of(&nothing).len(), 1);
    }

    #[test]
    fn a_picture_is_a_file_on_this_site() {
        for here in [
            "/logo.svg",
            "/images/brand/logo-2x.png",
            "/a_b/icon.ico",
            "/v1.2/logo.svg",
        ] {
            let mut named = settings("admin", None);
            named.logo = Some(here.to_owned());
            named.icon = Some(here.to_owned());
            assert!(named.has_pictures_here(), "{here}");
        }
        let long = format!("/{}.svg", "a".repeat(200));
        for elsewhere in [
            "",
            "logo.svg",
            "//cdn.example/logo.svg",
            "https://cdn.example/logo.svg",
            "/\\cdn.example/logo.svg",
            "/images/../../logo.svg",
            "/images/./logo.svg",
            "/images//logo.svg",
            "/images/",
            "/logo.svg?x=1",
            "/logo.svg?x",
            "/logo.svg?",
            "/logo;x.svg",
            "/logo.svg&x",
            "/@cdn.example/logo.svg",
            "/logo:8080.svg",
            "/logo.svg#x",
            "/logo%2esvg",
            "/lo go.svg",
            "/logo.svg\" onerror=\"x",
            "data:image/svg+xml,x",
            "javascript:alert(1)",
            "/logo\n.svg",
            long.as_str(),
        ] {
            for which in 0..2 {
                let mut named = settings("admin", None);
                let picture = Some(elsewhere.to_owned());
                if which == 0 {
                    named.logo = picture
                } else {
                    named.icon = picture
                }
                assert!(!named.has_pictures_here(), "{elsewhere:?}");
            }
        }
    }

    #[test]
    fn a_colour_is_six_hexadecimal_digits() {
        for colour in ["#3858e9", "#FFFFFF", "#000000", "#aB09cd"] {
            let mut named = settings("admin", None);
            named.color = Some(colour.to_owned());
            assert!(named.has_plain_color(), "{colour}");
        }
        for other in [
            "",
            "3858e9",
            "#fff",
            "#3858e9ff",
            "#3858eg",
            "red",
            "#3858e9;background:url(//x)",
            "rgb(1,2,3)",
            "var(--x)",
            " #3858e9",
            "#3858e9 ",
            "#３８５８e9",
        ] {
            let mut named = settings("admin", None);
            named.color = Some(other.to_owned());
            assert!(!named.has_plain_color(), "{other:?}");
        }
    }

    #[test]
    fn the_footer_is_one_line_of_text() {
        let mut named = settings("admin", None);
        named.footer = Some("Made by Gloo <b>&</b> friends. ".to_owned());
        assert!(named.has_plain_footer());
        named.footer = Some(String::new());
        assert!(named.has_plain_footer(), "an empty line is no footer");
        for other in ["two\nlines", "a\ttab", "a\u{0}b", "a\u{9b}b"] {
            named.footer = Some(other.to_owned());
            assert!(!named.has_plain_footer(), "{other:?}");
        }
        named.footer = Some("é".repeat(200));
        assert!(named.has_plain_footer());
        named.footer = Some("é".repeat(201));
        assert!(!named.has_plain_footer());
    }

    #[test]
    fn the_path_is_made_of_plain_segments() {
        for plain in ["admin", "site/admin", "back-office", "a_b/c-d"] {
            assert!(settings(plain, None).has_plain_path(), "{plain}");
        }
        for refused in [
            "",
            "/admin",
            "admin/",
            "admin//x",
            "admin/{id}",
            "admin/*",
            "ad min",
            "../admin",
            "admin?x",
        ] {
            assert!(!settings(refused, None).has_plain_path(), "{refused}");
        }
    }

    #[test]
    fn the_path_stays_out_of_the_frameworks_own() {
        // `/vendor/admin/app.js` is the admin's own script: an admin there would answer for it.
        assert!(!settings("vendor", None).has_plain_path());
        assert!(!settings("vendor/admin", None).has_plain_path());
        assert!(settings("my/vendor", None).has_plain_path());
        assert!(settings("vendors", None).has_plain_path());
        // Spelled out here, and not read from the list: a name that falls out of the list fails.
        let reserved = ["vendor", "_workflow", "_laravel", "_inertia", "broadcasting", "storage"];
        assert_eq!(RESERVED, reserved);
        for reserved in reserved {
            assert!(!settings(reserved, None).has_plain_path(), "{reserved}");
            assert!(
                !settings(&format!("{reserved}/admin"), None).has_plain_path(),
                "{reserved}/admin"
            );
            // Deeper down, or as part of a longer name, it is nobody's but the application's.
            assert!(
                settings(&format!("site/{reserved}"), None).has_plain_path(),
                "site/{reserved}"
            );
            assert!(settings(&format!("{reserved}s"), None).has_plain_path(), "{reserved}s");
        }
        // The names are compared as they are written: these are other names.
        for other in ["Vendor", "_admin", "workflow", "laravel", "broadcast"] {
            assert!(settings(other, None).has_plain_path(), "{other}");
        }
    }

    #[test]
    fn the_applications_own_sign_in_is_a_plain_path_on_this_site() {
        assert!(settings("admin", None).has_plain_login());
        for plain in ["/login", "/account/sign-in"] {
            assert!(settings("admin", Some(plain)).has_plain_login(), "{plain}");
            assert_eq!(settings("admin", Some(plain)).sign_in(), plain);
        }
        for refused in [
            "login",
            "//evil.example",
            "https://evil.example/login",
            "/login?next=x",
            "/",
            "",
            "/a//b",
            "/a/../b",
        ] {
            assert!(!settings("admin", Some(refused)).has_plain_login(), "{refused}");
        }
        assert_eq!(settings("admin", None).sign_in(), "/admin/login");
    }

    #[test]
    fn the_applications_own_sign_in_is_outside_the_admin() {
        assert!(settings("admin", None).has_login_outside());
        for outside in ["/login", "/administrator", "/admin-login", "/account/admin"] {
            assert!(settings("admin", Some(outside)).has_login_outside(), "{outside}");
        }
        for inside in ["/admin", "/admin/login", "/admin/logout", "/admin/users/new"] {
            assert!(!settings("admin", Some(inside)).has_login_outside(), "{inside}");
        }
        assert!(!settings("site/admin", Some("/site/admin/login")).has_login_outside());
        assert!(settings("site/admin", Some("/site/login")).has_login_outside());
    }
}
