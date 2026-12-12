//! Markdown, XML and HTML writers. Each row is rendered by the same function Copy as uses
//! (`saveslot_core::extract`), so a file and the clipboard never disagree.

use std::io::{self, Write};

use saveslot_core::extract::{
    ExtractColumn, HTML_FOOT, html_head, html_row, md_header, md_row, xml_names, xml_row,
};
use saveslot_core::{Cell, ColumnMeta};

use super::{RowWriter, borrow_row, extract_columns};

pub struct MarkdownWriter<W: Write> {
    out: W,
}

impl<W: Write> MarkdownWriter<W> {
    pub fn new(out: W) -> Self {
        Self { out }
    }
}

impl<W: Write> RowWriter for MarkdownWriter<W> {
    fn begin(&mut self, columns: &[ColumnMeta]) -> io::Result<()> {
        writeln!(self.out, "{}", md_header(&extract_columns(columns)))
    }

    fn write_rows(&mut self, rows: &[Vec<Cell>]) -> io::Result<()> {
        let mut buf = String::new();
        for r in rows {
            buf.push_str(&md_row(&borrow_row(r)));
            buf.push('\n');
        }
        self.out.write_all(buf.as_bytes())
    }

    fn finish(&mut self) -> io::Result<()> {
        self.out.flush()
    }
}

/// Element names of the XML export.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XmlOptions {
    pub root: String,
    pub row: String,
}

impl Default for XmlOptions {
    fn default() -> Self {
        Self {
            root: "rows".into(),
            row: "row".into(),
        }
    }
}

pub struct XmlWriter<W: Write> {
    out: W,
    root: String,
    row: String,
    names: Vec<String>,
}

impl<W: Write> XmlWriter<W> {
    /// Root and row names are made valid element names the same way column names are.
    pub fn new(out: W, opts: &XmlOptions) -> Self {
        let valid = |n: &str| {
            xml_names(&[ExtractColumn {
                name: n.to_owned(),
                class: saveslot_core::TypeClass::Text,
            }])
            .remove(0)
        };
        Self {
            out,
            root: valid(&opts.root),
            row: valid(&opts.row),
            names: Vec::new(),
        }
    }
}

impl<W: Write> RowWriter for XmlWriter<W> {
    fn begin(&mut self, columns: &[ColumnMeta]) -> io::Result<()> {
        self.names = xml_names(&extract_columns(columns));
        write!(
            self.out,
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<{}>\n",
            self.root
        )
    }

    fn write_rows(&mut self, rows: &[Vec<Cell>]) -> io::Result<()> {
        let mut buf = String::new();
        for r in rows {
            buf.push_str(&xml_row(&self.row, &self.names, &borrow_row(r)));
            buf.push('\n');
        }
        self.out.write_all(buf.as_bytes())
    }

    fn finish(&mut self) -> io::Result<()> {
        writeln!(self.out, "</{}>", self.root)?;
        self.out.flush()
    }
}

pub struct HtmlWriter<W: Write> {
    out: W,
    title: String,
    columns: Vec<ExtractColumn>,
}

impl<W: Write> HtmlWriter<W> {
    pub fn new(out: W, title: &str) -> Self {
        Self {
            out,
            title: title.to_owned(),
            columns: Vec::new(),
        }
    }
}

impl<W: Write> RowWriter for HtmlWriter<W> {
    fn begin(&mut self, columns: &[ColumnMeta]) -> io::Result<()> {
        self.columns = extract_columns(columns);
        let title = if self.title.is_empty() {
            "Export"
        } else {
            &self.title
        };
        self.out
            .write_all(html_head(title, &self.columns).as_bytes())
    }

    fn write_rows(&mut self, rows: &[Vec<Cell>]) -> io::Result<()> {
        let mut buf = String::new();
        for r in rows {
            buf.push_str(&html_row(&self.columns, &borrow_row(r)));
        }
        self.out.write_all(buf.as_bytes())
    }

    fn finish(&mut self) -> io::Result<()> {
        self.out.write_all(HTML_FOOT.as_bytes())?;
        self.out.flush()
    }
}

#[cfg(test)]
mod tests {
    use crate::format::test_util::{cols, row, run};
    use crate::format::{ExportFormat, ExportOptions, XmlOptions};

    fn snap(format: ExportFormat, xml: XmlOptions) -> String {
        let o = ExportOptions {
            format,
            xml,
            title: "public.items".into(),
            ..ExportOptions::default()
        };
        let c = cols(&[("id", "int4"), ("Name x", "text")]);
        let r = vec![
            row(&[Some("1"), Some("a | <b> & \"c\"\nd")]),
            row(&[Some("2"), None]),
        ];
        run(&o, &c, &r)
    }

    #[test]
    fn markdown_snapshot() {
        assert_eq!(
            snap(ExportFormat::Markdown, XmlOptions::default()),
            "| id | Name x |\n| ---: | --- |\n| 1 | a \\| <b> & \"c\"<br>d |\n| 2 |  |\n"
        );
    }

    #[test]
    fn xml_snapshot_with_custom_element_names() {
        let xml = XmlOptions {
            root: "items".into(),
            row: "item 1".into(),
        };
        assert_eq!(
            snap(ExportFormat::Xml, xml),
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<items>\n  \
             <item_1><id>1</id><Name_x>a | &lt;b&gt; &amp; &quot;c&quot;\nd</Name_x></item_1>\n  \
             <item_1><id>2</id><Name_x null=\"true\"/></item_1>\n</items>\n"
        );
    }

    #[test]
    fn html_snapshot() {
        let html = snap(ExportFormat::Html, XmlOptions::default());
        assert!(html.starts_with(
            "<!DOCTYPE html>\n<html>\n<head>\n<meta charset=\"utf-8\">\n<title>public.items</title>"
        ));
        assert!(
            html.contains("<tr><th>id</th><th>Name x</th></tr>"),
            "{html}"
        );
        assert!(html.contains(
            "<tr><td class=\"n\">1</td><td>a | &lt;b&gt; &amp; &quot;c&quot;\nd</td></tr>\n\
             <tr><td class=\"n\">2</td><td class=\"null\">NULL</td></tr>\n"
        ));
        assert!(html.ends_with("</tbody>\n</table>\n</body>\n</html>\n"));
    }
}
