use saveslot_core::Placement;
use saveslot_model::{Column, Index, TableBody};

use super::*;

fn schema() -> SchemaModel {
    let mut table = Object::named(
        ObjectId::path(["s", "t"]),
        "t",
        ObjectKind::Table,
        Level::Sources,
    );
    table.body = Body::Table(TableBody {
        columns: vec![Column {
            auto_increment: false,
            on_update: None,
            invisible: false,
            unsigned: false,
            ordinal: 1,
            name: "a".into(),
            type_name: "integer".into(),
            nullable: true,
            default: None,
            identity: None,
            generated: None,
            hidden: false,
            collation: None,
            comment: None,
        }],
        indexes: vec![Index {
            name: "t_a".into(),
            keys: vec![IndexKey {
                expr: "a".into(),
                ..IndexKey::default()
            }],
            method: "btree".into(),
            ..new_index()
        }],
        ..TableBody::default()
    });
    SchemaModel {
        name: "s".into(),
        owner: None,
        grants: Vec::new(),
        level: Level::Sources,
        introspected_at: 0,
        fingerprint: None,
        objects: vec![table],
        dependencies: Vec::new(),
        below: None,
    }
}

fn context() -> DraftContext {
    DraftContext {
        extensions: vec![("citext".into(), vec!["1.5".into(), "1.6".into()])],
        concurrent_index: true,
        fixed_indexed_types: false,
    }
}

fn new(kind: DraftKind) -> ObjectDraft {
    ObjectDraft::create(EngineKind::Postgres, "db", schema(), kind, context())
}

fn set(draft: &mut ObjectDraft, label: &str, value: &str) {
    let at = draft
        .fields()
        .iter()
        .position(|f| f.label == label)
        .unwrap_or_else(|| panic!("no field {label}"));
    draft.set(at, value);
}

fn sql_of(draft: &ObjectDraft) -> String {
    draft
        .statements()
        .expect("statements")
        .iter()
        .map(|s| s.sql.split_whitespace().collect::<Vec<_>>().join(" "))
        .collect::<Vec<_>>()
        .join(";\n")
}

/// A kind, its filled fields, and how its statement starts.
type Case = (
    DraftKind,
    &'static [(&'static str, &'static str)],
    &'static str,
);

#[test]
fn each_kind_writes_its_create_statement() {
    let cases: [Case; 7] = [
        (
            DraftKind::View,
            &[(NAME, "v"), (DEFINITION, "select a from s.t")],
            "VIEW",
        ),
        (
            DraftKind::MaterializedView,
            &[(NAME, "m"), (DEFINITION, "select 1 as a")],
            "MATERIALIZED VIEW",
        ),
        (
            DraftKind::Sequence,
            &[(NAME, "q"), (START, "5")],
            "SEQUENCE",
        ),
        (DraftKind::Extension, &[], "EXTENSION"),
        (DraftKind::Enum, &[(NAME, "e"), (LABELS, "a\nb")], "ENUM"),
        (
            DraftKind::Composite,
            &[(NAME, "c"), (ATTRIBUTES, "x integer\ny numeric(10, 2)")],
            "TYPE",
        ),
        (
            DraftKind::Domain,
            &[
                (NAME, "d"),
                (BASE_TYPE, "text"),
                (CHECKS, "d_len CHECK (length(VALUE) > 0)"),
            ],
            "DOMAIN",
        ),
    ];
    for (kind, values, expected) in cases {
        let mut draft = new(kind.clone());
        for (label, value) in values {
            set(&mut draft, label, value);
        }
        let sql = sql_of(&draft).to_uppercase();
        assert!(sql.contains("CREATE "), "{kind:?}: {sql}");
        assert!(sql.contains(expected), "{kind:?}: {sql}");
    }
}

#[test]
fn a_new_schema_is_created_with_its_owner() {
    let mut empty = schema();
    empty.name = String::new();
    empty.objects.clear();
    let mut draft = ObjectDraft::create(
        EngineKind::Postgres,
        "db",
        empty,
        DraftKind::Schema,
        context(),
    );
    set(&mut draft, NAME, "phase14");
    set(&mut draft, OWNER, "someone");
    let sql = sql_of(&draft);
    assert!(sql.contains("CREATE SCHEMA \"phase14\""), "{sql}");
    assert!(sql.contains("someone"), "{sql}");
}

#[test]
fn an_index_built_concurrently_runs_alone() {
    let mut draft = new(DraftKind::Index { table: "t".into() });
    set(&mut draft, KEYS, "a desc");
    set(&mut draft, CONCURRENTLY, "true");
    let statements = draft.statements().expect("statements");
    assert_eq!(statements.len(), 1);
    assert!(statements[0].sql.contains("CONCURRENTLY"), "{statements:?}");
    assert_eq!(statements[0].placement, Placement::Alone);
}

#[test]
fn changing_an_index_drops_and_creates_it_and_leaving_it_does_nothing() {
    let modify = || {
        ObjectDraft::modify(
            EngineKind::Postgres,
            "db",
            schema(),
            DraftKind::Index { table: "t".into() },
            "t_a",
            context(),
        )
        .expect("there")
    };
    assert_eq!(sql_of(&modify()), "");
    let mut draft = modify();
    set(&mut draft, UNIQUE, "true");
    // A locked name stays.
    set(&mut draft, NAME, "other");
    let sql = sql_of(&draft);
    assert!(sql.starts_with("DROP INDEX"), "{sql}");
    assert!(sql.contains("CREATE UNIQUE INDEX \"t_a\""), "{sql}");
}

#[test]
fn removing_a_value_says_when_the_server_cannot_convert_an_indexed_column() {
    let mut schema = schema();
    let mut mood = Object::named(
        ObjectId::path(["s", "mood"]),
        "mood",
        ObjectKind::Type,
        Level::Sources,
    );
    mood.body = Body::Type(TypeBody {
        shape: TypeShape::Enum(vec!["sad".into(), "ok".into()]),
        source: None,
    });
    schema.objects.push(mood);
    let Body::Table(t) = &mut schema.objects[0].body else {
        panic!("a table");
    };
    t.columns[0].type_name = "s.mood".into();
    let sql = |fixed_indexed_types| {
        let context = DraftContext {
            fixed_indexed_types,
            ..context()
        };
        let engine = EngineKind::Cockroach;
        let mut draft = ObjectDraft::modify(
            engine,
            "db",
            schema.clone(),
            DraftKind::Enum,
            "mood",
            context,
        )
        .expect("an enum");
        set(&mut draft, LABELS, "sad");
        draft.statements()
    };
    assert!(!sql(false).expect("a newer server").is_empty());
    let error = sql(true).expect_err("an older one").to_string();
    assert!(error.contains("t_a"), "{error}");
}

#[test]
fn a_query_must_be_one_query() {
    for bad in [
        "",
        "delete from t",
        "select 1; drop table t",
        "select 1) x; drop table t; select (1",
    ] {
        assert!(columns_probe(EngineKind::Postgres, bad).is_err(), "{bad}");
    }
    let probe = columns_probe(EngineKind::Postgres, "select 1 -- one\n;").expect("a query");
    assert!(probe.ends_with(") AS saveslot_t LIMIT 0"), "{probe}");
}

#[test]
fn picking_a_role_loads_it_and_only_its_changes_are_written() {
    let old = Role {
        name: "r".into(),
        login: true,
        ..Role::default()
    };
    let mut draft = RoleDraft::new(EngineKind::Postgres, vec![old]);
    assert!(draft.is_new());
    draft.set(0, "r");
    assert!(!draft.is_new() && draft.fields()[1].locked);
    assert_eq!(draft.statements().expect("written"), Vec::new());
    draft.set(4, "true");
    assert_eq!(
        draft.statements().expect("written")[0].sql,
        "ALTER ROLE \"r\" WITH CREATEDB"
    );
}

#[test]
fn a_role_has_no_password_and_alters_only_what_changed() {
    let old = Role {
        name: "r".into(),
        login: true,
        ..Role::default()
    };
    let new = Role {
        login: false,
        create_database: true,
        ..old.clone()
    };
    let sql = |old: Option<&Role>, new: &Role| {
        role_statements(EngineKind::Postgres, old, new)
            .expect("written")
            .into_iter()
            .map(|s| s.sql)
            .collect::<Vec<_>>()
    };
    assert_eq!(sql(None, &old), ["CREATE ROLE \"r\" WITH LOGIN"]);
    assert_eq!(
        sql(Some(&old), &new),
        ["ALTER ROLE \"r\" WITH NOLOGIN CREATEDB"]
    );
    assert_eq!(sql(Some(&old), &old), Vec::<String>::new());
    assert!(!sql(None, &new).concat().contains("PASSWORD"));
}

#[test]
fn a_role_form_writes_attributes_limits_memberships_and_a_masked_password() {
    let mut draft = RoleDraft::new(EngineKind::Postgres, Vec::new());
    let at = |d: &RoleDraft, label: &str| d.fields().iter().position(|f| f.label == label).unwrap();
    for (label, v) in [
        ("Name", "app"),
        ("Can log in", "true"),
        ("Can replicate", "true"),
        ("Connection limit", "5"),
        ("Valid until", "2030-01-01"),
        ("Member of", "readers, writers"),
        ("Password", "Sup3r secret!"),
    ] {
        let i = at(&draft, label);
        draft.set(i, v);
    }
    let sql: Vec<String> = draft
        .statements()
        .unwrap()
        .into_iter()
        .map(|s| s.sql)
        .collect();
    assert_eq!(
        sql,
        [
            "CREATE ROLE \"app\" WITH LOGIN REPLICATION CONNECTION LIMIT 5 VALID UNTIL '2030-01-01' PASSWORD '***'",
            "GRANT \"readers\" TO \"app\"",
            "GRANT \"writers\" TO \"app\"",
        ]
    );
    // No generated text that leaves the draft holds the password.
    assert!(!sql.concat().contains("secret"));
    assert_eq!(draft.password(), Some("Sup3r secret!"));
    assert!(!format!("{:?}", draft.statements().unwrap()).contains("Sup3r"));
}

#[test]
fn an_existing_role_changes_memberships_and_limits_only_where_they_differ() {
    let old = Role {
        name: "r".into(),
        login: true,
        member_of: vec!["a".into(), "b".into()],
        connection_limit: Some(3),
        ..Role::default()
    };
    let new = Role {
        member_of: vec!["b".into(), "c".into()],
        connection_limit: None,
        ..old.clone()
    };
    let sql: Vec<String> = role_statements(EngineKind::Postgres, Some(&old), &new)
        .unwrap()
        .into_iter()
        .map(|s| s.sql)
        .collect();
    assert_eq!(
        sql,
        [
            "ALTER ROLE \"r\" WITH CONNECTION LIMIT -1",
            "GRANT \"c\" TO \"r\"",
            "REVOKE \"a\" FROM \"r\""
        ]
    );
    assert!(
        role_statements(
            EngineKind::Cockroach,
            None,
            &Role {
                name: "x".into(),
                connection_limit: Some(1),
                ..Role::default()
            }
        )
        .is_err()
    );
    let bad = RoleDraft::new(EngineKind::Postgres, Vec::new());
    let _ = bad;
}

/// The role DDL as each dialect writes it, side by side, so a change to either shows up here.
#[test]
fn role_ddl_per_dialect_snapshots() {
    let role = Role {
        name: "app".into(),
        login: true,
        create_database: true,
        valid_until: Some("2030-01-01".into()),
        member_of: vec!["readers".into()],
        ..Role::default()
    };
    let sql = |e| -> Vec<String> {
        role_statements(e, None, &role)
            .unwrap()
            .into_iter()
            .map(|s| s.sql)
            .collect()
    };
    assert_eq!(
        sql(EngineKind::Postgres),
        [
            "CREATE ROLE \"app\" WITH LOGIN CREATEDB VALID UNTIL '2030-01-01'",
            "GRANT \"readers\" TO \"app\"",
        ]
    );
    assert_eq!(sql(EngineKind::Cockroach), sql(EngineKind::Postgres));
    let limited = Role {
        connection_limit: Some(2),
        ..role
    };
    assert!(
        role_statements(EngineKind::Postgres, None, &limited).unwrap()[0]
            .sql
            .contains("CONNECTION LIMIT 2")
    );
    assert!(role_statements(EngineKind::Cockroach, None, &limited).is_err());
}

fn mysql_sql(engine: EngineKind, old: Option<&Role>, new: &Role) -> Result<Vec<String>, String> {
    role_statements(engine, old, new)
        .map(|s| s.into_iter().map(|s| s.sql).collect())
        .map_err(|e| e.to_string())
}

#[test]
fn mysql_users_and_roles_are_created_altered_and_granted_with_a_masked_password() {
    let user = Role {
        name: "bob".into(),
        login: true,
        member_of: vec!["reader@%".into()],
        set_password: true,
        ..Role::default()
    };
    assert_eq!(
        mysql_sql(EngineKind::MySql, None, &user).unwrap(),
        [
            "CREATE USER 'bob'@'%' IDENTIFIED BY '***'",
            "GRANT 'reader'@'%' TO 'bob'@'%'",
        ]
    );
    assert!(MYSQL_PASSWORD_MASK.contains("'***'"));
    // A new account without a password would let anyone in.
    let bare = Role {
        set_password: false,
        ..user.clone()
    };
    assert!(mysql_sql(EngineKind::MySql, None, &bare).is_err());
    let role = Role {
        name: "r".into(),
        ..Role::default()
    };
    assert_eq!(
        mysql_sql(EngineKind::MySql, None, &role).unwrap(),
        ["CREATE ROLE 'r'@'%'"]
    );
    assert_eq!(
        mysql_sql(EngineKind::MariaDb, None, &role).unwrap(),
        ["CREATE ROLE 'r'"]
    );
    assert!(
        mysql_sql(
            EngineKind::MySql,
            None,
            &Role {
                set_password: true,
                ..role.clone()
            }
        )
        .is_err()
    );
    // An existing account: only what differs.
    let old = Role {
        name: "bob@%".into(),
        login: true,
        member_of: vec!["r@".into()],
        ..Role::default()
    };
    let same = old.clone();
    assert!(
        mysql_sql(EngineKind::MariaDb, Some(&old), &same)
            .unwrap()
            .is_empty()
    );
    let changed = Role {
        login: false,
        member_of: Vec::new(),
        set_password: true,
        ..old.clone()
    };
    assert_eq!(
        mysql_sql(EngineKind::MariaDb, Some(&old), &changed).unwrap(),
        [
            "ALTER USER 'bob'@'%' IDENTIFIED BY '***' ACCOUNT LOCK",
            "REVOKE 'r' FROM 'bob'@'%'",
        ]
    );
}

#[test]
fn the_mysql_form_has_only_what_an_account_has() {
    let mut draft = RoleDraft::new(EngineKind::MySql, Vec::new());
    let labels: Vec<&str> = draft.fields().iter().map(|f| f.label).collect();
    assert_eq!(
        labels,
        ["Role", "Name", "Can log in", "Member of", "Password"]
    );
    let at = |d: &RoleDraft, label: &str| d.fields().iter().position(|f| f.label == label).unwrap();
    let name = at(&draft, "Name");
    draft.set(name, "bob@localhost");
    let password = at(&draft, "Password");
    draft.set(password, "hunter2 '\\");
    let preview: Vec<String> = draft
        .statements()
        .unwrap()
        .into_iter()
        .map(|s| s.sql)
        .collect();
    assert_eq!(
        preview,
        ["CREATE USER 'bob'@'localhost' IDENTIFIED BY '***'"]
    );
    assert!(!preview.join("").contains("hunter2"));
}
