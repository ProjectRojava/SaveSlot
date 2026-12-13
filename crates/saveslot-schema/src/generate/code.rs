//! Routines, triggers, rules, policies, owners and privileges for a generated schema (Phase
//! 14i). Definitions are written by hand, so a server spells them differently when it reports
//! them back: compare two schemas as a server read them.

use proptest::prelude::*;
use saveslot_core::EngineKind;
use saveslot_model::{Body, GenericBody, Grant, ObjectKind, RoutineBody, SchemaModel, TriggerBody};

use super::{object, types};

/// The roles a server schema names; whoever creates the schema creates them first.
pub const ROLES: [&str; 2] = ["phase14_r1", "phase14_r2"];

/// Policy (command, permissive, limit), forced row security, a rule.
type PolicyPick = (Option<(u8, bool, u8)>, bool, bool);

#[derive(Debug, Clone)]
pub(super) struct CodePick {
    /// Per function: body constant, wider result, strict.
    functions: Vec<(u8, bool, bool)>,
    procedure: Option<u8>,
    trigger_function: Option<bool>,
    /// Per table: `(before, events)`.
    triggers: Vec<Option<(bool, u8)>>,
    /// Per table.
    policies: Vec<PolicyPick>,
    /// Which objects belong to the first role.
    owners: u16,
    /// Privileges handed out, by object position.
    grants: Vec<u8>,
}

pub(super) fn code_pick() -> impl Strategy<Value = CodePick> {
    (
        prop::collection::vec((0u8..3, any::<bool>(), any::<bool>()), 0..3),
        prop::option::of(0u8..3),
        prop::option::of(any::<bool>()),
        prop::collection::vec(prop::option::of((any::<bool>(), 1u8..8)), 6),
        prop::collection::vec(
            (
                prop::option::weighted(0.3, (0u8..3, any::<bool>(), 0u8..3)),
                prop::bool::weighted(0.15),
                prop::bool::weighted(0.15),
            ),
            6,
        ),
        any::<u16>(),
        prop::collection::vec(any::<u8>(), 8),
    )
        .prop_map(
            |(functions, procedure, trigger_function, triggers, policies, owners, grants)| {
                CodePick {
                    functions,
                    procedure,
                    trigger_function,
                    triggers,
                    policies,
                    owners,
                    grants,
                }
            },
        )
}

fn routine(args: &str, returns: Option<&str>, source: String) -> Body {
    Body::Routine(RoutineBody {
        arguments: format!("({args})"),
        argument_types: args
            .split(", ")
            .filter_map(|a| a.split_once(' ').map(|(_, t)| t))
            .collect::<Vec<_>>()
            .join(", "),
        returns: returns.map(str::to_owned),
        language: None,
        source: Some(source),
    })
}

pub(super) fn add(engine: EngineKind, schema: &mut SchemaModel, pick: &CodePick) {
    let name = schema.name.clone();
    let tables: Vec<String> = schema
        .objects
        .iter()
        .filter(|o| o.meta.kind == ObjectKind::Table && o.meta.name.starts_with('t'))
        .map(|o| o.meta.name.clone())
        .collect();
    let trigger = |table: &str, timing: &str, events: Vec<&str>, text: String| {
        object(
            &name,
            &format!("tr_{table}"),
            ObjectKind::Trigger,
            Body::Trigger(TriggerBody {
                table: (name.clone(), table.to_owned()),
                timing: timing.into(),
                events: events.into_iter().map(str::to_owned).collect(),
                enabled: true,
                definition: Some(text),
            }),
        )
    };
    if engine == EngineKind::Sqlite {
        for (table, picked) in tables.iter().zip(&pick.triggers) {
            let Some((before, events)) = *picked else {
                continue;
            };
            let timing = if before { "BEFORE" } else { "AFTER" };
            let event = ["INSERT", "UPDATE", "DELETE"][usize::from(events) % 3];
            let text = format!(
                "CREATE TRIGGER tr_{table} {timing} {event} ON {table} BEGIN SELECT {events}; END"
            );
            schema
                .objects
                .push(trigger(table, timing, vec![event], text));
        }
        return;
    }
    let integer = types(engine)[0];
    let args = format!("x {integer}");
    for (i, &(constant, wide, strict)) in pick.functions.iter().enumerate() {
        let function = format!("f{i}");
        let result = if wide { "bigint" } else { integer };
        let strict = if strict { " STRICT" } else { "" };
        let source = format!(
            "CREATE FUNCTION {function}({args}) RETURNS {result} LANGUAGE sql STABLE{strict} AS $$ \
             SELECT x + {constant} $$"
        );
        let body = routine(&args, Some(result), source);
        schema
            .objects
            .push(object(&name, &function, ObjectKind::Function, body));
    }
    if let Some(constant) = pick.procedure {
        let source = format!("CREATE PROCEDURE p0({args}) LANGUAGE sql AS $$ SELECT {constant} $$");
        let body = routine(&args, None, source);
        schema
            .objects
            .push(object(&name, "p0", ObjectKind::Procedure, body));
    }
    if let Some(variant) = pick.trigger_function {
        let extra = if variant {
            " IF false THEN RETURN NULL; END IF;"
        } else {
            ""
        };
        let source = format!(
            "CREATE FUNCTION tf() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN{extra} RETURN NEW; \
             END $$"
        );
        let body = routine("", Some("trigger"), source);
        schema
            .objects
            .push(object(&name, "tf", ObjectKind::Function, body));
    }
    for (table, picked) in tables.iter().zip(&pick.triggers) {
        let (Some((before, events)), Some(_)) = (*picked, pick.trigger_function) else {
            continue;
        };
        let timing = if before { "BEFORE" } else { "AFTER" };
        let events: Vec<&str> = [(1, "INSERT"), (2, "UPDATE"), (4, "DELETE")]
            .into_iter()
            .filter(|(bit, _)| events & bit != 0)
            .map(|(_, e)| e)
            .collect();
        let text = format!(
            "CREATE TRIGGER tr_{table} {timing} {} ON {table} FOR EACH ROW EXECUTE FUNCTION tf()",
            events.join(" OR ")
        );
        schema.objects.push(trigger(table, timing, events, text));
    }
    for (table, &(policy, forced, rule)) in tables.iter().zip(&pick.policies) {
        if let Some(o) = schema.objects.iter_mut().find(|o| o.meta.name == *table)
            && let Body::Table(t) = &mut o.body
        {
            t.row_security = policy.is_some() || forced;
            t.force_row_security = forced;
        }
        let attached = |kind, object_name: String, source: String| {
            let body = Body::Generic(GenericBody {
                attrs: vec![("table".into(), table.clone())],
                source: Some(source),
            });
            object(&name, &object_name, kind, body)
        };
        if let Some((command, permissive, limit)) = policy {
            let policy = format!("po_{table}");
            let mode = if permissive {
                "PERMISSIVE"
            } else {
                "RESTRICTIVE"
            };
            let command = ["ALL", "SELECT", "UPDATE"][usize::from(command) % 3];
            let source = format!(
                "CREATE POLICY {policy} ON {table} AS {mode} FOR {command} TO public USING (id > \
                 {limit})"
            );
            schema
                .objects
                .push(attached(ObjectKind::Policy, policy, source));
        }
        if rule && engine == EngineKind::Postgres {
            let rule = format!("ru_{table}");
            let source = format!("CREATE RULE {rule} AS ON DELETE TO {table} DO INSTEAD NOTHING");
            schema
                .objects
                .push(attached(ObjectKind::Rule, rule, source));
        }
    }
    privileges(engine, schema, pick);
}

fn grant(grantee: &str, privilege: &str, column: Option<&str>, grantable: bool) -> Grant {
    Grant {
        grantee: grantee.into(),
        privilege: privilege.into(),
        grantable,
        column: column.map(str::to_owned),
    }
}

/// Owners and grants. The first role may create in the schema, which CockroachDB asks of an owner.
fn privileges(engine: EngineKind, schema: &mut SchemaModel, pick: &CodePick) {
    let [first, second] = ROLES;
    schema.grants = vec![
        grant(first, "CREATE", None, false),
        grant(first, "USAGE", None, false),
    ];
    for (n, o) in schema.objects.iter_mut().enumerate() {
        let kind = o.meta.kind;
        // A partition and what hangs on a table are left to their parents.
        if o.meta.name.starts_with("p0_") {
            continue;
        }
        let owned = !matches!(
            kind,
            ObjectKind::Trigger | ObjectKind::Rule | ObjectKind::Policy | ObjectKind::Sequence
        );
        if owned && pick.owners & 1 != 0 && pick.owners & (1 << (n % 16)) != 0 {
            o.meta.owner = Some(first.to_owned());
        }
        let mask = pick.grants[n % pick.grants.len()];
        let other = if mask & 1 != 0 { second } else { "PUBLIC" };
        match kind {
            ObjectKind::Table | ObjectKind::View | ObjectKind::MaterializedView => {
                if mask & 2 != 0 {
                    o.meta.grants.push(grant(other, "SELECT", None, false));
                }
                if mask & 4 != 0 {
                    let option = mask & 8 != 0;
                    o.meta.grants.push(grant(second, "INSERT", None, option));
                }
                if mask & 16 != 0 && engine == EngineKind::Postgres && kind == ObjectKind::Table {
                    o.meta
                        .grants
                        .push(grant(second, "UPDATE", Some("id"), false));
                }
            }
            ObjectKind::Sequence if mask & 2 != 0 => {
                o.meta.grants.push(grant(other, "SELECT", None, false));
            }
            ObjectKind::Function | ObjectKind::Procedure => {
                // What a new routine has, unless it is taken away.
                if mask & 2 == 0 {
                    o.meta.grants.push(grant("PUBLIC", "EXECUTE", None, false));
                }
                if mask & 4 != 0 {
                    o.meta.grants.push(grant(second, "EXECUTE", None, false));
                }
            }
            ObjectKind::Type | ObjectKind::Domain => {
                if mask & 2 == 0 {
                    o.meta.grants.push(grant("PUBLIC", "USAGE", None, false));
                }
                if mask & 4 != 0 {
                    o.meta.grants.push(grant(second, "USAGE", None, false));
                }
            }
            _ => {}
        }
    }
}
