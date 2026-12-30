//! The site's time zone, and what a time that somebody types in it names.

mod common;

use common::*;
use laravel::time::Timestamp;
use laravel::time::civil::DateTime;
use laravel::time::tz::TimeZone;
use otwdesign_admin::time_zone;

#[laravel::test]
async fn the_sites_zone_is_the_one_it_names_and_utc_without_one() -> laravel::Result<()> {
    for (set, zone) in [
        (None, "UTC"),
        (Some(""), "UTC"),
        (Some("Europe/Rome"), "Europe/Rome"),
        // However it is written, the name is the one a browser knows.
        (Some("america/new_york"), "America/New_York"),
    ] {
        let app = match set {
            Some(name) => bare().with_env("ADMIN_TIMEZONE", name),
            None => bare(),
        };
        let app = app.create();
        app.scope(async || {
            assert_eq!(time_zone().iana_name(), Some(zone), "{set:?}");

            Ok::<_, laravel::Error>(())
        })
        .await?;
    }

    Ok(())
}

#[laravel::test]
async fn a_zone_that_is_none_stops_the_application_from_starting() {
    for name in ["Mars/Olympus", "Rome", "+01:00", " "] {
        let booted = bare().with_env("ADMIN_TIMEZONE", name).create().boot().await;
        let said = booted.expect_err(name).to_string();
        assert!(said.contains("ADMIN_TIMEZONE") && said.contains(name), "{said}");
    }
}

/// The page works out by itself whether a typed time lies ahead, with the days on which the clocks change: the browser
/// tests hold it to this same table, minute by minute.
#[test]
fn a_typed_time_names_the_moment_that_the_page_takes_it_for() {
    let table: Vec<[String; 3]> = serde_json::from_str(include_str!("clock-changes.json")).unwrap();
    for [zone, typed, moment] in table {
        let there = DateTime::strptime("%Y-%m-%dT%H:%M", &typed).unwrap();
        let named = there
            .to_zoned_datetime(TimeZone::get(&zone).unwrap())
            .unwrap()
            .timestamp();
        assert_eq!(named, moment.parse::<Timestamp>().unwrap(), "{typed} in {zone}");
    }
}
