//! A column added NOT NULL with a DEFAULT, stated over the change (DEC-2798.48).
//!
//! The addition is a plan fact; what it costs depends on the server. An engine
//! that reads its edition warns on it, and a neutral default that has no
//! edition to read refuses it, so both ask this one function.

use crate::{Change, ColumnChange, ColumnName, TableName, ValueSource};

/// The column a change adds as NOT NULL with a DEFAULT: the addition that
/// rewrites every row on a server without online operations.
pub fn not_null_with_default(change: &Change) -> Option<(&TableName, &ColumnName)> {
    if let Change::Column(ColumnChange::AddColumn {
        table,
        name,
        column,
        ..
    }) = change
        && !column.nullable
        && (match &column.value_source {
            ValueSource::Default(_) => true,
            ValueSource::None
            | ValueSource::Identity(_)
            | ValueSource::Sequence(_)
            | ValueSource::Generated(_) => false,
        })
    {
        Some((table, name))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Column, Generated, TableChange};

    fn add(nullable: bool, source: ValueSource) -> Change {
        let mut column = Column::new("int".parse().unwrap());
        column.nullable = nullable;
        column.value_source = source;
        Change::Column(ColumnChange::AddColumn {
            uid: "c_a1b2c3".parse().unwrap(),
            table: "dbo.customer".parse().unwrap(),
            name: "score".into(),
            column: Box::new(column),
        })
    }

    #[test]
    fn only_a_not_null_column_with_a_default_is_named() {
        let change = add(false, ValueSource::Default("0".into()));
        let (table, name) = not_null_with_default(&change).expect("named");
        assert_eq!(
            (table.shown().to_string(), name.shown().to_string()),
            ("dbo.customer".into(), "score".into())
        );
        // Negative: nullable, or any other source of a value, rewrites no row.
        assert!(not_null_with_default(&add(true, ValueSource::Default("0".into()))).is_none());
        assert!(not_null_with_default(&add(false, ValueSource::None)).is_none());
        let generated = Generated {
            expression: "1".into(),
            stored: true,
        };
        assert!(not_null_with_default(&add(false, ValueSource::Generated(generated))).is_none());
    }

    #[test]
    fn a_change_that_is_not_a_column_addition_names_nothing() {
        let drop = Change::Table(TableChange::DropTable {
            uid: "t_aaaaaa".parse().unwrap(),
            name: "dbo.customer".parse().unwrap(),
            detach_from: None,
        });
        assert!(not_null_with_default(&drop).is_none());
    }
}
