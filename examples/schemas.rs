use truing::rules::{Config, RubricFile};
fn main() {
    for (name, schema) in [
        ("rubric", schemars::schema_for!(RubricFile)),
        ("policy", schemars::schema_for!(truing::policy::Policy)),
        (
            "golden_cases",
            schemars::schema_for!(Vec<truing::rules::GoldenCase>),
        ),
        ("config", schemars::schema_for!(Config)),
    ] {
        std::fs::write(
            format!("schemas/{name}.schema.json"),
            format!("{}\n", serde_json::to_string_pretty(&schema).unwrap()),
        )
        .unwrap();
    }
}
