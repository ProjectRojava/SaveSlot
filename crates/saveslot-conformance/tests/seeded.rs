//! The driver against a database shaped like a real one: the seeded PostgreSQL image in
//! `dev/seed` (see `dev/seed/README.md`). Needs `SAVESLOT_TEST_SEED_URL`; skips
//! without it. Everything here only reads (or is rolled back), so the data stays as built.

use std::sync::Arc;

use saveslot_conformance::{block_on, exec};
use saveslot_core::{
    ConnectionProfile, ExecResult, RowIdentity, Secret, StatementOutcome, dialect_for,
};
use saveslot_model::{DatabaseModel, Level, ModelIndex, drop_preview};
use saveslot_pg::{DriverRuntime, SessionHandle};

struct Seeded {
    rt: Arc<DriverRuntime>,
    profile: ConnectionProfile,
    password: Option<String>,
}

impl Seeded {
    fn from_env() -> Option<Self> {
        let Some(url) = std::env::var("SAVESLOT_TEST_SEED_URL")
            .ok()
            .filter(|u| !u.is_empty())
        else {
            eprintln!("SKIP: SAVESLOT_TEST_SEED_URL is not set");
            return None;
        };
        let (profile, password) = ConnectionProfile::from_url(&url).expect("the seed URL parses");
        Some(Self {
            rt: Arc::new(DriverRuntime::new(2).expect("the test runtime starts")),
            profile,
            password,
        })
    }

    fn connect(&self) -> SessionHandle {
        let password = self.password.clone().map(Secret::new);
        block_on(SessionHandle::connect(&self.rt, &self.profile, password)).expect("connect")
    }

    fn connect_as(&self, user: &str, password: &str) -> SessionHandle {
        let mut p = self.profile.clone();
        p.user = user.to_owned();
        let password = Some(Secret::new(password.to_owned()));
        block_on(SessionHandle::connect(&self.rt, &p, password)).expect("connect")
    }
}

fn count(s: &SessionHandle, sql: &str) -> String {
    let r = block_on(s.query(sql, 10)).unwrap_or_else(|e| panic!("{sql}: {e}"));
    r.rows[0][0].as_str().unwrap_or_default().to_owned()
}

fn sqlstate(r: &ExecResult) -> &str {
    match &r.outcome {
        StatementOutcome::Error(e) => &e.sqlstate,
        _ => "",
    }
}

#[test]
fn the_data_is_what_the_image_was_built_with() {
    let Some(db) = Seeded::from_env() else {
        return;
    };
    let s = db.connect();
    for (table, rows) in [
        ("shop.customer", "20000"),
        ("shop.orders", "100000"),
        ("shop.order_item", "249819"),
        ("shop.payment", "77866"),
        ("support.message", "30105"),
        ("analytics.event", "1000000"),
        ("legacy.import_rows", "5000"),
    ] {
        assert_eq!(
            count(&s, &format!("SELECT count(*) FROM {table}")),
            rows,
            "{table} (rebuild the image if the seed scripts changed)"
        );
    }
    assert_eq!(
        count(&s, "SELECT sum(line_total) FROM shop.order_item"),
        "127380377.97"
    );
}

#[test]
fn every_schema_loads_into_the_object_model_and_a_drop_preview_finds_dependents() {
    let Some(db) = Seeded::from_env() else {
        return;
    };
    let s = db.connect();
    let schemas = [
        "shop",
        "hr",
        "support",
        "analytics",
        "audit",
        "legacy",
        "demo",
    ];
    let model = DatabaseModel {
        name: db.profile.database.clone(),
        schemas: schemas
            .iter()
            .map(|n| block_on(s.introspect_schema(n, Level::Sources, 1)).expect(n))
            .collect(),
        shared: Vec::new(),
    };
    let dialect = dialect_for(db.profile.engine);
    let index = ModelIndex::build(&model, dialect);
    let product = model.schemas[0]
        .objects
        .iter()
        .find(|o| o.meta.name == "product")
        .expect("shop.product");
    let dependents = drop_preview(&model, &index, dialect, &product.meta.id);
    for name in ["active_product", "inventory", "order_item", "review"] {
        assert!(
            dependents.iter().any(|d| d.name == name),
            "{name} depends on shop.product: {dependents:?}"
        );
    }
}

#[test]
fn row_identity_decides_what_can_be_edited() {
    let Some(db) = Seeded::from_env() else {
        return;
    };
    let s = db.connect();
    let identity = |schema: &str, table: &str| {
        block_on(s.describe_table(&db.profile.database, schema, table))
            .expect(table)
            .row_identity
    };
    let columns = |c: &[&str]| c.iter().map(|c| (*c).to_owned()).collect::<Vec<_>>();
    assert_eq!(
        identity("shop", "order_item"),
        RowIdentity::PrimaryKey(columns(&["order_id", "line_no"]))
    );
    assert_eq!(
        identity("legacy", "country"),
        RowIdentity::UniqueNotNull(columns(&["iso2"]))
    );
    assert!(!identity("legacy", "import_rows").is_editable());
}

#[test]
fn a_big_table_is_read_in_bounded_pages_and_every_type_comes_through() {
    let Some(db) = Seeded::from_env() else {
        return;
    };
    let s = db.connect();
    let page = block_on(s.query(
        "SELECT * FROM (SELECT * FROM analytics.event) AS saveslot_t LIMIT 1001",
        1001,
    ))
    .expect("a page");
    assert_eq!(page.rows.len(), 1001);
    let zoo = block_on(s.query("SELECT * FROM demo.type_zoo ORDER BY id", 10)).expect("type zoo");
    assert_eq!(zoo.rows.len(), 4);
    let text = zoo
        .columns
        .iter()
        .position(|c| c.name == "c_text")
        .expect("c_text");
    let value = |row: usize| zoo.rows[row][text].as_str();
    assert!(value(1).is_some_and(|t| t.contains('🚀')));
    assert_eq!(value(2), None);
    assert_eq!(value(3).map(str::len), Some(1_000_000));
}

#[test]
fn a_limited_role_is_refused_and_sees_only_its_rows() {
    let Some(db) = Seeded::from_env() else {
        return;
    };
    let s = db.connect_as("seed_readonly", "readonly");
    assert_eq!(sqlstate(&exec(&s, "SELECT * FROM hr.employee")), "42501");
    assert_eq!(sqlstate(&exec(&s, "DELETE FROM shop.review")), "42501");
    assert_eq!(count(&s, "SELECT count(*) FROM support.ticket"), "3994");
}
