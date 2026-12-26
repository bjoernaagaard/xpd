//! What the libraries that xpd lints return, from one description under `models/`.
//!
//! This crate is layer 2. Its build script reads `models/*.toml`, adds the classes and functions
//! that `indexes/*.json` lists for a `[seed]`, and writes two outputs from the same names. The
//! first is the static tables that `xpd_facts` follows values with. The second is [`STUBS`], the
//! `.pyi` files that `ty` reads in place of the installed library. A stub holds only modelled
//! names, and every other name is `Any`, so a gap in a model is never an answer.

mod schema;

pub use schema::{
    ArrayTransfer, Class, Dtype, DtypeRule, Flag, Function, Library, Member, NdimRule, Returns,
    Shape,
};

mod generated {
    use crate::schema::{
        ArrayTransfer, Class, Dtype, DtypeRule, Flag, Function, Library, Member, NdimRule, Returns,
        Shape,
    };

    include!(concat!(env!("OUT_DIR"), "/tables.rs"));
}

pub use generated::{STUBS, sets};

/// The modelled function with the dotted path `name`.
pub fn function(name: &str) -> Option<&'static Function> {
    find(generated::FUNCTIONS, |entry| entry.name.cmp(name))
}

/// The modelled class with the dotted path `name`.
pub fn class(name: &str) -> Option<&'static Class> {
    find(generated::CLASSES, |entry| entry.name.cmp(name))
}

/// The method `name` of the values of `library` that have the shape `on`.
pub fn method(library: Library, on: Shape, name: &str) -> Option<&'static Member> {
    find(generated::METHODS, |entry| {
        (entry.library, entry.name, entry.on).cmp(&(library, name, on))
    })
}

/// The attribute `name` of the values of `library` that have the shape `on`.
pub fn attribute(library: Library, on: Shape, name: &str) -> Option<&'static Member> {
    find(generated::ATTRIBUTES, |entry| {
        (entry.library, entry.name, entry.on).cmp(&(library, name, on))
    })
}

/// What the function with the dotted path `name`, such as `numpy.linalg.inv`, makes. `slot` is the
/// place in the tuple that it returns.
pub fn array_function(name: &str, slot: Option<u8>) -> Option<&'static ArrayTransfer> {
    find(generated::ARRAY_FUNCTIONS, |entry| {
        (entry.name, entry.slot).cmp(&(name, slot))
    })
}

/// What the method `name` of an array makes.
pub fn array_method(name: &str) -> Option<&'static ArrayTransfer> {
    find(generated::ARRAY_METHODS, |entry| entry.name.cmp(name))
}

fn find<T>(table: &'static [T], order: impl Fn(&T) -> std::cmp::Ordering) -> Option<&'static T> {
    let index = table.binary_search_by(order).ok()?;
    table.get(index)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::path::Path;

    use super::*;

    #[test]
    fn a_lookup_finds_every_row() {
        for entry in generated::FUNCTIONS {
            assert_eq!(function(entry.name), Some(entry));
        }
        for entry in generated::CLASSES {
            assert_eq!(class(entry.name), Some(entry));
        }
        for entry in generated::METHODS {
            assert_eq!(method(entry.library, entry.on, entry.name), Some(entry));
        }
        for entry in generated::ATTRIBUTES {
            assert_eq!(attribute(entry.library, entry.on, entry.name), Some(entry));
        }
        for entry in generated::ARRAY_FUNCTIONS {
            assert_eq!(array_function(entry.name, entry.slot), Some(entry));
        }
        for entry in generated::ARRAY_METHODS {
            assert_eq!(array_method(entry.name), Some(entry));
        }
    }

    #[test]
    fn seeds_model_what_the_indexes_list() {
        for name in ["sklearn.linear_model.LinearRegression", "sklearn.svm.SVC"] {
            assert_eq!(class(name).map(|class| class.shape), Some(Shape::Estimator));
        }
        assert_eq!(
            function("plotly.express.bar").map(|function| function.returns),
            Some(Returns::Shape(Shape::Figure))
        );
    }

    #[test]
    fn modelled_members_exist_in_the_index_of_their_library() {
        let indexes = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../indexes");
        for (library, module) in [(Library::Pandas, "pandas"), (Library::Polars, "polars")] {
            let text = std::fs::read_to_string(indexes.join(format!("{module}.json"))).unwrap();
            let index: serde_json::Value = serde_json::from_str(&text).unwrap();
            let entries = index["entries"].as_array().unwrap();
            for modelled in generated::CLASSES.iter().filter(|c| c.library == library) {
                let members: BTreeSet<&str> = entries
                    .iter()
                    .filter(|entry| entry["name"] == modelled.name)
                    .flat_map(|entry| entry["members"].as_array().into_iter().flatten())
                    .filter_map(|member| member["name"].as_str())
                    .collect();
                if !matches!(modelled.shape, Shape::Frame | Shape::Series | Shape::Lazy) {
                    continue;
                }
                let absent: Vec<_> = generated::METHODS
                    .iter()
                    .filter(|member| member.library == library && member.on == modelled.shape)
                    .map(|member| member.name)
                    .filter(|name| !members.contains(name))
                    .collect();
                assert!(absent.is_empty(), "{} has no {absent:?}", modelled.name);
            }
        }
    }

    #[test]
    fn stubs_name_the_values_that_the_tables_know() {
        let stub = |path: &str| STUBS.iter().find(|(name, _)| *name == path).unwrap().1;
        let pandas = stub("pandas/__init__.pyi");
        assert!(
            pandas.contains("def crosstab(*args: Any, **kwargs: Any) -> pandas.DataFrame: ...")
        );
        assert!(pandas.contains("chunksize: None = ..., "));
        assert!(stub("sklearn/svm/__init__.pyi").contains("class SVC:"));
    }

    #[test]
    fn tagged_array_groups_populate_sorted_numpy_sets() {
        assert_eq!(sets::numpy::ELEMENTWISE.len(), 50);
        assert!(sets::numpy::ELEMENTWISE.contains(&"power"));
        assert!(sets::numpy::ELEMENTWISE.contains(&"clip"));
        assert!(sets::numpy::ELEMENTWISE.contains(&"sin"));
        assert_eq!(sets::numpy::PREDICATES.len(), 10);
        assert!(sets::numpy::PREDICATES.contains(&"isclose"));
        assert!(sets::numpy::PREDICATES.contains(&"logical_and"));
        assert!(sets::numpy::PREDICATES.contains(&"isnan"));
        let power = array_function("numpy.power", None).unwrap();
        assert_eq!(power.array, Flag::BothArguments);
        assert_eq!(power.ndim, NdimRule::BothArguments);
        assert_eq!(power.dtype, DtypeRule::BothArguments);
    }
}
