//! The table locks apply takes, and the right each one checks (DEC-3443.2).
//!
//! Every `LOCK TABLE` the emitter or the driver writes names its mode here,
//! and `doctor --plan` asks [`Mode::right`] of the same targets, which each
//! site computes once for both (`numbering_locks`, `detach_renames`,
//! `drop_requirements::lock_targets`, `rebuild::window_lock`,
//! `adoption::hold_locks`, `retained::held_lock`, the data-trigger guard's
//! `row_write`).

/// A table lock mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mode {
    AccessShare,
    RowExclusive,
    ShareUpdateExclusive,
    Share,
    ShareRowExclusive,
    AccessExclusive,
}

impl Mode {
    /// As `LOCK TABLE ... IN <mode> MODE` spells it.
    pub(crate) const fn sql(self) -> &'static str {
        match self {
            Self::AccessShare => "ACCESS SHARE",
            Self::RowExclusive => "ROW EXCLUSIVE",
            Self::ShareUpdateExclusive => "SHARE UPDATE EXCLUSIVE",
            Self::Share => "SHARE",
            Self::ShareRowExclusive => "SHARE ROW EXCLUSIVE",
            Self::AccessExclusive => "ACCESS EXCLUSIVE",
        }
    }

    /// The table privileges `LOCK TABLE` accepts for the mode, any one of
    /// them, as one privilege word that `has_table_privilege` and the
    /// default ACL read as "any of". Measured on 16 and 18 as a non-owner
    /// and as an owner that revoked its own privileges: a column privilege
    /// never counts, and a lock that recurses to partitions or inheritance
    /// children checks only the table it names. `MAINTAIN`, which also
    /// allows every mode from 17, is not asked: an owner holding only it is
    /// over-asked.
    pub(crate) const fn right(self) -> &'static str {
        match self {
            Self::AccessShare => "SELECT, INSERT, UPDATE, DELETE, TRUNCATE",
            Self::RowExclusive => "INSERT, UPDATE, DELETE, TRUNCATE",
            Self::ShareUpdateExclusive
            | Self::Share
            | Self::ShareRowExclusive
            | Self::AccessExclusive => "UPDATE, DELETE, TRUNCATE",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Mode;

    #[test]
    fn a_stronger_mode_never_asks_less_than_a_weaker_one() {
        let words = |m: Mode| m.right().split(", ").collect::<Vec<_>>();
        let order = [
            Mode::AccessShare,
            Mode::RowExclusive,
            Mode::ShareUpdateExclusive,
            Mode::Share,
            Mode::ShareRowExclusive,
            Mode::AccessExclusive,
        ];
        for pair in order.windows(2) {
            let (weaker, stronger) = (words(pair[0]), words(pair[1]));
            assert!(stronger.iter().all(|w| weaker.contains(w)), "{pair:?}");
        }
        // As measured on 16 and 18, `MAINTAIN` aside.
        assert_eq!(
            words(Mode::AccessShare),
            ["SELECT", "INSERT", "UPDATE", "DELETE", "TRUNCATE"]
        );
        assert_eq!(
            words(Mode::RowExclusive),
            ["INSERT", "UPDATE", "DELETE", "TRUNCATE"]
        );
        assert_eq!(
            words(Mode::ShareUpdateExclusive),
            ["UPDATE", "DELETE", "TRUNCATE"]
        );
        // Negative: `SELECT` allows only the weakest.
        assert!(!words(Mode::RowExclusive).contains(&"SELECT"));
        assert_eq!(
            Mode::ShareRowExclusive.right(),
            Mode::AccessExclusive.right()
        );
    }
}
