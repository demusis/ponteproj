//! E2 skeleton (tests first): the registry of the content type of every BLOB
//! column.

/// What one BLOB column holds.
pub struct ContentEntry {
    pub table: &'static str,
    pub column: &'static str,
}

/// Every BLOB column of the schema.
pub const CONTENT_TYPES: &[ContentEntry] = &[];
