//! SQLite as the third engine pbps supports (#2950).
//!
//! SQLite is the C library applications run, not a server: a database is a
//! file or a private in-memory database, there is no schema namespace, no role
//! and no grant, constraints carry no names in the catalog, and about a third of
//! ordinary schema changes need the table to be rebuilt. This crate holds what
//! is specific to it, the way `pbps-pg` and `pbps-mssql` hold theirs, and it is
//! built before the engine is wired into the CLI (DEC-2950.1): a `Driver` or
//! `Conn` variant today would break every exhaustive `match` that route steps 4
//! to 6 of #2798 are still rewriting.
//!
//! # What is here
//!
//! This is item 1 of #2950's plan: the skeleton and the test harness. The
//! connection is `pbps_db::sqlite`, because the driver crate is named in one
//! file of the transport crate and nowhere else (ARCHITECTURE constraint 9).
//! Each later item fills one module:
//!
//! | Module | Item | Holds |
//! |---|---|---|
//! | [`dialect`] | 2 | `Sqlite`, the `Dialect` implementation, and the version floor as a value |
//! | [`ident`], [`lexis`], [`names`] | 2 | quoting and case, SQLite's own lexis, the case-collision check |
//! | [`validate`] | 2 | what is refused by name, and what is not built yet |
//! | `complete` | #3093 | where SQLite says a statement ends, ported |
//! | [`types`] | 2 | the type table, affinity, STRICT's types, what a type change costs |
//! | [`keywords`] | 2 | the words SQLite cannot take as a bare name |
//! | [`emit`], [`ordering`] | 3 | the SQL for the changes SQLite can make in place, and what the scheduler must know to order it |
//! | [`catalog`] | 4 | the reader: pragmas, then a tokenizer for what only the stored text holds |
//! | [`state`] | 5 | the ledger and the lock, as SQL |
//! | [`preflight`] | 6 | checks before a plan runs |
//! | [`rehearsal`], [`drop_requirements`] | 6 | the scratch a plan is rehearsed on, and what a statement does not check |
//! | [`rebuild`] | 8 | what a table rebuild could not restate, and what it asks of a database |
//! | `layout` | 8 | where a rebuild writes each part, so that the stored order stays |
//! | `stale` | #3171 | whether a kept trigger would still name what a plan removes, asked of a private database |
//!
//! The functions of those modules are synchronous and take a
//! `pbps_db::sqlite::Connection`; the wiring (item 7) runs them on a blocking
//! thread behind the async `Conn`.

use std::borrow::Cow;

use pbps_dialect::TransactionFraming;

pub mod catalog;
mod complete;
pub mod dialect;
pub mod drop_requirements;
pub mod emit;
pub mod engine;
pub mod ident;
pub mod keywords;
mod layout;
pub mod lexis;
pub mod names;
pub mod ordering;
mod pragma;
pub mod preflight;
mod reads;
pub mod rebuild;
pub mod rehearsal;
mod retype;
pub mod schema_edit;
mod stale;
pub mod state;
#[cfg(test)]
mod tests;
pub mod types;
pub mod validate;

pub use pbps_db::sqlite::Version;

/// The oldest SQLite a project targets unless it says otherwise: the first
/// release with `ALTER TABLE ... DROP COLUMN`. The library pbps links is at or
/// above it. The dialect takes the floor as a value (`dialect::Sqlite`); the
/// project field that sets it belongs to the wiring (item 7).
pub const DEFAULT_VERSION_FLOOR: Version = Version::new(3, 35, 0);

/// How an apply frames its transaction.
///
/// `BEGIN IMMEDIATE` takes the write lock at once, so a concurrent writer is
/// refused instead of failing at its first write, and the catalog read-back
/// and the changes share one transaction. A plain `BEGIN` is deferred: in
/// write-ahead mode a read that later tries to write after another connection
/// committed fails with `database is locked` and not with the stale read it
/// would otherwise have continued from.
pub const TRANSACTION: TransactionFraming = TransactionFraming {
    begin: Cow::Borrowed("BEGIN IMMEDIATE"),
    commit: Cow::Borrowed("COMMIT"),
    rollback: Cow::Borrowed("ROLLBACK"),
};

/// The framing of a read: a deferred transaction, which holds a snapshot and
/// takes no write lock. `TRANSACTION` takes the write lock at once, which an
/// apply wants and a read does not.
pub const READ: TransactionFraming = TransactionFraming {
    begin: Cow::Borrowed("BEGIN"),
    commit: Cow::Borrowed("COMMIT"),
    rollback: Cow::Borrowed("ROLLBACK"),
};
