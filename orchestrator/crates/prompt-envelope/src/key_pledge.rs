//! The pledge of an API key (ADR 0141): the person's signed word that what the key asks for counts for them, up to a limit
//! a month and until a date.
//!
//! It is the envelope of a prompt ([`crate::envelope`]) with another payload, the deterministic CBOR array
//! `["key-pledge/v1", key, person, device, revision, end, monthly_limit, currency]`. The first four and the currency are
//! text strings, the numbers unsigned integers. `person` is the subject at the identity provider and `device` the id of
//! the device that signs. `end` is in whole seconds since the Unix epoch, the limit in millionths of the currency's unit.
//!
//! No signature is checked here. The model gateway checks it before it counts anything.

use crate::envelope::{Major, Reader, open};
use crate::pledge::PledgeError;
use crate::presence::{MAX_AGE_SECS, MAX_AHEAD_SECS};

/// The first member of a key pledge's payload.
pub const KEY_PLEDGE_TYPE: &str = "key-pledge/v1";

/// The longest statement, in base64url characters: the one the model gateway reads.
pub const MAX_KEY_STATEMENT_LEN: usize = 1024;
/// The longest a pledge runs: a key's longest life, and a day for the clocks.
const MAX_LIFE_SECS: u64 = 366 * 86_400;
/// The largest amount or revision: what a signed 64-bit column holds.
const MAX_NUMBER: u64 = i64::MAX as u64;
/// The longest subject or device id.
const MAX_ID_LEN: usize = 255;

/// What a key's pledge says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyPledge {
    /// The key's id, as signed: the caller compares it with the key it means.
    pub key: String,
    /// Who pays: the person's subject.
    pub person: String,
    /// The device that signed.
    pub device: String,
    /// Higher than every revision signed for the key before.
    pub revision: u64,
    /// The first second it no longer holds.
    pub end: u64,
    /// The most the key may use in a month, in millionths. Zero lets it use nothing.
    pub monthly_limit: u64,
    /// The currency's three capital letters.
    pub currency: String,
    /// When it was signed, whole seconds since the Unix epoch.
    pub iat: u64,
}

/// Reads `statement`, an envelope as base64url without padding, at `now` (whole seconds since the Unix epoch): the day it
/// is handed over, not the day it is used.
///
/// # Errors
/// [`PledgeError`].
pub fn read_key_pledge(statement: &str, now: u64) -> Result<KeyPledge, PledgeError> {
    if statement.len() > MAX_KEY_STATEMENT_LEN {
        return Err(PledgeError::Malformed);
    }
    let (iat, payload) = open(statement).ok_or(PledgeError::Malformed)?;
    let pledge = payload_of(&payload, iat).ok_or(PledgeError::Malformed)?;
    if iat.saturating_add(MAX_AGE_SECS) < now {
        return Err(PledgeError::Expired);
    }
    if iat > now.saturating_add(MAX_AHEAD_SECS) {
        return Err(PledgeError::Ahead);
    }
    Ok(pledge)
}

fn payload_of(payload: &[u8], iat: u64) -> Option<KeyPledge> {
    let mut r = Reader::new(payload);
    r.expect(Major::Array, 8)?;
    if r.text()? != KEY_PLEDGE_TYPE {
        return None;
    }
    let id = |r: &mut Reader<'_>| {
        r.text()
            .filter(|t| (1..=MAX_ID_LEN).contains(&t.len()) && !t.chars().any(char::is_control))
            .map(str::to_owned)
    };
    let number = |r: &mut Reader<'_>| r.unsigned().filter(|n| *n <= MAX_NUMBER);
    let pledge = KeyPledge {
        key: id(&mut r)?,
        person: id(&mut r)?,
        device: id(&mut r)?,
        revision: number(&mut r)?,
        end: number(&mut r)?,
        monthly_limit: number(&mut r)?,
        currency: r
            .text()
            .filter(|c| c.len() == 3 && c.bytes().all(|b| b.is_ascii_uppercase()))?
            .to_owned(),
        iat,
    };
    let revision = 1..=iat.saturating_add(MAX_AHEAD_SECS);
    let end = iat.saturating_add(1)..=iat.saturating_add(MAX_LIFE_SECS);
    (r.done() && revision.contains(&pledge.revision) && end.contains(&pledge.end)).then_some(pledge)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use base64::Engine as _;
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;

    use super::*;
    use crate::envelope::tests::{envelope, envelope_of, head};

    const NOW: u64 = 1_800_000_000;
    const DAY: u64 = 86_400;

    fn text(value: &str) -> Vec<u8> {
        let mut v = head(3, value.len() as u64);
        v.extend(value.as_bytes());
        v
    }

    fn number(n: u64) -> Vec<u8> {
        if let Ok(n) = u32::try_from(n) {
            return head(0, u64::from(n));
        }
        let mut v = vec![27];
        v.extend(n.to_be_bytes());
        v
    }

    fn payload(kind: &str, key: &str, numbers: [u64; 3], currency: &str) -> Vec<u8> {
        let mut v = head(4, 8);
        for t in [kind, key, "Ana-Sub", "dev-1"] {
            v.extend(text(t));
        }
        for n in numbers {
            v.extend(number(n));
        }
        v.extend(text(currency));
        v
    }

    fn signed(payload: &[u8]) -> String {
        URL_SAFE_NO_PAD.encode(envelope_of(NOW, payload))
    }

    const GOOD: [u64; 3] = [NOW, NOW + 90 * DAY, 5_000_000_000];

    #[test]
    fn a_pledge_reads_back() {
        let statement = signed(&payload(KEY_PLEDGE_TYPE, "key_a1", GOOD, "EUR"));
        assert_eq!(
            read_key_pledge(&statement, NOW).unwrap(),
            KeyPledge {
                key: "key_a1".to_owned(),
                person: "Ana-Sub".to_owned(),
                device: "dev-1".to_owned(),
                revision: NOW,
                end: NOW + 90 * DAY,
                monthly_limit: 5_000_000_000,
                currency: "EUR".to_owned(),
                iat: NOW,
            }
        );
    }

    #[test]
    fn it_is_handed_over_in_the_window_of_a_prompt() {
        let statement = signed(&payload(KEY_PLEDGE_TYPE, "key_a1", GOOD, "EUR"));
        assert!(read_key_pledge(&statement, NOW + MAX_AGE_SECS).is_ok());
        let late = read_key_pledge(&statement, NOW + MAX_AGE_SECS + 1);
        assert_eq!(late, Err(PledgeError::Expired));
        let early = read_key_pledge(&statement, NOW - MAX_AHEAD_SECS - 1);
        assert_eq!(early, Err(PledgeError::Ahead));
    }

    #[test]
    fn neither_a_prompt_nor_another_pledge_is_one() {
        let prompt = URL_SAFE_NO_PAD.encode(envelope(NOW));
        assert_eq!(read_key_pledge(&prompt, NOW), Err(PledgeError::Malformed));
        let statement = signed(&payload(KEY_PLEDGE_TYPE, "key_a1", GOOD, "EUR"));
        assert_eq!(crate::envelope::parse(&statement), None);
        assert!(crate::pledge::read_pledge(&statement, NOW).is_err());
    }

    #[test]
    fn anything_else_is_malformed() {
        let mut trailing = payload(KEY_PLEDGE_TYPE, "key_a1", GOOD, "EUR");
        trailing.push(0);
        let [revision, end, limit] = GOOD;
        for bad in [
            payload("key-pledge/v2", "key_a1", GOOD, "EUR"),
            payload(KEY_PLEDGE_TYPE, "", GOOD, "EUR"),
            payload(KEY_PLEDGE_TYPE, "key_a1", GOOD, "eur"),
            payload(KEY_PLEDGE_TYPE, "key_a1", [0, end, limit], "EUR"),
            payload(KEY_PLEDGE_TYPE, "key_a1", [NOW + 61, end, limit], "EUR"),
            payload(KEY_PLEDGE_TYPE, "key_a1", [revision, NOW, limit], "EUR"),
            payload(
                KEY_PLEDGE_TYPE,
                "key_a1",
                [revision, NOW + 367 * DAY, limit],
                "EUR",
            ),
            payload(KEY_PLEDGE_TYPE, "key_a1", [revision, end, u64::MAX], "EUR"),
            trailing,
            Vec::new(),
        ] {
            assert_eq!(
                read_key_pledge(&signed(&bad), NOW),
                Err(PledgeError::Malformed)
            );
        }
        let long = "A".repeat(MAX_KEY_STATEMENT_LEN + 1);
        assert_eq!(read_key_pledge(&long, NOW), Err(PledgeError::Malformed));
    }
}
