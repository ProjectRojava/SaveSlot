//! Spike S12 (ADR-019): how to keep the object model in `saveslot.db`. Run on demand:
//!
//! `cargo test -p saveslot-store --release --test spike_s12_model_storage -- --ignored --nocapture`
//!
//! Compared on the roadmap's large model (40 schemas, 10k tables, 200k columns, 5k views, 2k
//! functions): **blobs** (one postcard blob per schema, what `ModelStore` does) against
//! **normalized** rows (an object table and a column table, the cheapest relational layout that
//! still answers "columns of table X"; indexes, constraints and sources would add more tables, so
//! the normalized numbers are a lower bound).
//!
//! The measured numbers and the decision are recorded in ADR-019. The assertions only guard the
//! outcome the ADR relies on: loading and updating a schema stays interactive.

use std::time::{Duration, Instant};

use rusqlite::{Connection, params};
use saveslot_model::synthetic::{Shape, large_model};
use saveslot_model::{Body, DatabaseModel, Level, ObjectKind, decode_schema, encode_schema};

fn time<T>(f: impl FnOnce() -> T) -> (T, Duration) {
    let t = Instant::now();
    let v = f();
    (v, t.elapsed())
}

fn blob_db() -> Connection {
    let c = Connection::open_in_memory().unwrap();
    c.execute_batch("CREATE TABLE s (schema TEXT PRIMARY KEY, blob BLOB NOT NULL) WITHOUT ROWID")
        .unwrap();
    c
}

fn normalized_db() -> Connection {
    let c = Connection::open_in_memory().unwrap();
    c.execute_batch(
        "CREATE TABLE o (id INTEGER PRIMARY KEY, schema TEXT NOT NULL, name TEXT NOT NULL, kind INTEGER NOT NULL, owner TEXT, source TEXT);
         CREATE INDEX o_schema ON o(schema);
         CREATE TABLE c (obj INTEGER NOT NULL, ordinal INTEGER NOT NULL, name TEXT NOT NULL, type TEXT NOT NULL, nullable INTEGER NOT NULL, dflt TEXT, comment TEXT, PRIMARY KEY (obj, ordinal)) WITHOUT ROWID;",
    )
    .unwrap();
    c
}

fn save_blobs(c: &Connection, db: &DatabaseModel) {
    let tx = c.unchecked_transaction().unwrap();
    for s in &db.schemas {
        tx.execute(
            "INSERT OR REPLACE INTO s VALUES (?1, ?2)",
            params![s.name, encode_schema(s).unwrap()],
        )
        .unwrap();
    }
    tx.commit().unwrap();
}

fn load_blobs(c: &Connection) -> usize {
    let mut st = c.prepare("SELECT blob FROM s").unwrap();
    st.query_map([], |r| r.get::<_, Vec<u8>>(0))
        .unwrap()
        .map(|b| decode_schema(&b.unwrap()).unwrap().unwrap().objects.len())
        .sum()
}

fn save_normalized_schema(
    tx: &rusqlite::Transaction,
    s: &saveslot_model::SchemaModel,
    base: &mut i64,
) {
    tx.execute(
        "DELETE FROM c WHERE obj IN (SELECT id FROM o WHERE schema = ?1)",
        [&s.name],
    )
    .unwrap();
    tx.execute("DELETE FROM o WHERE schema = ?1", [&s.name])
        .unwrap();
    let mut o = tx
        .prepare_cached("INSERT INTO o VALUES (?1, ?2, ?3, ?4, ?5, ?6)")
        .unwrap();
    let mut col = tx
        .prepare_cached("INSERT INTO c VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)")
        .unwrap();
    for obj in &s.objects {
        *base += 1;
        let source = match &obj.body {
            Body::View(v) => v.definition.clone(),
            Body::Routine(r) => r.source.clone(),
            _ => None,
        };
        o.execute(params![
            *base,
            s.name,
            obj.meta.name,
            obj.meta.kind as i64,
            obj.meta.owner,
            source
        ])
        .unwrap();
        let cols = match &obj.body {
            Body::Table(t) => &t.columns,
            Body::View(v) => &v.columns,
            _ => continue,
        };
        for c in cols {
            col.execute(params![
                *base,
                c.ordinal,
                c.name,
                c.type_name,
                c.nullable,
                c.default,
                c.comment
            ])
            .unwrap();
        }
    }
}

fn save_normalized(c: &Connection, db: &DatabaseModel) {
    let tx = c.unchecked_transaction().unwrap();
    let mut base = 0;
    for s in &db.schemas {
        save_normalized_schema(&tx, s, &mut base);
    }
    tx.commit().unwrap();
}

/// What the explorer needs at start: every object with its columns.
fn load_normalized(c: &Connection) -> usize {
    let mut cols = std::collections::HashMap::<i64, Vec<(u32, String, String)>>::new();
    let mut st = c
        .prepare("SELECT obj, ordinal, name, type FROM c ORDER BY obj, ordinal")
        .unwrap();
    for r in st
        .query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, u32>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
            ))
        })
        .unwrap()
    {
        let (obj, ord, n, t) = r.unwrap();
        cols.entry(obj).or_default().push((ord, n, t));
    }
    let mut st = c
        .prepare("SELECT id, schema, name, kind, owner, source FROM o")
        .unwrap();
    st.query_map([], |r| r.get::<_, i64>(0))
        .unwrap()
        .map(|id| cols.remove(&id.unwrap()).map_or(1, |v| v.len() + 1))
        .count()
}

fn db_size(c: &Connection) -> i64 {
    c.query_row(
        "SELECT page_count * page_size FROM pragma_page_count, pragma_page_size",
        [],
        |r| r.get(0),
    )
    .unwrap()
}

#[test]
#[ignore = "measurement, run on demand (see the module docs)"]
fn blobs_against_normalized_tables_on_the_large_model() {
    let (db, built) = time(|| large_model(Shape::LARGE));
    let objects: usize = db.schemas.iter().map(|s| s.objects.len()).sum();
    let columns: usize = db
        .schemas
        .iter()
        .flat_map(|s| &s.objects)
        .map(|o| match &o.body {
            Body::Table(t) => t.columns.len(),
            Body::View(v) => v.columns.len(),
            _ => 0,
        })
        .sum();
    let tables = db
        .schemas
        .iter()
        .flat_map(|s| &s.objects)
        .filter(|o| o.meta.kind == ObjectKind::Table)
        .count();
    println!(
        "model: {objects} objects ({tables} tables), {columns} columns, generated in {built:?}"
    );

    let blobs = blob_db();
    let norm = normalized_db();
    let (_, save_b) = time(|| save_blobs(&blobs, &db));
    let (_, save_n) = time(|| save_normalized(&norm, &db));
    let (n_b, load_b) = time(|| load_blobs(&blobs));
    let (n_n, load_n) = time(|| load_normalized(&norm));
    assert_eq!(n_b, objects);
    assert_eq!(n_n, objects);

    // One schema changed: replace it.
    let one = &db.schemas[7];
    let (_, upd_b) = time(|| {
        save_blobs(
            &blobs,
            &DatabaseModel {
                name: db.name.clone(),
                schemas: vec![one.clone()],
                shared: vec![],
            },
        )
    });
    let (_, upd_n) = time(|| {
        let tx = norm.unchecked_transaction().unwrap();
        let mut base = 10_000_000;
        save_normalized_schema(&tx, one, &mut base);
        tx.commit().unwrap();
    });

    // Searching names: both need an index for substring search; compare building a trigram index
    // over all names (the explorer's search, 10.8) from each layout.
    let (_, fts_b) = time(|| {
        let tx = blobs.unchecked_transaction().unwrap();
        tx.execute_batch("CREATE VIRTUAL TABLE n USING fts5(name, tokenize='trigram')")
            .unwrap();
        let mut ins = tx.prepare("INSERT INTO n VALUES (?1)").unwrap();
        for s in &db.schemas {
            for o in &s.objects {
                ins.execute([&o.meta.name]).unwrap();
            }
        }
        drop(ins);
        tx.commit().unwrap();
    });

    println!("                 blobs        normalized");
    println!("save all     {save_b:>10.2?}   {save_n:>10.2?}");
    println!("load all     {load_b:>10.2?}   {load_n:>10.2?}");
    println!("update 1     {upd_b:>10.2?}   {upd_n:>10.2?}");
    println!(
        "size on disk {:>9} KiB {:>9} KiB",
        db_size(&blobs) / 1024,
        db_size(&norm) / 1024
    );
    println!("name index (trigram FTS, from the in-memory model): {fts_b:?}");
    assert!(
        load_b < Duration::from_secs(5),
        "the blobs load the large model in {load_b:?}"
    );
    assert!(
        upd_b < Duration::from_secs(1),
        "one schema is replaced in {upd_b:?}"
    );
    let _ = Level::Names;
}
