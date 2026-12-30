//! The entries of a list in `haldir.toml`, each with the comments that are about it. The parser hands
//! the comment beside an entry to the entry after it: whoever takes one out by that would leave its
//! name beside another address.

use ::toml_edit::{Array, Decor, RawString, Value};

pub struct Rows {
    /// A comment beside the `[`, which is about the whole list.
    opening: String,
    pub rows: Vec<Row>,
    /// What comes before the `]`.
    closing: String,
    comma: bool,
    /// What new entries begin with.
    above: String,
}

#[derive(Clone)]
pub struct Row {
    above: String,
    pub value: Value,
    after: String,
    beside: String,
}

impl Rows {
    pub fn read(list: &Array) -> Self {
        let text = |raw: Option<&RawString>| raw.and_then(RawString::as_str).map(str::to_owned);
        let mut opening = String::new();
        let mut rows: Vec<Row> = Vec::new();
        // A comment or a new line in front of a comma goes behind it.
        let mut waits = String::new();
        for value in list {
            let decor = value.decor();
            let before =
                text(decor.prefix()).unwrap_or_else(|| if rows.is_empty() { "" } else { " " }.into());
            let before = std::mem::take(&mut waits) + &before;
            let above = keep_beside(before, rows.last_mut().map_or(&mut opening, |row| &mut row.beside));
            let after = text(decor.suffix()).unwrap_or_default();
            let (after, later) =
                if after.contains(['#', '\n']) { ("".into(), after) } else { (after, "".into()) };
            waits = later;
            let value = value.clone().decorated("", "");
            rows.push(Row { above, value, after, beside: String::new() });
        }
        let end = waits + &text(Some(list.trailing())).unwrap_or_default();
        let closing = keep_beside(end, rows.last_mut().map_or(&mut opening, |row| &mut row.beside));
        let own_line =
            |row: &Row| row.above.rfind('\n').and_then(|at| row.above.get(at..)).map(str::to_owned);
        let above = rows.last().and_then(own_line).unwrap_or_default();
        Self { above, opening, rows, closing, comma: list.trailing_comma() }
    }

    pub fn new_row(&self, value: Value) -> Row {
        let above = self.above.clone();
        Row { above, value: value.decorated("", ""), after: String::new(), beside: String::new() }
    }

    /// Writes these rows instead of those that were there.
    pub fn write(self, rows: Vec<Row>, list: &mut Array) {
        let first = self.rows.first().map(|row| row.above.clone()).filter(|above| !above.contains('\n'));
        let mut beside = self.opening;
        list.clear();
        list.set_trailing_comma(self.comma && !rows.is_empty());
        for (at, mut row) in rows.into_iter().enumerate() {
            if !row.above.contains('\n') {
                match &first {
                    Some(first) if at == 0 => row.above.clone_from(first),
                    _ if at > 0 && row.above.is_empty() => row.above.push(' '),
                    _ => {}
                }
            }
            *row.value.decor_mut() = Decor::new(join(&beside, &row.above), row.after);
            list.push_formatted(row.value);
            beside = row.beside;
        }
        list.set_trailing(join(&beside, &self.closing));
    }
}

/// Splits off a comment that ends the line and gives it to what stands before it.
fn keep_beside(text: String, before: &mut String) -> String {
    let (line, rest) = text.split_at(text.find('\n').unwrap_or(text.len()));
    if !line.contains('#') {
        return text;
    }
    before.push_str(line.trim_end());
    rest.to_owned()
}

/// Nothing can follow a comment on its line.
fn join(beside: &str, next: &str) -> String {
    let end = if beside.is_empty() || next.starts_with('\n') { "" } else { "\n" };
    format!("{beside}{end}{next}")
}

#[cfg(test)]
mod tests {
    use ::toml_edit::{DocumentMut, Item};

    use super::*;

    #[test]
    fn a_list_that_stays_the_same_is_written_as_it_was() {
        for text in [
            "a = []",
            "a = [ ]",
            "a = [1, 2 , 3]",
            "a = [ 1, 2, ]",
            "a = [ # all\n  # one\n  1, # beside\n  2 # last\n  # end\n]",
            "a = [\n\t1, 2, # both\n\n\t3,\n]",
            "a = [\n  # none yet\n]",
            "a = [\n  1\n]",
        ] {
            let mut doc: DocumentMut = format!("{text} # more\n").parse().unwrap();
            let list = doc.get_mut("a").and_then(Item::as_array_mut).unwrap();
            let old = Rows::read(list);
            let rows = old.rows.clone();
            old.write(rows, list);
            assert_eq!(doc.to_string(), format!("{text} # more\n"));

            let list = doc.get_mut("a").and_then(Item::as_array_mut).unwrap();
            let old = Rows::read(list);
            let mut rows = old.rows.clone();
            rows.push(old.new_row(9.into()));
            old.write(rows, list);
            let read: toml::Table = doc.to_string().parse().unwrap();
            let last = read["a"].as_array().unwrap().last().unwrap().as_integer();
            assert_eq!(last, Some(9), "{doc}");
        }
    }
}
