//! Spike S13 (ADR-019), kept as a test: random DDL against every engine, checking the schema
//! fingerprint against the introspected model.
//!
//! The contract: **no false negatives** — whenever the model (at `Sources`, everything the
//! explorer shows) changes, the fingerprint must change. A fingerprint that changes while the
//! model stays the same (a false positive) only costs a re-read, so it is counted and reported,
//! not failed.
//!
//! Operations are seeded (`SAVESLOT_FP_SEED`, default fixed) so a failure reproduces; the run
//! length is `SAVESLOT_FP_OPS` (default 200; 60 on CockroachDB, where each DDL statement and each
//! introspection takes about a second, so 200 operations run for five minutes).

use saveslot_conformance::{MYSQL_FAMILY, Target, block_on, exec, ok, targets};
use saveslot_core::{EngineKind, StatementOutcome};
use saveslot_model::{Body, Level, ObjectKind, SchemaModel};
use saveslot_pg::SessionHandle;

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        // xorshift64*: enough randomness for choosing operations.
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
}

fn env_u64(name: &str, default: u64) -> u64 {
    std::env::var(name)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

/// The model without what always differs between two reads.
fn normalized(mut m: SchemaModel) -> SchemaModel {
    m.introspected_at = 0;
    m.fingerprint = None;
    for o in &mut m.objects {
        o.meta.introspected_at = 0;
    }
    m
}

/// A statement for a random operation on the current model, or `None` when it has no target.
fn random_op(
    t: &Target,
    schema: &str,
    m: &SchemaModel,
    rng: &mut Rng,
    step: usize,
) -> Option<String> {
    let sqlite = t.engine == EngineKind::Sqlite;
    let mysql = MYSQL_FAMILY.contains(&t.engine);
    let q = |name: &str| {
        if sqlite {
            name.to_owned()
        } else {
            format!("{schema}.{name}")
        }
    };
    let tables: Vec<_> = m
        .objects
        .iter()
        .filter(|o| o.meta.kind == ObjectKind::Table)
        .collect();
    let views: Vec<_> = m
        .objects
        .iter()
        .filter(|o| o.meta.kind == ObjectKind::View)
        .collect();
    let table = (!tables.is_empty()).then(|| tables[rng.below(tables.len())]);
    let columns = |o: &saveslot_model::Object| match &o.body {
        Body::Table(b) => b.columns.iter().map(|c| c.name.clone()).collect::<Vec<_>>(),
        _ => vec![],
    };
    // MySQL and MariaDB have operations of their own (routines, triggers, events, renames), and
    // their own spelling of the shared ones: a TEXT column cannot be indexed without a length.
    let sql = match rng.below(if mysql { 21 } else { 14 }) {
        0 | 1 => format!(
            "CREATE TABLE {} (id INTEGER PRIMARY KEY, a {})",
            q(&format!("t{step}")),
            if mysql { "VARCHAR(50)" } else { "TEXT" }
        ),
        2 => format!("DROP TABLE {}", q(&table?.meta.name)),
        3 | 4 => format!(
            "ALTER TABLE {} ADD COLUMN c{step} TEXT",
            q(&table?.meta.name)
        ),
        5 => {
            let t = table?;
            let extra = columns(t).into_iter().find(|c| c.starts_with('c'))?;
            format!("ALTER TABLE {} DROP COLUMN {extra}", q(&t.meta.name))
        }
        6 => {
            let t = table?;
            format!("CREATE INDEX i{step} ON {} (a)", q(&t.meta.name))
        }
        7 => {
            let t = table?;
            let Body::Table(b) = &t.body else { return None };
            let idx = b.indexes.iter().find(|i| !i.primary && !i.unique)?;
            if mysql {
                format!("DROP INDEX {} ON {}", idx.name, q(&t.meta.name))
            } else if sqlite {
                format!("DROP INDEX {}", idx.name)
            } else {
                format!("DROP INDEX {}.{}", schema, idx.name)
            }
        }
        8 => format!(
            "CREATE VIEW {} AS SELECT id FROM {}",
            q(&format!("v{step}")),
            q(&table?.meta.name)
        ),
        9 => format!(
            "DROP VIEW {}",
            q(&views.get(rng.below(views.len()))?.meta.name)
        ),
        10 if mysql => format!(
            "ALTER TABLE {} COMMENT = 'note {step}'",
            q(&table?.meta.name)
        ),
        10 if !sqlite => format!("COMMENT ON TABLE {} IS 'note {step}'", q(&table?.meta.name)),
        11 if !sqlite && !mysql => {
            let name = q(&table?.meta.name);
            if rng.below(2) == 0 {
                format!("GRANT SELECT ON {name} TO PUBLIC")
            } else {
                format!("REVOKE SELECT ON {name} FROM PUBLIC")
            }
        }
        12 => {
            let t = table?;
            let col = columns(t).into_iter().find(|c| c == "a")?;
            format!(
                "ALTER TABLE {} ALTER COLUMN {col} SET DEFAULT 'd{step}'",
                q(&t.meta.name)
            )
        }
        13 if !sqlite => format!(
            "ALTER TABLE {} ADD CONSTRAINT k{step} CHECK (id > {step})",
            q(&table?.meta.name)
        ),
        14 if mysql => format!(
            "RENAME TABLE {} TO {}",
            q(&table?.meta.name),
            q(&format!("r{step}"))
        ),
        15 if mysql => format!(
            "CREATE PROCEDURE {} () SELECT {step}",
            q(&format!("p{step}"))
        ),
        16 if mysql => {
            let routine = m
                .objects
                .iter()
                .find(|o| o.meta.kind == ObjectKind::Procedure)?;
            format!("DROP PROCEDURE {}", q(&routine.meta.name))
        }
        17 if mysql => format!(
            "CREATE TRIGGER {} BEFORE INSERT ON {} FOR EACH ROW SET NEW.a = 'x{step}'",
            q(&format!("g{step}")),
            q(&table?.meta.name)
        ),
        18 if mysql => format!(
            "CREATE EVENT {} ON SCHEDULE EVERY {} DAY DISABLE DO SELECT 1",
            q(&format!("e{step}")),
            step + 1
        ),
        19 if mysql => {
            let event = m
                .objects
                .iter()
                .find(|o| o.meta.kind == ObjectKind::Event)?;
            format!(
                "ALTER EVENT {} ON SCHEDULE EVERY {} HOUR",
                q(&event.meta.name),
                step + 1
            )
        }
        20 if mysql => format!(
            "CREATE OR REPLACE VIEW {} AS SELECT id, a FROM {}",
            q(&views.get(rng.below(views.len()))?.meta.name),
            q(&table?.meta.name)
        ),
        _ => return None,
    };
    Some(sql)
}

fn introspect(s: &SessionHandle, schema: &str) -> SchemaModel {
    block_on(s.introspect_schema(schema, Level::Sources, 0)).expect("introspection succeeds")
}

#[test]
fn random_ddl_never_leaves_the_fingerprint_unchanged_when_the_model_changed() {
    let seed = env_u64("SAVESLOT_FP_SEED", 0x5eed_5105);
    for t in targets() {
        let ops = env_u64(
            "SAVESLOT_FP_OPS",
            if t.engine == EngineKind::Cockroach {
                60
            } else {
                200
            },
        ) as usize;
        let mysql = MYSQL_FAMILY.contains(&t.engine);
        // A MySQL database is the schema: the test works in one of its own.
        let s = if mysql {
            t.create_private_database("phase10_fp")
        } else {
            t.connect()
        };
        let n = t.name();
        let schema = if t.engine == EngineKind::Sqlite {
            "main".to_owned()
        } else if mysql {
            "phase10_fp".to_owned()
        } else {
            let sql = "DROP SCHEMA IF EXISTS phase10_fp CASCADE";
            ok(&t, &exec(&s, sql), sql);
            let sql = "CREATE SCHEMA phase10_fp";
            ok(&t, &exec(&s, sql), sql);
            "phase10_fp".to_owned()
        };
        let mut rng = Rng(seed);
        let mut model = introspect(&s, &schema);
        let mut fp = model.fingerprint.clone();
        let (mut applied, mut false_positives) = (0, 0);
        let mut false_negatives = Vec::new();
        for step in 0..ops {
            let Some(sql) = random_op(&t, &schema, &model, &mut rng, step) else {
                continue;
            };
            if !matches!(
                exec(&s, &sql).outcome,
                StatementOutcome::Command { .. } | StatementOutcome::Rows(_)
            ) {
                continue; // refused by the engine (e.g. a view depends on the table): no change
            }
            applied += 1;
            let after = introspect(&s, &schema);
            let changed = normalized(after.clone()) != normalized(model.clone());
            let fp_changed = after.fingerprint != fp;
            match (changed, fp_changed) {
                (true, false) => false_negatives.push(format!("step {step}: {sql}")),
                (false, true) => false_positives += 1,
                _ => {}
            }
            fp = after.fingerprint.clone();
            model = after;
        }
        eprintln!("{n}: {applied} operations applied, {false_positives} false positives");
        if mysql {
            t.drop_private_database("phase10_fp");
        } else if t.engine != EngineKind::Sqlite {
            let sql = "DROP SCHEMA IF EXISTS phase10_fp CASCADE";
            ok(&t, &exec(&s, sql), sql);
        } else {
            // The temporary database is dropped with the target.
        }
        assert!(
            false_negatives.is_empty(),
            "{n}: the fingerprint missed model changes (seed {seed}):\n{}",
            false_negatives.join("\n")
        );
        assert!(
            applied > ops / 4,
            "{n}: only {applied} of {ops} operations applied"
        );
    }
}
