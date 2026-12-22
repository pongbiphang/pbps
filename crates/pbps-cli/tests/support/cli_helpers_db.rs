//! The helpers of `cli_helpers.rs` that need the database helpers of a PostgreSQL root (#3270).
use crate::{Demo, json_output, scalar, succeeds, text_of};

pub(crate) fn executed(connection: &str) -> i64 {
    scalar(
        connection,
        "SELECT CASE WHEN is_called THEN last_value ELSE 0 END FROM witness.executed",
    )
}

/// A project over the database as it stands, with its identities adopted.
pub(crate) fn adopt(name: &str, connection: &str) -> Demo {
    let d = Demo::new(name);
    succeeds(d.run(&["pull", "--db", connection]));
    d.commit();
    succeeds(d.run(&["baseline", "--db", connection, "--reason", "adopt"]));
    d
}

pub(crate) fn recorded(d: &Demo, connection: &str) -> usize {
    let listed = json_output(succeeds(
        d.run(&["state", "list", "--db", connection, "--format", "json"]),
    ));
    listed["data"]["entries"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["kind"] != "failed")
        .count()
}

/// The mappings a configuration holds in the catalog, in the engine's order.
pub(crate) fn mappings_of(db: &str, config: &str) -> String {
    text_of(
        db,
        &format!(
            "SELECT string_agg(tt.alias || '=' || d.dictname, ',' ORDER BY m.maptokentype, m.mapseqno) \
               FROM pg_ts_config_map m \
               JOIN pg_ts_dict d ON d.oid = m.mapdict \
               JOIN pg_ts_config c ON c.oid = m.mapcfg \
               JOIN ts_token_type(c.cfgparser) tt ON tt.tokid = m.maptokentype \
              WHERE c.cfgname = '{config}'"
        ),
    )
}
