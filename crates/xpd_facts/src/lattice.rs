//! The values that a fact can take, and how the facts of several paths join.
//!
//! Every type here is a finite lattice whose bottom is "no value yet". Joining two facts keeps
//! only what both say, so a loop settles after a bounded number of rounds.

use std::collections::BTreeSet;
use std::sync::Arc;

use ruff_python_ast::name::Name;
use xpd_models::{Dtype, Library, Shape};

/// How many column names a fact lists before it stops telling columns apart.
const MAX_COLUMNS: usize = 64;

/// An answer that keeps "certainly not" apart from "not known".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Truth {
    /// No path has given an answer yet.
    Bottom,
    Yes,
    No,
    Unknown,
}

impl Truth {
    #[must_use]
    pub fn join(self, other: Self) -> Self {
        match (self, other) {
            (Self::Bottom, answer) | (answer, Self::Bottom) => answer,
            (first, second) if first == second => first,
            _ => Self::Unknown,
        }
    }

    pub fn is_yes(self) -> bool {
        self == Self::Yes
    }
}

/// What a value is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DomainFact {
    /// No value yet, while a loop is followed round.
    Bottom,
    Table(Arc<TableFact>),
    Array(ArrayFact),
    Estimator(EstimatorFact),
    Figure,
    /// A value that no modelled library made, such as an instance of a class of the project.
    Other,
    Unknown,
}

impl DomainFact {
    #[must_use]
    pub fn join(self, other: Self) -> Self {
        match (self, other) {
            (Self::Bottom, fact) | (fact, Self::Bottom) => fact,
            (first, second) if first == second => first,
            (Self::Table(first), Self::Table(second)) => first.join(&second).into(),
            (Self::Array(first), Self::Array(second)) => first.join(second).into(),
            (Self::Estimator(_), Self::Estimator(_)) => {
                Self::Estimator(EstimatorFact { class: None })
            }
            _ => Self::Unknown,
        }
    }

    pub fn table(&self) -> Option<&TableFact> {
        match self {
            Self::Table(table) => Some(table),
            _ => None,
        }
    }

    /// The array facts of the value. The default says nothing.
    pub fn array(&self) -> ArrayFact {
        match self {
            Self::Array(array) => *array,
            _ => ArrayFact::default(),
        }
    }

    /// The fact for a value of `library` that has the shape `shape`.
    pub(crate) fn of_shape(library: Library, shape: Shape) -> Self {
        match shape {
            Shape::Array => Self::Array(ArrayFact {
                array: true,
                sequence: true,
                ..ArrayFact::default()
            }),
            Shape::Estimator => Self::Estimator(EstimatorFact { class: None }),
            Shape::Figure => Self::Figure,
            Shape::Frame
            | Shape::Series
            | Shape::FrameOrSeries
            | Shape::Index
            | Shape::Grouped
            | Shape::Lazy => TableFact::new(library, shape).into(),
        }
    }

    /// The fact without what an unseen write to the value could change.
    #[must_use]
    pub(crate) fn after_unseen_code(self) -> Self {
        match self {
            Self::Table(table) => TableFact {
                columns: Columns::Unknown,
                keys: Vec::new(),
                ..Arc::unwrap_or_clone(table)
            }
            .into(),
            Self::Array(array) => ArrayFact {
                finite: false,
                ..array
            }
            .into(),
            fact => fact,
        }
    }
}

impl From<TableFact> for DomainFact {
    fn from(mut table: TableFact) -> Self {
        table.columns = table.columns.capped();
        table.keys.sort();
        table.keys.dedup();
        if table.says_nothing() {
            Self::Unknown
        } else {
            Self::Table(Arc::new(table))
        }
    }
}

impl From<ArrayFact> for DomainFact {
    fn from(array: ArrayFact) -> Self {
        if array == ArrayFact::default() {
            Self::Unknown
        } else {
            Self::Array(array)
        }
    }
}

/// A set of column names.
pub type Names = BTreeSet<Name>;

/// The columns of a table, as far as the code spells them out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Columns {
    /// Exactly these.
    Exact(Names),
    /// These, and maybe others.
    AtLeast(Names),
    Unknown,
}

impl Columns {
    fn join(&self, other: &Self) -> Self {
        match (self, other) {
            (Self::Exact(first), Self::Exact(second)) if first == second => self.clone(),
            (
                Self::Exact(first) | Self::AtLeast(first),
                Self::Exact(second) | Self::AtLeast(second),
            ) => {
                let common: Names = first.intersection(second).cloned().collect();
                if common.is_empty() {
                    Self::Unknown
                } else {
                    Self::AtLeast(common)
                }
            }
            _ => Self::Unknown,
        }
    }

    /// The columns after `name` is written.
    #[must_use]
    pub(crate) fn with(self, name: Name) -> Self {
        match self {
            Self::Exact(mut names) => {
                names.insert(name);
                Self::Exact(names)
            }
            Self::AtLeast(mut names) => {
                names.insert(name);
                Self::AtLeast(names)
            }
            Self::Unknown => Self::AtLeast(Names::from([name])),
        }
    }

    /// The columns after `dropped` are gone.
    #[must_use]
    pub(crate) fn without(self, dropped: &Names) -> Self {
        let keep = |names: Names| names.into_iter().filter(|name| !dropped.contains(name));
        match self {
            Self::Exact(names) => Self::Exact(keep(names).collect()),
            Self::AtLeast(names) => Self::AtLeast(keep(names).collect()),
            Self::Unknown => Self::Unknown,
        }
    }

    fn capped(self) -> Self {
        match self {
            Self::Exact(names) | Self::AtLeast(names) if names.len() > MAX_COLUMNS => Self::Unknown,
            Self::AtLeast(names) if names.is_empty() => Self::Unknown,
            columns => columns,
        }
    }
}

/// How much a unique key says about missing values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Strength {
    /// No two rows share a key that is present. Rows with a missing key may repeat.
    AmongPresentKeys,
    /// No two rows share a key, with missing keys counted as equal to each other.
    AllKeys,
}

/// Columns that no two rows of a table share.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Key {
    pub columns: Names,
    /// The library whose rules of equality the key was proven under.
    pub library: Library,
    pub strength: Strength,
}

impl Key {
    /// Whether this makes `columns` unique. A key stays unique when more columns join it.
    pub fn covers(&self, columns: &Names) -> bool {
        self.columns.is_subset(columns)
    }
}

/// The grouping that a `GroupBy` was made with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Grouping {
    pub key: Names,
    pub library: Library,
    /// Whether an aggregation keeps the key as columns, as `as_index=False` does.
    pub as_columns: bool,
}

/// What is known about a table or an object that comes from one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableFact {
    /// `None` when methods of a table were called on a value that is not proven to be one.
    pub shape: Option<Shape>,
    /// `None` when paths disagree about it, or when the value is not proven to be a table.
    pub library: Option<Library>,
    pub columns: Columns,
    pub keys: Vec<Key>,
    pub grouping: Option<Grouping>,
    /// The unique key that `reset_index` turns into columns.
    pub index_key: Option<Names>,
}

impl TableFact {
    pub(crate) fn new(library: Library, shape: Shape) -> Self {
        Self {
            shape: Some(shape),
            library: Some(library),
            ..Self::unproven()
        }
    }

    pub(crate) fn unproven() -> Self {
        Self {
            shape: None,
            library: None,
            columns: Columns::Unknown,
            keys: Vec::new(),
            grouping: None,
            index_key: None,
        }
    }

    fn says_nothing(&self) -> bool {
        *self == Self::unproven()
    }

    /// Whether the value is a pandas object with the shape `shape`, or with either shape when
    /// `shape` is [`Shape::FrameOrSeries`].
    pub fn is_pandas(&self, shape: Shape) -> bool {
        self.library == Some(Library::Pandas)
            && self.shape.is_some_and(|own| {
                own == shape
                    || (shape == Shape::FrameOrSeries
                        && matches!(own, Shape::Frame | Shape::Series))
            })
    }

    fn join(&self, other: &Self) -> Self {
        let library = self.library.filter(|_| self.library == other.library);
        let rows = |shape| {
            matches!(
                shape,
                Some(Shape::Frame | Shape::Series | Shape::FrameOrSeries)
            )
        };
        let shape = if library.is_none() {
            None
        } else if self.shape == other.shape {
            self.shape
        } else if rows(self.shape) && rows(other.shape) {
            Some(Shape::FrameOrSeries)
        } else {
            None
        };
        let keys = self
            .keys
            .iter()
            .filter_map(|key| {
                let same = other
                    .keys
                    .iter()
                    .find(|same| same.columns == key.columns && same.library == key.library)?;
                Some(Key {
                    strength: key.strength.min(same.strength),
                    ..key.clone()
                })
            })
            .collect();
        Self {
            shape,
            library: library.filter(|_| shape.is_some()),
            columns: self.columns.join(&other.columns),
            keys,
            grouping: (self.grouping.clone()).filter(|_| self.grouping == other.grouping),
            index_key: (self.index_key.clone()).filter(|_| self.index_key == other.index_key),
        }
    }
}

/// What is known about an array, a sequence or a number. Each field says less when it is false or
/// `None`, and never says "no".
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ArrayFact {
    pub array: bool,
    pub sequence: bool,
    pub dtype: Option<Dtype>,
    pub ndim: Option<u8>,
    pub finite: bool,
}

impl ArrayFact {
    /// A number that is not an array.
    pub(crate) fn scalar(dtype: Dtype, finite: bool) -> Self {
        Self {
            dtype: Some(dtype),
            ndim: Some(0),
            finite,
            ..Self::default()
        }
    }

    pub(crate) fn sequence() -> Self {
        Self {
            sequence: true,
            ..Self::default()
        }
    }

    fn join(self, other: Self) -> Self {
        Self {
            array: self.array && other.array,
            sequence: self.sequence && other.sequence,
            dtype: self.dtype.filter(|_| self.dtype == other.dtype),
            ndim: self.ndim.filter(|_| self.ndim == other.ndim),
            finite: self.finite && other.finite,
        }
    }

    /// Adds what `other` says about the same value, which wins when both name a dtype or `ndim`.
    pub(crate) fn and(self, other: Self) -> Self {
        Self {
            array: self.array || other.array,
            sequence: self.sequence || other.sequence,
            dtype: other.dtype.or(self.dtype),
            ndim: other.ndim.or(self.ndim),
            finite: self.finite || other.finite,
        }
    }
}

/// An instance of a class with a `fit` method.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EstimatorFact {
    /// The dotted path of the class, when every path agrees on it.
    pub class: Option<&'static str>,
}

/// Whether a value of the dtype `own` is one that `required` asks for.
pub(crate) fn dtype_satisfies(own: Dtype, required: Dtype) -> bool {
    match required {
        Dtype::Real => own != Dtype::Bool,
        Dtype::RealFloat => matches!(own, Dtype::RealFloat | Dtype::Float64),
        required => own == required,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(count: usize) -> Names {
        (0..count).map(|n| Name::new(format!("c{n}"))).collect()
    }

    fn frame(columns: Columns) -> TableFact {
        TableFact {
            columns,
            ..TableFact::new(Library::Pandas, Shape::Frame)
        }
    }

    fn facts() -> Vec<DomainFact> {
        let key = |strength| Key {
            columns: names(1),
            library: Library::Pandas,
            strength,
        };
        vec![
            DomainFact::Bottom,
            frame(Columns::Unknown).into(),
            frame(Columns::Exact(names(2))).into(),
            frame(Columns::AtLeast(names(3))).into(),
            TableFact {
                keys: vec![key(Strength::AllKeys)],
                ..frame(Columns::Unknown)
            }
            .into(),
            TableFact {
                keys: vec![key(Strength::AmongPresentKeys)],
                ..TableFact::unproven()
            }
            .into(),
            TableFact::new(Library::Pandas, Shape::Series).into(),
            TableFact::new(Library::Polars, Shape::Frame).into(),
            ArrayFact::scalar(Dtype::Int, true).into(),
            ArrayFact::sequence().into(),
            DomainFact::Estimator(EstimatorFact {
                class: Some("sklearn.svm.SVC"),
            }),
            DomainFact::Figure,
            DomainFact::Other,
            DomainFact::Unknown,
        ]
    }

    #[test]
    fn a_join_is_a_least_upper_bound() {
        let facts = facts();
        for a in &facts {
            assert_eq!(a.clone().join(a.clone()), *a);
            assert_eq!(a.clone().join(DomainFact::Bottom), *a);
            for b in &facts {
                let joined = a.clone().join(b.clone());
                assert_eq!(joined, b.clone().join(a.clone()), "{a:?} {b:?}");
                assert_eq!(joined.clone().join(a.clone()), joined, "{a:?} {b:?}");
                for c in &facts {
                    assert_eq!(
                        joined.clone().join(c.clone()),
                        a.clone().join(b.clone().join(c.clone())),
                        "{a:?} {b:?} {c:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn more_columns_than_the_cap_are_not_told_apart() {
        let at_cap = DomainFact::from(frame(Columns::Exact(names(MAX_COLUMNS))));
        assert_eq!(
            at_cap.table().unwrap().columns,
            Columns::Exact(names(MAX_COLUMNS))
        );
        for columns in [Columns::Exact, Columns::AtLeast] {
            let over = DomainFact::from(frame(columns(names(MAX_COLUMNS + 1))));
            assert_eq!(over, frame(Columns::Unknown).into());
        }
    }

    #[test]
    fn answers_that_differ_are_unknown() {
        assert_eq!(Truth::Bottom.join(Truth::Yes), Truth::Yes);
        assert_eq!(Truth::No.join(Truth::No), Truth::No);
        assert_eq!(Truth::Yes.join(Truth::No), Truth::Unknown);
    }
}
