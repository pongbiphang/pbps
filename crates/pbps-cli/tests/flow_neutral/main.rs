//! Offline end-to-end flow tests whose scenarios are about no one engine
//! (#3270).
//!
//! That describes what they test, not what they run: `Demo` still writes
//! `dialect: mssql`. Some loop over both server dialects themselves; nothing
//! else here is run once per engine.

#[path = "../support/demo.rs"]
mod demo;
#[path = "../support/envelope_archives.rs"]
mod envelope_archives;
#[path = "../support/git_baselines.rs"]
mod git_baselines;
#[path = "../support/idtree.rs"]
mod idtree;
#[path = "../support/object_refs2469.rs"]
mod object_refs2469;
#[path = "../support/plan_outputs.rs"]
mod plan_outputs;

mod arguments;
mod connection;
mod identity;
mod offline_comparison_base;
mod output;
mod project;
mod saved_plans;
mod validate;

use std::path::PathBuf;
use std::process::{Command, Output};

use demo::{BIN, Demo, ONE_COLUMN, code, stderr, stdout};

/// A plan builder for the explain tests: two changes, three risk classes, one
/// table — enough that a summary and a grouped risk list have something to say.
pub(crate) fn risky_plan(d: &Demo) -> PathBuf {
    d.table(concat!(
        "table: dbo.customer\n",
        "columns:\n",
        "  id: {type: bigint, nullable: false}\n",
        "  pii: {type: nvarchar(50)}\n",
        "  code: {type: nvarchar(20)}\n",
        "primary_key: [id]\n"
    ));
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();
    d.table(concat!(
        "table: dbo.customer\n",
        "columns:\n",
        "  id: {type: bigint, nullable: false}\n",
        "  code: {type: nvarchar(10), nullable: false}\n",
        "primary_key: [id]\n"
    ));
    assert_eq!(
        code(&d.run(&["drop", "dbo.customer.pii", "--reason", "REG-1"])),
        0
    );
    let path = d.dir.join("plan.json");
    let o = d.run(&["plan", "--out", path.to_str().unwrap()]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    path
}
