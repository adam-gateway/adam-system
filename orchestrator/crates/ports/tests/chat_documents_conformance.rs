//! The in-memory `ChatDocuments` against its conformance cases.
#![allow(missing_docs)]

use orch_ports::memory::MemoryChatDocuments;

orch_ports::chat_documents_conformance!(MemoryChatDocuments::new);
