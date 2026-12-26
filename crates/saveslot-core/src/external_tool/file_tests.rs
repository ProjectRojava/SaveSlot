use super::*;

fn a_tool(name: &str) -> ExternalTool {
    ExternalTool {
        name: name.into(),
        program: "/opt/homebrew/bin/pg_format".into(),
        arguments: vec!["--keyword-case".into(), "2".into(), "$FILE".into()],
        folder: "$FILE_DIR".into(),
        output: ToolOutput::Console,
    }
}

#[test]
fn tools_round_trip() {
    let mut doc = ToolsDoc::new();
    let mut plain = a_tool("Lint");
    plain.arguments.clear();
    plain.folder.clear();
    plain.output = ToolOutput::Tasks;
    let all = vec![a_tool("Format"), plain];
    all.iter().for_each(|t| doc.set(None, t));
    let text = doc.to_text();
    assert!(
        text.starts_with("version = 1\nneeds = \"0.10.0\"\n"),
        "{text}"
    );
    assert!(text.contains("output = \"console\""), "{text}");
    assert_eq!(ToolsDoc::parse(&text).unwrap().tools(), (all, vec![]));
}

const HAND: &str = r#"version = 1
# my tools
[[tool]]
name = "Format" # daily
program = "pg_format"
arguments = [
  "$FILE", # the file
]
colour = "red"

[[tool]]
name = "Lint"
program = "lint"
"#;

#[test]
fn a_change_keeps_comments_and_unknown_keys() {
    let mut doc = ToolsDoc::parse(HAND).unwrap();
    let mut t = doc.tools().0[0].clone();
    t.program = "/bin/pg_format".into();
    doc.set(Some("Format"), &t);
    assert_eq!(
        doc.to_text(),
        HAND.replace("\"pg_format\"", "\"/bin/pg_format\"")
    );
}

#[test]
fn renaming_keeps_the_entry() {
    let mut doc = ToolsDoc::parse(HAND).unwrap();
    let mut t = doc.tools().0[0].clone();
    t.name = "Tidy".into();
    doc.set(Some("format"), &t);
    assert_eq!(doc.to_text(), HAND.replace("\"Format\"", "\"Tidy\""));
    doc.remove("LINT");
    let names: Vec<_> = doc.tools().0.into_iter().map(|t| t.name).collect();
    assert_eq!(names, ["Tidy"]);
}

#[test]
fn an_entry_that_cannot_be_read_is_named_and_kept() {
    let text = format!(
        "{HAND}\n[[tool]]\nname = \"Odd\"\nprogram = 5\n\n[[tool]]\nname = \"lint\"\nprogram = \"x\"\n\n\
         [[tool]]\nname = \"Home\"\nprogram = \"x\"\narguments = [\"$HOME\"]\n\n\
         [[tool]]\nname = \"Out\"\nprogram = \"x\"\noutput = \"nowhere\"\n"
    );
    let mut doc = ToolsDoc::parse(&text).unwrap();
    let (tools, notes) = doc.tools();
    assert_eq!(tools.len(), 2);
    assert_eq!(notes.len(), 4, "{notes:?}");
    assert!(notes[0].starts_with("Odd: "), "{notes:?}");
    assert!(notes[2].contains("$HOME"), "{notes:?}");
    doc.remove("Lint");
    assert!(doc.to_text().contains("program = 5"));
    assert!(ToolsDoc::parse("tool = 5").is_err());
}
