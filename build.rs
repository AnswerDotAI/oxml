use std::{env, fs, path::Path};

fn main() {
    pyo3_build_config::add_extension_module_link_args();
    println!("cargo:rerun-if-changed=schema/metadata.json");
    let data: serde_json::Value = serde_json::from_str(&fs::read_to_string("schema/metadata.json").unwrap()).unwrap();
    let versions = data["namespace_versions"].as_object().unwrap();
    let mut entries: Vec<_> = data["namespaces"].as_object().unwrap().iter()
        .map(|(k, v)| (k.as_str(), v.as_str().unwrap(), versions.get(k).and_then(|v| v.as_str()).unwrap_or(""))).collect();
    entries.sort_unstable_by_key(|&(k, _, _)| k);
    let body: String = entries.iter().map(|(k, v, ver)| format!("({k:?},{v:?},{ver:?}),")).collect();
    fs::write(Path::new(&env::var("OUT_DIR").unwrap()).join("namespaces.rs"), format!("const NAMESPACES: &[(&str, &str, &str)] = &[{body}];\n")).unwrap();
}
