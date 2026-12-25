//! The EBML layer (RFC 8794): variable-length integers and element trees.

mod tree;
mod vint;

pub use crate::matroska::schema::ElementId;
pub use tree::{
    Element, Span, Value, decode_children, decode_element, encode, encode_with_size_width,
    encoded_len,
};
pub(crate) use vint::read_header;
pub use vint::{read_id, read_size, size_len, write_id, write_size, write_unknown_size};
