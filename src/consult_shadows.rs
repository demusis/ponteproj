//! The shadows of schema 23 over a library that could not be updated and is
//! read as it is (`desenho-fechamento-v4.md` §1.6, N3a1). `query_only`
//! refuses writes, not reads: without these, a read of a table or a column
//! only 23 has would fail with "no such column".
//!
//! They are generated, not written by hand: a new library of 23 is built in
//! memory and compared with the file. A table the file lacks gets an empty
//! `TEMP TABLE`; a table with columns missing gets a `TEMP VIEW` of the same
//! name over `main`, with each missing column as its default or as
//! [`CONSULT_DERIVED`] says. A name without a schema is looked for in `temp`
//! first, so the reads run unchanged. The order on every connection is: the
//! SQL functions, the shadows, `query_only` (which would refuse them).
use crate::storage::{Store, LIBRARY_SCHEMA};
use anyhow::{anyhow, Context, Result};
use rusqlite::Connection;
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::OnceLock;

/// A column whose value over an older library has its own rule: the table,
/// the column, the table of the file the rule reads (when it is missing the
/// value cannot be known and is empty, never made up) and the expression over
/// the row `t`.
const CONSULT_DERIVED: &[(&str, &str, Option<&str>, &str)] = &[
    ("trash", "uid", None, "NULL"),
    ("trash", "aliases", None, "''"),
    ("trash", "from_version", None, "NULL"),
    (
        "trash",
        "passage",
        Some("item_ident"),
        "legacy_passage(t.kind,coalesce((SELECT i.ident FROM main.item_ident i WHERE i.kind=t.kind AND i.row_id=t.item_id),'sem-ident:'||t.item_id),coalesce(t.deleted_at,''))",
    ),
];

/// Tables that get no shadow when the file lacks them: their content cannot
/// be made up. The identities of a library of 21 are the case: every read of
/// them asks first whether the library has them (`idents::has_idents`), and
/// an empty table would answer that it does, with nothing in it.
pub(crate) const FORA_DA_CONSULTA: &[&str] = &["current_pointer", "ident_state", "item_ident"];

#[derive(Clone)]
struct Column {
    name: String,
    kind: String,
    required: bool,
    default: Option<String>,
}

type Schema = BTreeMap<String, Vec<Column>>;

fn quoted(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// The tables of `main` and their columns.
fn schema_of(conn: &Connection) -> Result<Schema> {
    let names: Vec<String> = conn
        .prepare(r"SELECT name FROM main.sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite\_%' ESCAPE '\'")?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let mut schema = Schema::new();
    let mut columns = conn.prepare(
        "SELECT name,type,\"notnull\" AND pk=0,dflt_value FROM pragma_table_info(?1,'main')",
    )?;
    for name in names {
        let list = columns
            .query_map([&name], |r| {
                Ok(Column {
                    name: r.get(0)?,
                    kind: r.get(1)?,
                    required: r.get(2)?,
                    default: r.get(3)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        schema.insert(name, list);
    }
    Ok(schema)
}

/// The schema of a new library of this build, made by the same path that
/// creates one and kept once it worked (a failure is tried again). On a
/// thread of its own: nothing of the caller's (the failure hooks of the
/// tests are per thread) reaches it. A library in memory is never opened
/// for consulting, so this cannot come back here.
fn new_library() -> Result<&'static Schema> {
    static SCHEMA: OnceLock<Schema> = OnceLock::new();
    if let Some(schema) = SCHEMA.get() {
        return Ok(schema);
    }
    let made = std::thread::spawn(|| -> Result<Schema> {
        let store = Store::open_service(Path::new(":memory:"))?;
        schema_of(&store.conn)
    })
    .join()
    .map_err(|_| anyhow!("a montagem do acervo novo foi interrompida"))??;
    Ok(SCHEMA.get_or_init(|| made))
}

/// Makes the shadows on `conn`, which must already have `legacy_passage` and
/// not yet `query_only`. A library already at 23 gets none.
pub(crate) fn install(conn: &Connection) -> Result<()> {
    let version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
    if version >= LIBRARY_SCHEMA {
        return Ok(());
    }
    #[cfg(any(test, feature = "test-support"))]
    if let Some(fault) = crate::idents::hooks::BEFORE_SHADOWS.with(|h| h.borrow_mut().take()) {
        fault(Path::new(""))?;
    }
    let wanted = new_library()?;
    let have = schema_of(conn)?;
    for (table, columns) in wanted {
        let sql = match have.get(table) {
            None if FORA_DA_CONSULTA.contains(&table.as_str()) => continue,
            None => {
                let list: Vec<String> = columns
                    .iter()
                    .map(|c| format!("{} {}", quoted(&c.name), c.kind))
                    .collect();
                format!("CREATE TEMP TABLE {}({})", quoted(table), list.join(","))
            }
            Some(present) => {
                let has = |name: &str| present.iter().any(|c| c.name == name);
                if columns.iter().all(|c| has(&c.name)) {
                    continue;
                }
                let mut list = Vec::new();
                let mut covered = true;
                for column in columns {
                    let name = quoted(&column.name);
                    if has(&column.name) {
                        list.push(format!("t.{name} AS {name}"));
                        continue;
                    }
                    let derived = CONSULT_DERIVED
                        .iter()
                        .find(|(t, c, _, _)| t == table && *c == column.name);
                    let value = match (derived, &column.default) {
                        (Some((_, _, needs, expression)), _) => {
                            if needs.is_none_or(|needed| have.contains_key(needed)) {
                                (*expression).to_owned()
                            } else {
                                "''".to_owned()
                            }
                        }
                        (None, Some(default)) => default.clone(),
                        (None, None) if !column.required => "NULL".to_owned(),
                        (None, None) => {
                            covered = false;
                            break;
                        }
                    };
                    list.push(format!("({value}) AS {name}"));
                }
                // A required column with no value to give: no shadow (the
                // structural test asks for it to be declared).
                if !covered {
                    continue;
                }
                // Columns only the file has stay visible.
                for extra in present {
                    if !columns.iter().any(|c| c.name == extra.name) {
                        let name = quoted(&extra.name);
                        list.push(format!("t.{name} AS {name}"));
                    }
                }
                format!(
                    "CREATE TEMP VIEW {name} AS SELECT {} FROM main.{name} AS t",
                    list.join(","),
                    name = quoted(table)
                )
            }
        };
        conn.execute_batch(&sql)
            .with_context(|| format!("Não foi possível preparar a consulta de {table}."))?;
    }
    Ok(())
}
