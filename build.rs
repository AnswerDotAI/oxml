use std::{env, fs, path::Path};

fn main() {
    pyo3_build_config::add_extension_module_link_args();
    println!("cargo:rerun-if-changed=schema/metadata.json");
    let data: serde_json::Value = serde_json::from_str(&fs::read_to_string("schema/metadata.json").unwrap()).unwrap();
    let mut pairs: Vec<_> = data["namespaces"].as_object().unwrap().iter().map(|(k, v)| (k.as_str(), v.as_str().unwrap())).collect();
    pairs.sort_unstable_by_key(|&(k, _)| k);
    let body: String = pairs.iter().map(|(k, v)| format!("({k:?},{v:?}),")).collect();
    fs::write(Path::new(&env::var("OUT_DIR").unwrap()).join("namespaces.rs"), format!("const NAMESPACES: &[(&str, &str)] = &[{body}];\n")).unwrap();
}
