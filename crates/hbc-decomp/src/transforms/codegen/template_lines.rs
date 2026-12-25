// The lines a template literal spans. Rendered text is indented line by line at
// every level it is nested in, and a space added at the start of a template's
// line is part of its string. Codegen writes `LINE` where such a line starts,
// `indent_line` leaves the line alone, and `finish` takes the marks out where
// the text leaves the pipeline.

// A noncharacter: no text the app shows can hold it.
const LINE: char = '\u{FDD0}';

// Template text as it goes between the backticks.
pub(crate) fn mark(text: &str) -> String {
    if text.contains('\n') {
        text.replace('\n', &format!("\n{LINE}"))
    } else {
        text.to_string()
    }
}

pub(crate) fn indent_line(out: &mut String, line: &str, prefix: &str) {
    if !line.is_empty() && !line.starts_with(LINE) {
        out.push_str(prefix);
    }
    out.push_str(line);
}

pub(crate) fn finish(text: String) -> String {
    if text.contains(LINE) {
        text.replace(&format!("\n{LINE}"), "\n")
    } else {
        text
    }
}
