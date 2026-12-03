use std::collections::{BTreeMap, BTreeSet};

use super::{Incarnation, ObjectKey, OwnerError, Recorded};

/// The property of an object that an input requires. Its shape can change
/// while its definition keeps the same identity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Facet {
    Definition,
    Shape,
}

/// One lifetime of a facet. Reusing a name or key does not keep this version live.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Version {
    pub object: ObjectKey,
    pub facet: Facet,
    pub incarnation: Incarnation,
}

/// An installed consumer keeps this exact input live until the binding ends.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Binding {
    pub consumer: Version,
    pub input: Version,
}

/// A step's exact version changes and the inputs it needs to execute them.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Lifetime {
    Starts(Version),
    Ends(Version),
    /// A point read before the operation's transition.
    Needs(Version),
    /// Installation after the operation's starts. The producer must prove
    /// the emitter's internal order when the operation supplies the input.
    Binds(Binding),
    Unbinds(Binding),
}

/// What a read established about an opening subject.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BindingRead<T> {
    /// No read was made, so the subject's presence and inputs are unknown.
    Unqueried,
    /// A completed read found that the subject does not exist.
    Absent,
    /// The subject exists and its complete result can be empty.
    Observed(T),
}

/// Why a required read failed to establish the subject's opening bindings.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum BindingReadError {
    #[error(transparent)]
    Owner(#[from] OwnerError),
    #[error("the opening read is incomplete: {detail}")]
    Incomplete {
        subject: Box<ObjectKey>,
        detail: String,
        /// The tables the subject's inputs may lie on. `None` claims nothing,
        /// so the subject may hold any input.
        within: Option<BTreeSet<Recorded>>,
    },
    #[error("the opening binding facts disagree")]
    Conflicting { subject: Box<ObjectKey> },
    /// The dialect states lifetimes but has no way to read opening bindings.
    /// An empty answer would claim no consumer holds anything.
    #[error("the dialect does not read opening bindings")]
    NotRead,
}

/// A complete opening read or its original failure.
pub type OpeningBindingRead = Result<BindingRead<BTreeSet<Binding>>, BindingReadError>;
/// Opening reads by consumer version, scoped to one analysis.
pub type OpeningBindings = BTreeMap<Version, OpeningBindingRead>;
