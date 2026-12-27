pub mod comments;
pub mod compare;
pub mod definitions;
pub mod error;
pub mod footnotes;
pub mod images;
pub mod importing;
pub mod links;
pub mod package;
pub mod package_schema;
pub mod properties;
pub mod revisions;
pub mod schema;
pub mod tables;
pub mod text;
pub mod xml;

#[pyo3::pymodule]
mod _core {
    #[pymodule_export]
    use crate::definitions::{
        numbering_add, numbering_get, numbering_insert, numbering_items, style_find, style_get, style_items, Level, NumberingInstance, Style,
    };
    #[pymodule_export] use crate::links::{bookmark_name, field, Bookmark, Bookmarks, Hyperlink, Hyperlinks};
    #[pymodule_export] use crate::package::{Package, Part};
    #[pymodule_export] use crate::package_schema::{add_declared_part, declared_part, package_stories, validate_package};
    #[pymodule_export] use crate::properties::{Properties, Settings};
    #[pymodule_export]
    use crate::revisions::{revision_apply, revision_ids, revision_info, revision_properties, revisions_apply, revisions_format, revisions_replace};
    #[pymodule_export]
    use crate::schema::{
        analyze, check_element_type, child_of_type, count_elements, element_type, elements_of_type, facade_enum, facade_lookup, facade_names, facade_type,
        namespace_bindings, on_off_attributes, reorder_children, set_typed_attribute, typed_attribute,
    };
    #[pymodule_export] use crate::{comments::{Comment, Comments}, compare::compare, footnotes::{Footnote, Footnotes}, importing::import_content};
    #[pymodule_export] use crate::{tables::Table, text::{join_pair, split, Range, Story}, xml::Xml};
    #[allow(non_upper_case_globals)] #[pymodule_export] const __version__: &str = env!("CARGO_PKG_VERSION");
}
