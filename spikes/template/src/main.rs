use std::time::Instant;

use minijinja::{Environment, Value, context};

const TPL: &str = r#"{% macro header() %}rows = [
{% endmacro %}{% macro row(row) %}    { {% for c in columns %}"{{ c.name }}": {{ row[loop.index0] | tojson }}{% if not loop.last %}, {% endif %}{% endfor %} },
{% endmacro %}{% macro footer() %}]
{% endmacro %}"#;

fn peak_rss_mb() -> f64 {
    std::fs::read_to_string("/proc/self/status")
        .unwrap_or_default()
        .lines()
        .find(|l| l.starts_with("VmHWM:"))
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|v| v.parse::<f64>().ok())
        .map(|kb| kb / 1024.0)
        .unwrap_or(0.0)
}

fn main() {
    let mut env = Environment::new();
    env.set_fuel(Some(1_000_000));
    env.add_template("t", TPL).unwrap();
    let t = env.get_template("t").unwrap();
    let columns: Vec<Value> = ["id", "name", "note"]
        .iter()
        .map(|n| context! { name => *n })
        .collect();

    // Stream: one state per block render, with that row's context; output written as we go.
    let mut out = std::io::sink();
    use std::io::Write;
    let start = Instant::now();
    // Render once (defines the macros, binds `columns`), keep the state, call a macro per row.
    let mut cap = t
        .render_captured(context! { columns => columns.clone() })
        .unwrap();
    write!(
        out,
        "{}",
        cap.with_state_mut(|st| st.call_macro("header", &[]))
            .unwrap()
    )
    .unwrap();
    println!("fuel after header: {:?}", cap.state().fuel_levels());
    let mut bytes = 0usize;
    let mut first = String::new();
    for i in 0..1_000_000u64 {
        let row: Vec<Value> = vec![
            Value::from(i),
            Value::from(format!("name \"{i}\"")),
            if i % 7 == 0 {
                Value::from(())
            } else {
                Value::from("x")
            },
        ];
        let s = cap
            .with_state_mut(|st| st.call_macro("row", &[Value::from(row)]))
            .unwrap();
        bytes += s.len();
        if i == 0 {
            first = s.clone();
            println!("fuel after row 0: {:?}", cap.state().fuel_levels());
        }
        if i == 1 {
            println!("fuel after row 1: {:?}", cap.state().fuel_levels());
        }
        out.write_all(s.as_bytes()).unwrap();
    }
    write!(
        out,
        "{}",
        cap.with_state_mut(|st| st.call_macro("footer", &[]))
            .unwrap()
    )
    .unwrap();
    println!(
        "fuel used by the whole stream: {:?}",
        cap.state().fuel_levels()
    );
    println!("first row: {first}");
    println!(
        "1M rows streamed: {:.2} s, {:.0} MB output, peak RSS {:.0} MB",
        start.elapsed().as_secs_f64(),
        bytes as f64 / 1e6,
        peak_rss_mb()
    );

    // Fuel stops a runaway loop.
    let mut env2 = Environment::new();
    env2.set_fuel(Some(100_000));
    env2.add_template("loop", "{% for i in range(100000000) %}{{ i }}{% endfor %}")
        .unwrap();
    println!(
        "runaway loop: {:?}",
        env2.get_template("loop")
            .unwrap()
            .render(())
            .map(|s| s.len())
            .map_err(|e| e.kind())
    );
    // No loader: include/import of a file fails.
    env2.add_template("inc", "{% include '/etc/passwd' %}")
        .unwrap();
    println!(
        "include: {:?}",
        env2.get_template("inc")
            .unwrap()
            .render(())
            .map_err(|e| e.kind())
    );
    // Recursion limit.
    env2.add_template(
        "rec",
        "{% macro f(n) %}{{ f(n + 1) }}{% endmacro %}{{ f(0) }}",
    )
    .unwrap();
    println!(
        "recursion: {:?}",
        env2.get_template("rec")
            .unwrap()
            .render(())
            .map(|s| s.len())
            .map_err(|e| e.kind())
    );
    // Error position.
    let e = env2
        .add_template("bad", "line one\n{{ row[ }}")
        .unwrap_err();
    println!("syntax error: line {:?}: {e}", e.line());
}
