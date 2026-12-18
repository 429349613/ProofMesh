//! Compile the original ordered SQL manifest directly into the binary.
//! There is no checked-in second copy of the generated schema.
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{env, fmt::Write, fs, path::Path};

#[derive(Deserialize)]
struct Manifest {
    format: u32,
    base_schema: Vec<String>,
    migration_table_sql: String,
    migration_table_upgrade_sql: String,
    triggers: String,
    baseline: Baseline,
    migrations: Vec<Migration>,
}

#[derive(Deserialize)]
struct Baseline {
    version: i32,
    name: String,
    checksum: String,
}

#[derive(Deserialize)]
struct Migration {
    version: i32,
    name: String,
    checksum: String,
    sql: String,
}

fn read(file: &str) -> String {
    fs::read_to_string(Path::new("schema").join(file))
        .unwrap_or_else(|e| panic!("schema/{file}: {e}"))
}

fn main() {
    println!("cargo:rerun-if-changed=schema");
    let manifest: Manifest = serde_json::from_str(&read("manifest.json")).expect("schema manifest");
    assert_eq!(manifest.format, 1);
    assert_eq!(manifest.baseline.version, 0);
    assert_eq!(manifest.baseline.name, "base-ddl");
    assert!(manifest.baseline.checksum.is_empty());
    assert!(manifest.base_schema.contains(&manifest.migration_table_sql));

    let mut base: String = manifest.base_schema.iter().map(|file| read(file)).collect();
    base.push_str(&read(&manifest.migration_table_upgrade_sql));
    let triggers = read(&manifest.triggers);
    let mut output =
        format!("const BASE: &str = {base:?};\nconst TRIGGERS: &str = {triggers:?};\n");
    output.push_str("const MIGRATIONS: &[(i32, &str, &str, &str)] = &[\n");
    for (index, migration) in manifest.migrations.iter().enumerate() {
        let Migration {
            version,
            name,
            checksum,
            sql,
        } = migration;
        assert_eq!(*version, index as i32 + 1, "out of order migration");
        let body = read(sql);
        let hash = Sha256::new()
            .chain_update(name)
            .chain_update([0])
            .chain_update(&body)
            .finalize();
        assert_eq!(
            &format!("{hash:x}"),
            checksum,
            "migration {version} changed"
        );
        writeln!(output, "({version}, {name:?}, {checksum:?}, {body:?}),").unwrap();
    }
    output.push_str("];\n");
    fs::write(
        Path::new(&env::var_os("OUT_DIR").unwrap()).join("schema.rs"),
        output,
    )
    .unwrap();
}
