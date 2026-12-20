//! Order from declared effects (#1776 slices S1b-i and S3, DEC-1954.1,
//! DEC-1956.1).
//!
//! `pbps_model::operation::effects` says what each operation creates,
//! removes, rewrites and requires. This module reads those facts four ways:
//!
//! - [`edges`]: the constraints the facts imply, from a resource index and
//!   never a scan over all pairs;
//! - [`schedule`]: Kahn's algorithm over edges, the one primitive that orders
//!   a plan from them (`settle`), and refuses a cycle by name;
//! - [`verify`]: a replay of operations over symbolic objects, from the
//!   baseline, which refuses a plan the facts contradict, and the settle check
//!   that the order given is the one the effect graph settles to;
//! - [`shadow`]: the two run beside every order in tests and debug builds;
//! - [`commute`]: a pair the facts call independent, and a second order that
//!   swaps it, for the live suites that check the facts against an engine.
//!
//! In a release build the effects order the resolver's plan and the connected
//! PostgreSQL handovers of an identity sequence's or detached clone's name
//! (DEC-1986.1, DEC-1558.1), and baseline binding releases (DEC-2228.1).
//! Generated-input releases also carry delayed inserts and their effect
//! consumers within the existing settlement (DEC-2174.1). A plan with an
//! extended annotation also settles by the creation edges of its own steps
//! beside its lines, so a line that reverses a fact is a cycle (DEC-2469.10).
//! Other callers, including computed-column releases, settle only their
//! stated constraints (DEC-1956.3). The resolver combines the effects,
//! name slots and its evidence (DEC-1968.2).

#![cfg_attr(
    not(feature = "test-fixtures"),
    doc = r#"
The emitter fixture constructor is absent from an ordinary external build:

```compile_fail
let _ = pbps_diff::order::singleton(
    pbps_model::PlannedChange::new(pbps_model::Change::Role(pbps_model::RoleChange::CreateRole {
        uid: "r_aaaaaa".parse().unwrap(),
        name: "reader".into(),
    })),
    pbps_model::PlanMode::Transactional,
    &pbps_dialect::MinimalDialect,
);
```
"#
)]

pub mod annotations;
pub(crate) mod boundaries;
pub mod catalog;
pub mod commute;
mod companions;
pub mod deployment;
pub mod edges;
pub mod expand;
pub mod finish;
pub mod generated;
pub(crate) mod last_column;
mod lifetime;
pub mod membership;
pub mod new_tables;
pub(crate) mod normalization;
pub mod parent_defaults;
pub(crate) mod part_comments;
mod plan;
pub mod rebuild;
pub mod release_inputs;
pub(crate) mod rename_order;
pub(crate) mod resolver_finish;
pub(crate) mod resolver_prepare;
pub mod resolver_remap;
mod rewrites;
pub(crate) mod roles;
pub mod row_security;
mod saved;
pub mod schedule;
pub mod scratch;
pub mod shadow;
pub mod slots;
pub mod verify;
pub mod writebacks;

pub use boundaries::catalog_tables as boundary_catalog_tables;
pub use edges::{Baseline, Because, Checks, Edge, Graph, Source, Unmet, graph};
pub use lifetime::LifetimeProblem;
#[cfg(any(test, feature = "test-fixtures"))]
pub use plan::singleton;
pub use plan::{
    Canonical, CanonicalPlan, Continuing, DiffPlan, Differ, Draft, OrderedPlan, PlanView,
    PlanningPlan, RouteState, propose, take,
};
pub use rewrites::{before_rewrites, catalog_requirements};
pub use roles::role_drops;
pub use saved::{
    AdmissionError, AdmittedPlan, ArtifactView, SealedPlan, admit, logical_changes,
    public_execution_decisions_match_their_modules, seal, validate_saved_plan,
};
pub use schedule::{Constraint, Refusal, Schedule, Settled};
pub use shadow::{
    Report, Shadowed, Unread, analyse, analyse_captured, analyse_with_catalog,
    analyse_with_membership,
};
pub use verify::{Violation, verify};

#[cfg(test)]
mod benchmark;
#[cfg(test)]
mod expand_tests;
#[cfg(test)]
mod payload_tests;
#[cfg(test)]
mod saved_tests;
#[cfg(test)]
mod schedule_tests;
#[cfg(test)]
mod slot_scan_tests;
#[cfg(test)]
mod slot_tests;
#[cfg(test)]
mod tests;

pub use companions::{
    PublicDecisions, settle_public_execution, split_moving_defaults, take_public_execution,
};
pub use normalization::{drop_parameter_changes_of_rebuilt_indexes, normalize};

pub use resolver_finish::reordered_operations;

pub(crate) use plan::differ;

#[cfg(test)]
pub(crate) mod rebuild_tests;

#[cfg(test)]
mod read_tests;
