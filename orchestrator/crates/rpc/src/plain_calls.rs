//! Calls that name no contract are answered with ids as text.
//!
//! A generated client names its contract in `Cratestack-Contract`, and the server then writes a `Uuid` as that contract
//! has it: 16 bytes, or text for an app from when the field was a `String`. An app may also make a call by its name with
//! plain values and no contract. In CBOR such a call would read 16 bytes since the ids are `Uuid`, and an app that is
//! installed reads the answer as JSON values, which hold no bytes.
//!
//! So a call without the header is given the one of the recorded contract that reads the most texts in the answer of its
//! op. The answer keeps its named members. A call that offers or sends a compact or a packed body is left alone: it is
//! made by a client that names its contract.
//!
//! What stays: a `Uuid` member that a later contract adds was never a text, so it is 16 bytes here too. A program that
//! calls by name must read both forms.

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use axum::extract::{Request, State};
use axum::http::header::{ACCEPT, CONTENT_TYPE};
use axum::http::{HeaderMap, HeaderName, HeaderValue};
use axum::middleware::Next;
use axum::response::Response;
use cratestack::ContractSelector;
use cratestack::compact::{CompactError, KeyNode, KeyTables};

const CONTRACT: HeaderName = HeaderName::from_static("cratestack-contract");

/// The media types of compact and packed bodies start with this.
const FRAMEWORK_TYPE: &str = "application/vnd.cratestack.";

/// The header value of each op whose answer an older contract reads with text ids.
pub(crate) type TextContracts = Arc<HashMap<String, HeaderValue>>;

/// The [`TextContracts`] of the schemas whose `KEY_TABLES` are given. Tables that cannot be read are left out and logged:
/// the router of that schema reads the same bytes.
pub(crate) fn text_contracts(tables: &[&[u8]]) -> TextContracts {
    let mut found = HashMap::new();
    for bytes in tables {
        if let Err(error) = add(&mut found, bytes) {
            tracing::error!(%error, "the key tables of a schema cannot be read: calls by name get ids as bytes");
        }
    }
    Arc::new(found)
}

fn add(found: &mut HashMap<String, HeaderValue>, bytes: &[u8]) -> Result<(), CompactError> {
    let tables = KeyTables::from_bytes(bytes)?;
    // the texts and members of the best contract of each op: of two with the same texts, the one that knows more members
    let mut best: HashMap<&str, (usize, usize)> = HashMap::new();
    for keys in &tables.ops {
        let size = size_of(&tables, &keys.response);
        if size.0 == 0 || best.get(keys.op.as_str()).is_some_and(|b| *b >= size) {
            continue;
        }
        let selector = ContractSelector::of(&keys.digest).to_header_value();
        if let Ok(value) = HeaderValue::from_str(&selector) {
            best.insert(&keys.op, size);
            found.insert(keys.op.clone(), value);
        }
    }
    Ok(())
}

/// How many texts and how many members the answer `root` reaches, each struct counted once.
fn size_of(tables: &KeyTables, root: &KeyNode) -> (usize, usize) {
    let (mut texts, mut members) = (0, 0);
    let (mut seen, mut open) = (BTreeSet::new(), vec![root]);
    while let Some(node) = open.pop() {
        match node {
            KeyNode::Opaque => {}
            KeyNode::Text => texts += 1,
            KeyNode::List(inner) | KeyNode::Page(inner) => open.push(inner),
            KeyNode::Struct(index) => {
                if !seen.insert(*index) {
                    continue;
                }
                let fields = usize::try_from(*index)
                    .ok()
                    .and_then(|index| tables.types.get(index))
                    .map_or(&[][..], |found| &found.fields);
                members += fields.len();
                open.extend(fields.iter().map(|(_, node)| node));
            }
        }
    }
    (texts, members)
}

fn names_framework_type(headers: &HeaderMap) -> bool {
    [ACCEPT, CONTENT_TYPE]
        .iter()
        .flat_map(|name| headers.get_all(name))
        .any(|value| {
            value.to_str().is_ok_and(|text| {
                text.split(',')
                    .any(|one| one.trim().to_ascii_lowercase().starts_with(FRAMEWORK_TYPE))
            })
        })
}

/// The layer: names the contract for a call that names none.
pub(crate) async fn name_the_contract(
    State(contracts): State<TextContracts>,
    mut request: Request,
    next: Next,
) -> Response {
    let op = request.uri().path().rsplit('/').next().unwrap_or_default();
    if let Some(value) = contracts.get(op).cloned()
        && !request.headers().contains_key(CONTRACT)
        && !names_framework_type(request.headers())
    {
        request.headers_mut().insert(CONTRACT, value);
    }
    next.run(request).await
}
