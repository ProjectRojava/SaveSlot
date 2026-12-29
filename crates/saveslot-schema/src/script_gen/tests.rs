use saveslot_model::{Column, Constraint, ForeignRef, Grant, Level, ObjectId, ViewBody};

use super::*;

fn column(name: &str, default: Option<&str>) -> Column {
    Column {
        auto_increment: false,
        on_update: None,
        invisible: false,
        unsigned: false,
        ordinal: 1,
        name: name.into(),
        type_name: "integer".into(),
        nullable: default.is_none(),
        default: default.map(str::to_owned),
        identity: None,
        generated: None,
        hidden: false,
        collation: None,
        comment: Some("about it".into()),
    }
}

fn object(name: &str, kind: ObjectKind, body: Body) -> Object {
    let mut o = Object::named(ObjectId::path(["s", name]), name, kind, Level::Sources);
    o.body = body;
    o
}

fn schema() -> SchemaModel {
    let parent = object(
        "p",
        ObjectKind::Table,
        Body::Table(TableBody {
            columns: vec![column("id", Some("nextval('s.p_id_seq'::regclass)"))],
            ..TableBody::default()
        }),
    );
    let child = object(
        "c",
        ObjectKind::Table,
        Body::Table(TableBody {
            columns: vec![column("p", None)],
            constraints: vec![Constraint {
                name: "c_p_fkey".into(),
                kind: ConstraintKind::ForeignKey,
                columns: vec!["p".into()],
                definition: "FOREIGN KEY (p) REFERENCES s.p(id)".into(),
                foreign: Some(ForeignRef {
                    schema: "s".into(),
                    table: "p".into(),
                    columns: vec!["id".into()],
                    on_update: "NO ACTION".into(),
                    on_delete: "NO ACTION".into(),
                    match_full: false,
                }),
                deferrable: false,
                initially_deferred: false,
                validated: true,
                check_expr: None,
            }],
            ..TableBody::default()
        }),
    );
    let view = object(
        "v",
        ObjectKind::View,
        Body::View(ViewBody {
            definition: Some("SELECT id FROM s.p".into()),
            ..ViewBody::default()
        }),
    );
    SchemaModel {
        name: "s".into(),
        owner: None,
        grants: Vec::new(),
        level: Level::Sources,
        introspected_at: 0,
        fingerprint: None,
        objects: vec![child, parent, view],
        dependencies: Vec::new(),
        below: None,
    }
}

fn text(statements: &[SchemaStatement]) -> String {
    statements
        .iter()
        .map(|s| s.sql.split_whitespace().collect::<Vec<_>>().join(" "))
        .collect::<Vec<_>>()
        .join(";\n")
}

fn script(selection: Option<&Selection>, options: GenerateOptions) -> GeneratedScript {
    generate(EngineKind::Postgres, "db", &schema(), selection, &options).expect("generated")
}

#[test]
fn without_data_everything_is_in_dependency_order() {
    let out = script(None, GenerateOptions::default());
    let sql = text(&out.before);
    let at = |needle: &str| {
        sql.find(needle)
            .unwrap_or_else(|| panic!("{needle}: {sql}"))
    };
    assert!(at("CREATE SCHEMA") < at("CREATE TABLE"));
    assert!(at("CREATE TABLE \"s\".\"p\"") < at("FOREIGN KEY"));
    assert!(at("FOREIGN KEY") < at("CREATE VIEW"));
    assert!(out.after.is_empty() && out.tables.is_empty());
    assert!(!sql.contains("COMMENT ON"), "{sql}");
}

#[test]
fn data_goes_between_the_tables_and_what_would_get_in_its_way() {
    let out = script(
        None,
        GenerateOptions {
            data: DataStyle::Insert,
            comments: true,
            ..GenerateOptions::default()
        },
    );
    let (before, after) = (text(&out.before), text(&out.after));
    assert!(before.contains("CREATE TABLE"), "{before}");
    assert!(
        !before.contains("FOREIGN KEY") && !before.contains("CREATE VIEW"),
        "{before}"
    );
    assert!(after.contains("FOREIGN KEY"), "{after}");
    assert!(after.contains("CREATE VIEW"), "{after}");
    assert!(after.contains("setval"), "{after}");
    assert!(before.contains("COMMENT ON"), "{before}");
    // Parents are loaded first, though the model lists the child first.
    let tables: Vec<&str> = out.tables.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(tables, ["p", "c"]);
}

#[test]
fn drops_come_first_and_a_selection_leaves_the_rest_out() {
    let selection: Selection = [(ObjectKind::Table, "p".to_owned())].into_iter().collect();
    let out = script(
        Some(&selection),
        GenerateOptions {
            drops: true,
            if_not_exists: true,
            ..GenerateOptions::default()
        },
    );
    let sql = text(&out.before);
    assert!(sql.starts_with("DROP "), "{sql}");
    assert!(sql.contains("DROP TABLE IF EXISTS"), "{sql}");
    assert!(sql.contains("CREATE TABLE IF NOT EXISTS"), "{sql}");
    assert!(!sql.contains("\"c\"") && !sql.contains("\"v\""), "{sql}");
}

#[test]
fn owners_and_grants_are_written_only_when_asked() {
    let mut owned = schema();
    for o in &mut owned.objects {
        o.meta.owner = Some("alice".into());
        o.meta.grants = vec![Grant {
            grantee: "bob".into(),
            privilege: "SELECT".into(),
            grantable: false,
            column: None,
        }];
    }
    let run = |owners, grants| {
        let options = GenerateOptions {
            owners,
            grants,
            ..GenerateOptions::default()
        };
        let out = generate(EngineKind::Postgres, "db", &owned, None, &options).expect("generated");
        text(&out.before)
    };
    let plain = run(false, false);
    assert!(
        !plain.contains("alice") && !plain.contains("bob"),
        "{plain}"
    );
    let owners = run(true, false);
    assert!(owners.contains("OWNER TO \"alice\""), "{owners}");
    assert!(!owners.contains("GRANT"), "{owners}");
    let grants = run(false, true);
    assert!(
        grants.contains("GRANT SELECT") && grants.contains("\"bob\""),
        "{grants}"
    );
}
