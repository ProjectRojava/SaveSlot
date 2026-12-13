//! Routines, triggers, rules, policies, owners and privileges (Phase 14i): their DDL against
//! reviewed snapshots.

use saveslot_core::EngineKind;
use saveslot_model::{
    Body, DatabaseModel, GenericBody, Grant, ObjectKind, RoutineBody, TableBody, TriggerBody,
};

use super::super::DdlOptions;
use super::{assert_snapshot, column, model, object, render, run};

fn grant(grantee: &str, privilege: &str, column: Option<&str>, grantable: bool) -> Grant {
    Grant {
        grantee: grantee.into(),
        privilege: privilege.into(),
        grantable,
        column: column.map(str::to_owned),
    }
}

fn function(result: &str, added: u8) -> saveslot_model::Object {
    let mut o = object(
        "twice",
        ObjectKind::Function,
        Body::Routine(RoutineBody {
            arguments: "(x integer)".into(),
            argument_types: "integer".into(),
            returns: Some(result.into()),
            language: Some("sql".into()),
            source: Some(format!(
                "CREATE FUNCTION s.twice(x integer) RETURNS {result} LANGUAGE sql AS $$ SELECT x + \
                 {added} $$"
            )),
        }),
    );
    o.meta.owner = Some("app".into());
    o.meta.comment = Some("doubles".into());
    o.meta.grants = vec![grant("reader", "EXECUTE", None, false)];
    o
}

fn trigger(timing: &str, enabled: bool) -> saveslot_model::Object {
    object(
        "audit",
        ObjectKind::Trigger,
        Body::Trigger(TriggerBody {
            table: ("s".into(), "t".into()),
            timing: timing.into(),
            events: vec!["INSERT".into()],
            enabled,
            definition: Some(format!(
                "CREATE TRIGGER audit {timing} INSERT ON s.t FOR EACH ROW EXECUTE FUNCTION s.log()"
            )),
        }),
    )
}

fn attached(name: &str, kind: ObjectKind, source: &str) -> saveslot_model::Object {
    object(
        name,
        kind,
        Body::Generic(GenericBody {
            attrs: vec![("table".into(), "t".into())],
            source: Some(source.into()),
        }),
    )
}

fn table(forced: bool, grants: Vec<Grant>) -> saveslot_model::Object {
    let mut o = object(
        "t",
        ObjectKind::Table,
        Body::Table(TableBody {
            columns: vec![column("id", "integer")],
            row_security: true,
            force_row_security: forced,
            ..TableBody::default()
        }),
    );
    o.meta.grants = grants;
    o
}

fn everything(engine: EngineKind) -> DatabaseModel {
    let mut objects = vec![
        table(
            false,
            vec![
                grant("PUBLIC", "SELECT", None, false),
                grant("writer", "INSERT", None, true),
            ],
        ),
        function("integer", 1),
        trigger("BEFORE", true),
        attached(
            "mine",
            ObjectKind::Policy,
            "CREATE POLICY mine ON s.t USING (id > 0)",
        ),
    ];
    if engine == EngineKind::Postgres {
        objects.push(attached(
            "keep",
            ObjectKind::Rule,
            "CREATE RULE keep AS ON DELETE TO s.t DO INSTEAD NOTHING",
        ));
        objects[0]
            .meta
            .grants
            .push(grant("writer", "UPDATE", Some("id"), false));
    }
    let mut m = model(objects);
    m.schemas[0].grants = vec![grant("reader", "USAGE", None, false)];
    m
}

/// The body, the trigger's timing, the policy, forced row security and who may do what.
fn altered(engine: EngineKind) -> DatabaseModel {
    let mut m = everything(engine);
    for o in &mut m.schemas[0].objects {
        match o.meta.name.as_str() {
            "t" => {
                let kept = o.meta.grants.clone();
                *o = table(true, kept);
                o.meta.grants.retain(|g| g.grantee != "PUBLIC");
                o.meta.grants.push(grant("reader", "SELECT", None, false));
            }
            "twice" => {
                *o = function("integer", 2);
                o.meta.owner = Some("other".into());
                o.meta.grants = vec![grant("PUBLIC", "EXECUTE", None, false)];
                o.meta.comment = None;
            }
            "audit" => *o = trigger("AFTER", true),
            "mine" => {
                *o = attached(
                    "mine",
                    ObjectKind::Policy,
                    "CREATE POLICY mine ON s.t USING (id > 1)",
                );
            }
            _ => {}
        }
    }
    m.schemas[0].grants.clear();
    m
}

#[test]
fn the_ddl_of_routines_triggers_and_privileges_is_as_reviewed() {
    for (engine, name) in [
        (EngineKind::Postgres, "postgres"),
        (EngineKind::Cockroach, "cockroach"),
    ] {
        let full = everything(engine);
        let mut empty = model(Vec::new());
        empty.schemas.clear();
        let options = DdlOptions {
            owners: true,
            grants: true,
            ..DdlOptions::default()
        };
        let script = |from: &DatabaseModel, to: &DatabaseModel| {
            render(&run(engine, from, to, options).expect("script"))
        };
        assert_snapshot(&format!("code_create_{name}"), &script(&empty, &full));
        assert_snapshot(&format!("code_drop_{name}"), &script(&full, &empty));
        assert_snapshot(
            &format!("code_alter_{name}"),
            &script(&full, &altered(engine)),
        );
    }
}

/// `CREATE OR REPLACE` cannot change a result type: the function goes and comes back, and the
/// trigger that calls it with it.
#[test]
fn a_function_with_another_result_is_dropped_and_created_with_its_trigger() {
    let calls = |result: &str| {
        let mut log = function(result, 1);
        log.meta.name = "log".into();
        model(vec![table(false, Vec::new()), log, trigger("BEFORE", true)])
    };
    let script = run(
        EngineKind::Postgres,
        &calls("integer"),
        &calls("bigint"),
        DdlOptions::default(),
    )
    .expect("script");
    let order: Vec<&str> = script
        .iter()
        .filter_map(|s| {
            [
                "DROP TRIGGER",
                "DROP FUNCTION",
                "CREATE FUNCTION",
                "CREATE TRIGGER",
            ]
            .into_iter()
            .find(|start| s.sql.starts_with(start))
        })
        .collect();
    assert_eq!(
        order,
        [
            "DROP TRIGGER",
            "DROP FUNCTION",
            "CREATE FUNCTION",
            "CREATE TRIGGER"
        ],
        "{}",
        render(&script)
    );
}

#[test]
fn a_disabled_trigger_is_created_and_then_disabled() {
    let with = |enabled| model(vec![table(false, Vec::new()), trigger("BEFORE", enabled)]);
    let script = run(
        EngineKind::Postgres,
        &with(true),
        &with(false),
        DdlOptions::default(),
    )
    .expect("script");
    let text = render(&script);
    assert!(text.contains("DISABLE TRIGGER \"audit\""), "{text}");
    assert!(
        run(
            EngineKind::Cockroach,
            &with(true),
            &with(false),
            DdlOptions::default()
        )
        .is_err()
    );
}
