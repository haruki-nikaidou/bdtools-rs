//! Lines and tables of the report.

use std::fmt::{Display, Write as _};

/// Appends a line with a label in a column of 16 characters.
pub(super) fn push_field(out: &mut String, label: &str, value: impl Display) {
    let _ = write!(out, "{label:<16}{value}\r\n");
}

/// Appends a table row. Cells are padded to their column's width, the last one
/// too; a longer cell pushes the rest of the row to the right.
pub(super) fn push_row<const N: usize>(out: &mut String, widths: &[usize; N], cells: [&str; N]) {
    for (cell, &width) in cells.into_iter().zip(widths) {
        let _ = write!(out, "{cell:<width$}");
    }
    out.push_str("\r\n");
}
