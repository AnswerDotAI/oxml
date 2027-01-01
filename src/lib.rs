pub mod compare;
pub mod error;
pub mod importing;
pub mod package;
pub mod package_schema;
pub mod revisions;
pub mod schema;
pub mod text;
pub mod xml;

#[pyo3::pymodule]
mod _core {
    #[pymodule_export] use crate::compare::compare;
    #[pymodule_export] use crate::importing::import_content;
    #[pymodule_export] use crate::package::{Package, Part};
    #[pymodule_export] use crate::package_schema::{add_declared_part, declared_part, package_stories, validate_package};
    #[pymodule_export]
    use crate::revisions::{
        has_revisions, py_revision_text, revision_apply, revision_ids, revision_is_boundary, revision_properties, revisions_apply, revisions_format,
        revisions_replace,
    };
    #[pymodule_export]
    use crate::schema::{
        analyze, check_element_type, check_setting, child_of_type, count_elements, element_type, elements_of_type, facade_enum, facade_lookup, facade_names,
        facade_type, namespace_bindings, on_off_attributes, reorder_children, set_typed_attribute, typed_attribute,
    };
    #[pymodule_export] use crate::text::{check_context, join_pair, split, Range, Story};
    #[pymodule_export] use crate::xml::Xml;
    #[allow(non_upper_case_globals)] #[pymodule_export] const __version__: &str = env!("CARGO_PKG_VERSION");
}
