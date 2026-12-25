//! The secret in the link that sets a new password: who it is for, until when, and a signature.
//!
//! Nothing that opens an account is stored: not the link, and not a hash of it. The signature is
//! made with the application's key over the account as it is, its password's hash and its address
//! among it. So a link is good until its time is up or the account has another password or address,
//! whoever set it and by whatever way, and it can't be used twice: using it is setting a password.
//!
//! It is text of digits, dots and the letters a to f. Mail programs find the end of an address in a
//! plain text by themselves, and leave out a last `-` or `_`.

use hmac::{Hmac, KeyInit, Mac};
use laravel::crypt::Encrypter;
use laravel::time::ToSpan;
use sha2::Sha256;

use crate::user::AdminUser;

/// How long a link works, in hours.
pub(crate) const HOURS: i64 = 24;
/// The longest a key of a user is, in digits.
const MAX_ID: usize = 20;
/// The longest a moment is written, in digits of a second.
const MAX_END: usize = 12;
/// How long the signature is, in hexadecimal digits.
const SIGNATURE: usize = 64;

/// What each signature is made for, so that one made for one thing says nothing of another.
const LINK: &str = "a link that sets a password";
const ACCOUNT: &str = "the account a link was sent for";
const PASSWORD: &str = "a password that came by mail";

/// The keys of the application: the one it signs with, and the ones it had before, which it still
/// takes (`APP_PREVIOUS_KEYS`).
pub(crate) struct Keys(Encrypter);

impl Keys {
    /// # Errors
    ///
    /// Fails when the application has no key, or one it can't use.
    pub(crate) fn of_the_application() -> laravel::Result<Self> {
        Ok(Self(Encrypter::from_config(&laravel::config().app)?))
    }

    fn sign(&self, message: &str) -> String {
        use std::fmt::Write;

        let signature = mac(self.0.key(), message).finalize().into_bytes();
        let mut written = String::with_capacity(SIGNATURE);
        for byte in signature {
            // Writing into a `String` can't fail.
            let _ = write!(written, "{byte:02x}");
        }

        written
    }

    /// Whether `signature` is `message`'s under one of the keys. How long it takes says nothing of
    /// how much of it is right.
    fn signed(&self, message: &str, signature: &str) -> bool {
        let Some(signature) = bytes(signature) else {
            return false;
        };

        self.0.keys().fold(false, |found, key| {
            mac(key, message).verify_slice(&signature).is_ok() | found
        })
    }

    /// The secret of a link for `user` that is good until `end`, in seconds since 1970.
    pub(crate) fn link<U: AdminUser>(&self, user: &U, end: i64) -> String {
        let id = user.auth_id().to_string();
        let signature = self.sign(&about(user, end));

        format!("{id}.{end}.{signature}")
    }

    /// Whether `link` is one that was made for `user` as they are now, and its time isn't up.
    pub(crate) fn opens<U: AdminUser>(&self, link: &Link, user: Option<&U>) -> bool {
        // Somebody who isn't there is judged as long as somebody who is.
        let message = user.map_or_else(
            || message(LINK, &link.id, "", "", link.end),
            |user| about(user, link.end),
        );
        let signed = self.signed(&message, &link.signature);

        signed && user.is_some_and(|user| user.auth_id().to_string() == link.id) && now() < link.end
    }

    /// Stands for `user` with the address and the password they have: another text once one of the
    /// two is another, which is when every link that was sent before is dead.
    pub(crate) fn account<U: AdminUser>(&self, user: &U) -> String {
        self.sign(&message(
            ACCOUNT,
            &user.auth_id().to_string(),
            &user.admin_email(),
            hash(user),
            0,
        ))
    }

    /// Stands for the password `user` has.
    pub(crate) fn password<U: AdminUser>(&self, user: &U) -> String {
        self.sign(&message(PASSWORD, &user.auth_id().to_string(), "", hash(user), 0))
    }
}

/// A link's secret as it came back, taken apart. Nothing of it is believed yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Link {
    id: String,
    end: i64,
    signature: String,
}

impl Link {
    /// `None` for what no link looks like, however long it is.
    pub(crate) fn read(secret: &str) -> Option<Self> {
        // As the application writes a number, so that a link has one spelling.
        let digits = |text: &str, most: usize| {
            text.len() <= most
                && text.bytes().all(|byte| byte.is_ascii_digit())
                && !matches!(text.as_bytes(), [] | [b'0', _, ..])
        };
        let (id, rest) = secret.split_once('.')?;
        let (end, signature) = rest.split_once('.')?;
        if !digits(id, MAX_ID) || !digits(end, MAX_END) || signature.len() != SIGNATURE {
            return None;
        }

        Some(Self {
            id: id.to_owned(),
            end: end.parse().ok()?,
            signature: signature.to_owned(),
        })
    }

    /// The key of whom it says it is for, as text.
    pub(crate) fn id(&self) -> &str {
        &self.id
    }
}

fn now() -> i64 {
    laravel::now().timestamp().as_second()
}

/// When a link that is made now stops working, in seconds since 1970.
pub(crate) fn end() -> i64 {
    (laravel::now().timestamp() + HOURS.hours()).as_second()
}

fn hash<U: AdminUser>(user: &U) -> &str {
    user.auth_password().map_or("", |hash| hash.as_str())
}

fn about<U: AdminUser>(user: &U, end: i64) -> String {
    message(LINK, &user.auth_id().to_string(), &user.admin_email(), hash(user), end)
}

/// The parts as one text that no other parts make.
fn message(purpose: &str, id: &str, email: &str, hash: &str, end: i64) -> String {
    serde_json::json!([purpose, id, email, hash, end]).to_string()
}

fn mac(key: &[u8], message: &str) -> Hmac<Sha256> {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("HMAC takes a key of any length");
    mac.update(message.as_bytes());

    mac
}

/// The bytes that `text`, in small hexadecimal digits, stands for.
fn bytes(text: &str) -> Option<Vec<u8>> {
    let digit = |byte: &u8| match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        _ => None,
    };

    text.as_bytes()
        .chunks(2)
        .map(|pair| match pair {
            [high, low] => Some(digit(high)? << 4 | digit(low)?),
            _ => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_link_is_read_in_the_one_spelling_it_is_written_in() {
        let signature = "0123456789abcdef".repeat(4);
        let link = Link::read(&format!("17.1799999999.{signature}")).unwrap();
        assert_eq!((link.id(), link.end), ("17", 1_799_999_999));
        for other in [
            String::new(),
            "..".to_owned(),
            signature.clone(),
            format!("17.{signature}"),
            format!("017.1799999999.{signature}"),
            format!("17.01799999999.{signature}"),
            format!("-17.1799999999.{signature}"),
            format!("17.+1799999999.{signature}"),
            format!(" 17.1799999999.{signature}"),
            format!("17.1799999999.{signature} "),
            format!("17.1799999999.{}", &signature[1..]),
            format!("17.1799999999.{signature}0"),
            format!("{}.1799999999.{signature}", "1".repeat(MAX_ID + 1)),
            format!("17.{}.{signature}", "1".repeat(MAX_END + 1)),
            format!("\u{0661}7.1799999999.{signature}"),
        ] {
            assert_eq!(Link::read(&other), None, "{other}");
        }
    }

    #[test]
    fn a_signature_is_small_hexadecimal_digits() {
        assert_eq!(bytes("00ff1a"), Some(vec![0, 255, 26]));
        for other in ["0", "0g", "FF", "é", " 0"] {
            assert_eq!(bytes(other), None, "{other}");
        }
    }

    #[test]
    fn no_two_accounts_or_purposes_make_one_message() {
        let one = message(LINK, "1", "ada@example.test", "$2y$12$hash", 5);
        for other in [
            message(ACCOUNT, "1", "ada@example.test", "$2y$12$hash", 5),
            message(LINK, "11", "ada@example.test", "$2y$12$hash", 5),
            message(LINK, "1", "ada@example.test\",\"", "$2y$12$hash", 5),
            message(LINK, "1", "ada@example.test$2y$12$hash", "", 5),
            message(LINK, "1", "ada@example.test", "$2y$12$hash", 55),
        ] {
            assert_ne!(one, other);
        }
    }
}
