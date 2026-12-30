//! Whose something is that a copy of the application counts in memory: a turn, a place.

use std::fmt;

use laravel::db;

/// A person as this copy counts them. An application may run a request under another connection than its own
/// (`db::using_connection`), with a database for each customer say, and their number is somebody else's there.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct Whose {
    connection: String,
    person: String,
}

impl Whose {
    /// `person` in the database that this runs under.
    pub(crate) fn is(person: &str) -> Self {
        Self {
            connection: db::manager().default_connection_name(),
            person: person.to_owned(),
        }
    }
}

/// For the log: the number, and with it the connection where that isn't the application's own.
impl fmt::Display for Whose {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.connection != laravel::config().database.default {
            write!(formatter, "{}/", self.connection)?;
        }

        formatter.write_str(&self.person)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[laravel::test(app = crate::tests::application)]
    async fn a_number_is_somebody_else_at_another_database() {
        let ours = Whose::is("7");
        assert_eq!(ours, Whose::is("7"));
        assert_eq!(ours.to_string(), "7");

        let theirs = db::using_connection("customer", async { Whose::is("7") }).await;
        assert_ne!(ours, theirs);
        assert_eq!(theirs.to_string(), "customer/7");
    }

    #[laravel::test(app = crate::tests::application)]
    async fn somebody_elses_uploads_at_another_database_are_not_theirs() {
        let uploading = crate::registry::Uploading::default();
        let _held: Vec<_> = (0..crate::registry::UPLOADS_EACH)
            .map(|_| uploading.take("7", 10).expect("a place"))
            .collect();
        assert!(uploading.take("7", 10).is_none());

        let theirs = db::using_connection("customer", async { uploading.take("7", 10) }).await;
        assert!(theirs.is_some());
        drop(theirs);
        assert!(uploading.take("7", 10).is_none(), "what they gave back was theirs");
    }
}
