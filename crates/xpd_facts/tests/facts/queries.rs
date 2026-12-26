//! What an edit makes Salsa run again.

use std::ptr;
use std::sync::Arc;

use ruff_db::files::system_path_to_file;
use ruff_db::system::{SystemPath, TestSystem};
use ruff_python_ast::name::Name;
use xpd_db::{Environment, OverlaySystem};
use xpd_facts::{Export, definition_fact, exported_fact};
use xpd_models::Shape;
use xpd_python::{ProjectDatabase, Semantics};

const LOAD: &str = "/app/load.py";
const MAIN: &str = "/app/main.py";

/// The shape of `df` in the main file, and where Salsa keeps the answer. The place changes when
/// the query runs again, also when it then gives the same answer.
fn answer(db: &ProjectDatabase) -> (Option<Shape>, usize) {
    let semantics = Semantics::new(db, SystemPath::new(MAIN)).unwrap();
    let reaching = semantics.exported("df");
    let evidence = definition_fact(db, reaching.definitions[0]);
    let shape = evidence.fact.table().and_then(|table| table.shape);
    (shape, ptr::from_ref(evidence).addr())
}

#[test]
fn an_edit_that_keeps_an_export_stops_at_that_file() {
    let system = TestSystem::default();
    let load = "import pandas as pd\n\n\ndef orders():\n    return pd.DataFrame()\n";
    let main = "from load import orders\n\ndf = orders()\n";
    (system.memory_file_system())
        .write_files_all([(LOAD, load), (MAIN, main)])
        .unwrap();
    let system = OverlaySystem::new(Arc::new(system));
    let root = SystemPath::new("/app");
    let mut db = ProjectDatabase::new(system, root, Environment::default()).unwrap();
    let load_path = SystemPath::new(LOAD);
    let exported = |db: &ProjectDatabase| {
        let file = system_path_to_file(db, load_path).unwrap();
        let export = Export::new(db, file, Name::new("orders"));
        ptr::from_ref(exported_fact(db, export)).addr()
    };

    let (shape, place) = answer(&db);
    assert_eq!(shape, Some(Shape::Frame));
    let export = exported(&db);

    let same = load.replace("def orders():", "def orders():\n    count = 1");
    db.set_text(load_path, Some(&same)).unwrap();
    assert_eq!(answer(&db), (Some(Shape::Frame), place));
    assert_ne!(exported(&db), export);

    let other = load.replace("DataFrame", "Series");
    db.set_text(load_path, Some(&other)).unwrap();
    let (shape, moved) = answer(&db);
    assert_eq!(shape, Some(Shape::Series));
    assert_ne!(moved, place);
}
