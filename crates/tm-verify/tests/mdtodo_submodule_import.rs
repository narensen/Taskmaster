use std::collections::BTreeSet;
use std::path::Path;

use tm_core::{PagePlan, Plan};
use tm_verify::{ImportGraph, Owners, load_sources};

#[test]
fn mdtodo_r2_from_pkg_import_storage_has_no_cross_page_finding_against_app_init() {
    let fixture_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/mdtodo_r2");
    let sources = load_sources(&fixture_root).expect("load mdtodo_r2 fixture sources");
    let graph = ImportGraph::build(&sources, "");

    let plan = Plan {
        pages: vec![
            PagePlan {
                id: "app".into(),
                owned_glob: "mdtodo/__init__.py".into(),
                phase: 0,
                ..Default::default()
            },
            PagePlan {
                id: "storage".into(),
                owned_glob: "{mdtodo/storage.py,tests/test_storage.py}".into(),
                phase: 0,
                ..Default::default()
            },
        ],
        ..Default::default()
    };
    let owners = Owners::from_plan(&plan).expect("build owners from plan");
    assert_eq!(owners.owner("tests/test_storage.py").map(String::as_str), Some("storage"));
    assert_eq!(owners.owner("mdtodo/__init__.py").map(String::as_str), Some("app"));
    let findings = graph.cross_page_imports(&owners, &plan, &BTreeSet::new());
    assert!(
        findings.is_empty(),
        "expected no cross-page findings for `from mdtodo import storage`, got: {findings:?}"
    );
}
