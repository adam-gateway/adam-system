//! The few structured fields (RFC 9651) a signed request holds: `Signature-Input`, `Signature` and `Content-Digest`.
//! Strict: what this does not know is no signature.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;

/// The most components one signature may cover.
const MAX_COMPONENTS: usize = 32;

/// The one member of `Signature-Input`.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Input {
    pub(crate) label: String,
    pub(crate) components: Vec<String>,
    params: Vec<(String, Param)>,
}

#[derive(Debug, PartialEq, Eq)]
enum Param {
    Number(i64),
    Text(String),
}

impl Input {
    pub(crate) fn number(&self, name: &str) -> Option<i64> {
        self.params.iter().find_map(|(n, value)| match value {
            Param::Number(number) if n == name => Some(*number),
            _ => None,
        })
    }

    pub(crate) fn text(&self, name: &str) -> Option<&str> {
        self.params.iter().find_map(|(n, value)| match value {
            Param::Text(text) if n == name => Some(text.as_str()),
            _ => None,
        })
    }

    pub(crate) fn has(&self, name: &str) -> bool {
        self.params.iter().any(|(n, _)| n == name)
    }

    /// The value as RFC 9421 signs it, serialised anew: a sender's spaces are not part of it.
    pub(crate) fn params_line(&self) -> String {
        let components: Vec<String> = self.components.iter().map(|c| quoted(c)).collect();
        let mut line = format!("({})", components.join(" "));
        for (name, value) in &self.params {
            line.push(';');
            line.push_str(name);
            line.push('=');
            match value {
                Param::Number(number) => line.push_str(&number.to_string()),
                Param::Text(text) => line.push_str(&quoted(text)),
            }
        }
        line
    }
}

fn quoted(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

struct Reader<'a>(&'a str);

impl<'a> Reader<'a> {
    fn spaces(&mut self) {
        self.0 = self.0.trim_start_matches(' ');
    }

    fn take(&mut self, token: char) -> Option<()> {
        self.0 = self.0.strip_prefix(token)?;
        Some(())
    }

    fn while_(&mut self, ok: impl Fn(u8) -> bool) -> &'a str {
        let end = self.0.bytes().position(|b| !ok(b)).unwrap_or(self.0.len());
        let (taken, rest) = self.0.split_at(end);
        self.0 = rest;
        taken
    }

    /// A key: a lower-case letter or `*`, then lower-case letters, digits and `_-.*`.
    fn key(&mut self) -> Option<String> {
        let first = *self.0.as_bytes().first()?;
        if !(first.is_ascii_lowercase() || first == b'*') {
            return None;
        }
        let key = self.while_(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-' | b'.' | b'*')
        });
        Some(key.to_owned())
    }

    fn string(&mut self) -> Option<String> {
        self.take('"')?;
        let mut out = String::new();
        let mut chars = self.0.char_indices();
        while let Some((at, c)) = chars.next() {
            match c {
                '"' => {
                    self.0 = &self.0[at + 1..];
                    return Some(out);
                }
                '\\' => match chars.next()? {
                    (_, escaped @ ('"' | '\\')) => out.push(escaped),
                    _ => return None,
                },
                ' '..='~' => out.push(c),
                _ => return None,
            }
        }
        None
    }

    fn bytes(&mut self) -> Option<Vec<u8>> {
        self.take(':')?;
        let text = self.while_(|b| b != b':');
        self.take(':')?;
        STANDARD.decode(text).ok()
    }

    fn end(&self) -> Option<()> {
        self.0.is_empty().then_some(())
    }
}

/// Reads `Signature-Input` with exactly one member. A component with parameters of its own (`;sf`, `;req`) is not read.
pub(crate) fn input(value: &str) -> Option<Input> {
    let mut r = Reader(value.trim_matches(' '));
    let label = r.key()?;
    r.take('=')?;
    r.take('(')?;
    let mut components: Vec<String> = Vec::new();
    loop {
        r.spaces();
        if r.take(')').is_some() {
            break;
        }
        let component = r.string()?;
        // between two components there is a space, and none is named twice
        let spaced = r.0.starts_with([' ', ')']);
        if !spaced || components.contains(&component) || components.len() == MAX_COMPONENTS {
            return None;
        }
        components.push(component);
    }
    let mut params: Vec<(String, Param)> = Vec::new();
    while r.take(';').is_some() {
        r.spaces();
        let name = r.key()?;
        r.take('=')?;
        let value = if r.0.starts_with('"') {
            Param::Text(r.string()?)
        } else {
            let digits = r.while_(|b| b.is_ascii_digit());
            // 15 digits, as a structured field has them, and no leading zero: one text for one number
            if digits.len() > 15 || (digits.len() > 1 && digits.starts_with('0')) {
                return None;
            }
            Param::Number(digits.parse().ok()?)
        };
        if params.iter().any(|(n, _)| n == &name) {
            return None;
        }
        params.push((name, value));
    }
    r.end()?;
    Some(Input {
        label,
        components,
        params,
    })
}

/// Reads `Signature` with exactly the member `label`.
pub(crate) fn signature(value: &str, label: &str) -> Option<Vec<u8>> {
    let mut r = Reader(value.trim_matches(' '));
    if r.key()? != label {
        return None;
    }
    r.take('=')?;
    let bytes = r.bytes()?;
    r.end()?;
    Some(bytes)
}

/// Reads `Content-Digest`: the algorithms and their digests.
pub(crate) fn digests(value: &str) -> Option<Vec<(String, Vec<u8>)>> {
    let mut r = Reader(value.trim_matches(' '));
    let mut out = Vec::new();
    loop {
        let name = r.key()?;
        r.take('=')?;
        out.push((name, r.bytes()?));
        r.spaces();
        if r.0.is_empty() {
            return Some(out);
        }
        r.take(',')?;
        r.spaces();
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn a_line_is_serialised_anew() {
        let read = input(r#"sig1=( "@method"  "@path" );created=5; keyid="a\"b""#).unwrap();
        assert_eq!(read.label, "sig1");
        assert_eq!(read.number("created"), Some(5));
        assert_eq!(read.text("keyid"), Some("a\"b"));
        assert_eq!(
            read.params_line(),
            r#"("@method" "@path");created=5;keyid="a\"b""#
        );
    }

    #[test]
    fn what_it_does_not_know_is_no_signature() {
        for bad in [
            "",
            "sig1",
            "sig1=()created=1",
            r#"sig1=("a""b")"#,
            r#"sig1=("a" "a")"#,
            r#"sig1=("a";sf)"#,
            r#"sig1=("a");created=1;created=2"#,
            r#"sig1=("a");created=-1"#,
            r#"sig1=("a");created=01"#,
            r#"sig1=("a");created"#,
            r#"sig1=("a"), sig2=("a")"#,
            r#"sig1=("é")"#,
            r#"sig1=("a"#,
            r#"Sig1=("a")"#,
        ] {
            assert_eq!(input(bad), None, "{bad}");
        }
        for bad in ["", "sig1=YQ==", "sig2=:YQ==:", "sig1=:YQ==:, sig2=:YQ==:"] {
            assert_eq!(signature(bad, "sig1"), None, "{bad}");
        }
        assert_eq!(signature("sig1=:YQ==:", "sig1"), Some(b"a".to_vec()));
    }

    #[test]
    fn a_digest_field_may_hold_several() {
        let read = digests("sha-256=:YQ==:, sha-512=:Yg==:").unwrap();
        assert_eq!(
            read,
            [
                ("sha-256".to_owned(), b"a".to_vec()),
                ("sha-512".to_owned(), b"b".to_vec())
            ]
        );
        for bad in ["", "sha-256", "sha-256=:YQ==:,", "sha-256=:YQ==: x"] {
            assert_eq!(digests(bad), None, "{bad}");
        }
    }
}
